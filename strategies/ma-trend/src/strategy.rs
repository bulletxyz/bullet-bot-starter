//! The strategy: hourly bars from the book's mid (warmed up on past hourly candles), a fast and a
//! slow average, a fresh cross to enter, the opposite cross or an ATR trailing stop to exit.

use bb_strategy_sdk::{
    Alert, BULLET, Candle, CandleInterval, Decimal, Event, ExchangeIntent, HistoryNeed, Intent,
    MarketView, StrategyAdapter, StrategyError, View, Warmup,
};
use bb_strategy_support::ClientIdIssuer;
use bb_strategy_support::indicators::{Atr, CandleResampler, Ema, Sma};
use bb_strategy_support::leg::{Leg, opening_side};
use bb_strategy_support::taker::mid;

use crate::MaTrendReport;
use crate::settings::MaTrendSettings;

/// Alert raised when a close is still open after [`CLOSE_ALERT_AFTER`] attempts.
pub const ALERT_CLOSE: &str = "ma_trend_close_failing";
pub const CLOSE_ALERT_AFTER: u32 = 5;
const MS_PER_HOUR: u64 = 3_600_000;
/// The host loads at most this many past bars.
const MAX_HISTORY: u32 = 999;

#[derive(Debug, Clone)]
enum Average {
    Ema(Ema),
    Sma(Sma),
}

impl Average {
    fn new(ema: bool, period: u32) -> Self {
        let period = usize::try_from(period).unwrap_or(1);
        if ema { Self::Ema(Ema::new(period)) } else { Self::Sma(Sma::new(period)) }
    }

    fn push(&mut self, close: Decimal) -> Option<Decimal> {
        match self {
            Self::Ema(e) => e.push(close),
            Self::Sma(s) => s.push(close),
        }
    }
}

/// `ma-trend`'s state.
#[derive(Debug)]
pub struct MaTrend {
    pub(crate) settings: MaTrendSettings,
    ids: ClientIdIssuer,
    fast: Average,
    slow: Average,
    atr: Atr,
    bars: CandleResampler,
    leg: Option<Leg>,
    /// Fast above slow at the last close (`None` until both read).
    pub(crate) trend_up: Option<bool>,
    /// A cross at the last close not yet acted on: `true` up.
    pub(crate) cross: Option<bool>,
    /// The held side (`true` long), its trailing stop and the best close since entry.
    held: Option<bool>,
    pub(crate) stop: Option<Decimal>,
    best: Option<Decimal>,
    /// Why a close is under way.
    pub(crate) closing: Option<&'static str>,
    alerted: bool,
    last_exit_ms: Option<u64>,
    pub(crate) symbol: Option<String>,
    pub(crate) entries: u64,
    pub(crate) exits: u64,
    pub(crate) note: String,
    pub(crate) warmed: String,
}

impl MaTrend {
    /// # Errors
    /// Settings out of their bounds.
    pub fn new(settings: MaTrendSettings) -> Result<Self, StrategyError> {
        let ema = settings.validate()?;
        Ok(Self {
            fast: Average::new(ema, settings.fast_period),
            slow: Average::new(ema, settings.slow_period),
            atr: Atr::new(usize::try_from(settings.atr_period).unwrap_or(14)),
            bars: CandleResampler::new(CandleInterval::H1),
            settings,
            ids: ClientIdIssuer::session_seeded(),
            leg: None,
            held: None,
            trend_up: None,
            cross: None,
            stop: None,
            best: None,
            closing: None,
            alerted: false,
            last_exit_ms: None,
            symbol: None,
            entries: 0,
            exits: 0,
            note: "waiting for its first bars".into(),
            warmed: "not yet".into(),
        })
    }

    /// One closed hourly bar: the averages, the ATR, a cross, the stop.
    fn on_bar(&mut self, bar: &Candle) {
        let fast = self.fast.push(bar.close);
        let slow = self.slow.push(bar.close);
        self.atr.push_candle(bar);
        if let (Some(fast), Some(slow)) = (fast, slow) {
            let up = fast > slow;
            if self.trend_up.is_some_and(|was| was != up) {
                self.cross = Some(up);
            }
            self.trend_up = Some(up);
        }
        self.trail(bar.close);
    }

    /// Ratchet the stop behind the best close of a held position.
    fn trail(&mut self, close: Decimal) {
        let (Some(long), Some(best), Some(atr)) = (self.held, self.best, self.atr.value()) else {
            return;
        };
        let Some(gap) = atr.checked_mul(self.settings.atr_stop_mult) else { return };
        let best = if long { best.max(close) } else { best.min(close) };
        self.best = Some(best);
        let level = if long { best.checked_sub(gap) } else { best.checked_add(gap) };
        self.stop = match (self.stop, level) {
            (Some(s), Some(l)) if long => Some(s.max(l)),
            (Some(s), Some(l)) => Some(s.min(l)),
            (s, l) => l.or(s),
        };
    }

    /// The stop of a position just seen open at `entry`, from the ATR.
    fn arm_stop(&mut self, long: bool, entry: Decimal) {
        let gap = self.atr.value().and_then(|a| a.checked_mul(self.settings.atr_stop_mult));
        self.held = Some(long);
        self.best = Some(entry);
        self.stop =
            gap.and_then(|g| if long { entry.checked_sub(g) } else { entry.checked_add(g) });
    }

    fn cooling(&self, now_ms: u64) -> bool {
        let span = u64::from(self.settings.cooldown_hours).saturating_mul(MS_PER_HOUR);
        self.last_exit_ms.is_some_and(|t| now_ms < t.saturating_add(span))
    }

