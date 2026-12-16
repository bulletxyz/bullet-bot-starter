//! The strategy: hourly bars from the book's mid (warmed up on past hourly candles), the trend from
//! a fast and a slow EMA, and the signals' gate; a fixed % stop from the entry.

use bb_strategy_sdk::{
    Alert, BULLET, CandleInterval, Decimal, Event, ExchangeIntent, HistoryNeed, Intent,
    MarketEvent, MarketView, StrategyAdapter, StrategyError, View, Warmup,
};
use bb_strategy_support::ClientIdIssuer;
use bb_strategy_support::indicators::{CandleResampler, Ema};
use bb_strategy_support::leg::{Leg, opening_side};
use bb_strategy_support::taker::mid;

use crate::SignalTiltReport;
use crate::settings::SignalTiltSettings;
use crate::votes::{against, gate, votes};

pub const ALERT_CLOSE: &str = "signal_tilt_close_failing";
pub const CLOSE_ALERT_AFTER: u32 = 5;
const MS_PER_HOUR: u64 = 3_600_000;
const MAX_HISTORY: u32 = 999;

/// `signal-tilt`'s state.
#[derive(Debug)]
pub struct SignalTilt {
    pub(crate) s: SignalTiltSettings,
    ids: ClientIdIssuer,
    fast: Ema,
    slow: Ema,
    bars: CandleResampler,
    leg: Option<Leg>,
    /// Fast above slow at the last close.
    pub(crate) trend_up: Option<bool>,
    pub(crate) closing: Option<&'static str>,
    alerted: bool,
    held: bool,
    last_exit_ms: Option<u64>,
    pub(crate) symbol: Option<String>,
    pub(crate) entries: u64,
    pub(crate) exits: u64,
    pub(crate) note: String,
    pub(crate) warmed: String,
}

impl SignalTilt {
    /// # Errors
    /// Settings out of their bounds.
    pub fn new(s: SignalTiltSettings) -> Result<Self, StrategyError> {
        s.validate()?;
        let len = |n: u32| usize::try_from(n).unwrap_or(1);
        Ok(Self {
            fast: Ema::new(len(s.fast_period)),
            slow: Ema::new(len(s.slow_period)),
            bars: CandleResampler::new(CandleInterval::H1),
            s,
            ids: ClientIdIssuer::session_seeded(),
            leg: None,
            trend_up: None,
            closing: None,
            alerted: false,
            held: false,
            last_exit_ms: None,
            symbol: None,
            entries: 0,
            exits: 0,
            note: "warming up".into(),
            warmed: "not yet".into(),
        })
    }

    fn on_close(&mut self, close: Decimal) {
        let (fast, slow) = (self.fast.push(close), self.slow.push(close));
        if let (Some(f), Some(s)) = (fast, slow) {
            self.trend_up = Some(f > s);
        }
    }

    fn cooling(&self, now_ms: u64) -> bool {
        let span = u64::from(self.s.cooldown_hours).saturating_mul(MS_PER_HOUR);
        self.last_exit_ms.is_some_and(|t| now_ms < t.saturating_add(span))
    }

    /// Whether `price` is `stop_loss_pct` past `entry` against a position on `long`'s side.
    fn stopped(&self, long: bool, entry: Decimal, price: Decimal) -> bool {
        let Some(frac) = self.s.stop_loss_pct.checked_div(Decimal::ONE_HUNDRED) else {
            return false;
        };
        let level = if long {
            Decimal::ONE.checked_sub(frac).and_then(|m| entry.checked_mul(m))
        } else {
            Decimal::ONE.checked_add(frac).and_then(|m| entry.checked_mul(m))
        };
        level.is_some_and(|l| if long { price <= l } else { price >= l })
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
            self.on_close(bar.close);
        }
        if bullet.venue_halt.is_some() {
            return Vec::new();
        }
        let votes = votes(&self.s, view.signals);
        if market.position.is_zero() {
            if self.held || self.closing.take().is_some() {
                self.held = false;
                self.alerted = false;
                self.exits = self.exits.saturating_add(1);
                self.last_exit_ms = Some(view.now_ms);
            }
            if bullet.path_stop.is_some() {
                return Vec::new();
            }
            return self.enter(market, &votes, view.now_ms);
        }
        self.held = true;
        let long = market.position > Decimal::ZERO;
        if self.closing.is_none() {
            let entry = market.avg_entry.unwrap_or(price);
            self.closing = if self.stopped(long, entry, price) {
                Some("stop loss")
            } else if self.trend_up.is_some_and(|up| up != long) {
                Some("trend reversed")
            } else {
                against(&votes, long).map(|_| "a signal turned against it")
            };
        }
        if self.closing.is_some() { self.close(market, view.now_ms) } else { Vec::new() }
    }

    fn enter(
        &mut self,
        market: &MarketView,
        votes: &[(&'static str, crate::votes::Vote)],
        now: u64,
    ) -> Vec<Intent> {
        let Some(up) = self.trend_up else {
            self.note = "warming up the averages".into();
            return Vec::new();
        };
        if !up && !self.s.allow_short {
            self.note = "downtrend: standing aside (long only)".into();
            return Vec::new();
        }
        if let Err(why) = gate(votes, up, self.s.min_agree) {
            self.note = format!("standing aside: {why}");
            return Vec::new();
        }
        if self.cooling(now) {
            self.note = "cooling down after an exit".into();
            return Vec::new();
        }
        let s = &self.s;
        let Some(leg) = self.leg.as_mut() else { return Vec::new() };
        match leg.enter(
            market,
            opening_side(up),
            s.trade_usd,
            s.max_position_usd,
            s.slippage_bps,
            s.max_spread_bps,
            &mut self.ids,
            now,
        ) {
            Ok(intent) => {
                self.entries = self.entries.saturating_add(1);
                self.note =
                    format!("entered {} with the signals", if up { "long" } else { "short" });
                vec![intent]
            }
            Err(skip) => {
                self.note = format!("signals agree, waiting: {}", skip.words());
                Vec::new()
            }
        }
    }

    fn close(&mut self, market: &MarketView, now: u64) -> Vec<Intent> {
        let Some(leg) = self.leg.as_mut() else { return Vec::new() };
        let mut out: Vec<Intent> =
            leg.close(market, self.s.slippage_bps, &mut self.ids, now).into_iter().collect();
        if leg.close_attempts() >= CLOSE_ALERT_AFTER && !self.alerted {
            self.alerted = true;
            out.push(Intent::Notify(Alert::Raise {
                key: ALERT_CLOSE.into(),
                text: format!(
                    "signal-tilt close on {} still open after {CLOSE_ALERT_AFTER} attempts.",
                    market.symbol
                ),
            }));
        }
        out
    }
}

impl StrategyAdapter for SignalTilt {
    type Report = SignalTiltReport;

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
            Event::Tick | Event::Signal(_) => self.evaluate(view),
            Event::Market { exchange, event: MarketEvent::Book, .. } if exchange == BULLET => {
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

    fn report(&self) -> SignalTiltReport {
        SignalTiltReport::of(self)
    }

    fn history(&self) -> Option<HistoryNeed> {
        let need = self.s.slow_period.saturating_add(1);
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
                    self.on_close(bar.close);
                }
                format!("{} past hourly bars from {source}", candles.len())
            }
            Warmup::Unavailable(why) => format!("live: no past bars ({why})"),
        };
    }
}

#[cfg(test)]
#[path = "strategy_tests.rs"]
mod tests;