    fn evaluate(&mut self, view: &View<'_>) -> Vec<Intent> {
        let Some(bullet) = view.exchange(BULLET) else { return Vec::new() };
        let Some(market) = bullet.markets.first() else { return Vec::new() };
        self.symbol = Some(market.symbol.clone());
        let leg = self.leg.get_or_insert_with(|| Leg::new(&market.symbol));
        if leg.symbol() != market.symbol {
            return Vec::new();
        }
        let Some(price) = mid(market) else { return Vec::new() };
        if let Some(bar) = self.bars.push_tick(view.now_ms, price, Decimal::ZERO) {
            self.on_bar(&bar);
        }
        if bullet.venue_halt.is_some() {
            return Vec::new();
        }
        if market.position.is_zero() {
            if self.closing.take().is_some() || self.held.is_some() {
                self.exits = self.exits.saturating_add(1);
                self.last_exit_ms = Some(view.now_ms);
                self.alerted = false;
            }
            self.held = None;
            self.stop = None;
            self.best = None;
            return if bullet.path_stop.is_some() {
                Vec::new()
            } else {
                self.enter(market, view.now_ms)
            };
        }
        let long = market.position > Decimal::ZERO;
        if self.held != Some(long) {
            self.arm_stop(long, market.avg_entry.unwrap_or(price));
        }
        if self.closing.is_none() {
            let stopped = self.stop.is_some_and(|s| if long { price <= s } else { price >= s });
            if stopped {
                self.closing = Some("ATR stop");
            } else if self.trend_up.is_some_and(|up| up != long) {
                self.closing = Some("trend reversed");
            }
        }
        if self.closing.is_some() { self.close(market, view.now_ms) } else { Vec::new() }
    }

    fn enter(&mut self, market: &MarketView, now_ms: u64) -> Vec<Intent> {
        let Some(up) = self.cross else { return Vec::new() };
        if !up && !self.settings.allow_short {
            self.cross = None;
            return Vec::new();
        }
        if self.cooling(now_ms) {
            self.note = "cooling down after an exit".into();
            return Vec::new();
        }
        let s = &self.settings;
        let Some(leg) = self.leg.as_mut() else { return Vec::new() };
        let sent = leg.enter(
            market,
            opening_side(up),
            s.trade_usd,
            s.max_position_usd,
            s.slippage_bps,
            s.max_spread_bps,
            &mut self.ids,
            now_ms,
        );
        match sent {
            Ok(intent) => {
                self.cross = None;
                self.entries = self.entries.saturating_add(1);
                self.note = format!("entered {} on a cross", if up { "long" } else { "short" });
                vec![intent]
            }
            Err(skip) => {
                self.note = format!("cross waiting: {}", skip.words());
                Vec::new()
            }
        }
    }

    fn close(&mut self, market: &MarketView, now_ms: u64) -> Vec<Intent> {
        let Some(leg) = self.leg.as_mut() else { return Vec::new() };
        let mut out: Vec<Intent> = leg
            .close(market, self.settings.slippage_bps, &mut self.ids, now_ms)
            .into_iter()
            .collect();
        if leg.close_attempts() >= CLOSE_ALERT_AFTER && !self.alerted {
            self.alerted = true;
            out.push(Intent::Notify(Alert::Raise {
                key: ALERT_CLOSE.into(),
                text: format!(
                    "ma-trend close on {} still open after {CLOSE_ALERT_AFTER} attempts.",
                    market.symbol
                ),
            }));
        }
        out
    }
}

impl StrategyAdapter for MaTrend {
    type Report = MaTrendReport;

    fn start(&mut self, view: &View<'_>) -> Result<Vec<Intent>, StrategyError> {
        self.ids = ClientIdIssuer::own(view.now_ms);
        let mut out = vec![Intent::Notify(Alert::Resolve { key: ALERT_CLOSE.into() })];
        out.extend(self.evaluate(view));
        Ok(out)
    }

    fn on_event(&mut self, event: &Event, view: &View<'_>) -> Vec<Intent> {
        if let Some(leg) = self.leg.as_mut() {
            leg.observe(event);
        }
        match event {
            Event::Tick => self.evaluate(view),
            Event::Market { exchange, event: bb_strategy_sdk::MarketEvent::Book, .. }
                if exchange == BULLET =>
            {
                self.evaluate(view)
            }
            _ => Vec::new(),
        }
    }

    fn stop(&mut self, view: &View<'_>) -> Vec<Intent> {
        let symbol =
            view.exchange(BULLET).and_then(|e| e.markets.first()).map(|m| m.symbol.clone());
        vec![Intent::on(BULLET, ExchangeIntent::CancelAll(symbol))]
    }

    fn report(&self) -> MaTrendReport {
        MaTrendReport::of(self)
    }

    fn history(&self) -> Option<HistoryNeed> {
        let need = self.settings.slow_period.max(self.settings.atr_period).saturating_add(1);
        Some(HistoryNeed {
            interval: CandleInterval::H1,
            want: need.saturating_mul(3).min(MAX_HISTORY),
            need,
        })
    }

    fn warm_up(&mut self, warmup: Warmup) {
        self.warmed = match warmup {
            Warmup::Loaded { candles, source, .. } => {
                for bar in &candles {
                    self.on_bar(bar);
                }
                // A cross in the past is not a signal now: only one at a live close is.
                self.cross = None;
                format!("{} past hourly bars from {source}", candles.len())
            }
            Warmup::Unavailable(why) => format!("live: no past bars ({why})"),
        };
    }
}

#[cfg(test)]
#[path = "strategy_tests.rs"]
mod tests;
