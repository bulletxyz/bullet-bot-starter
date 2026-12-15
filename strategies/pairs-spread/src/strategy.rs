//! The strategy: hourly closes of both markets (warmed up on past hourly candles of each), the
//! window's fit, entries in pairs, exits on the z-score, the stop, the hold time, and a repair that
//! closes both legs whenever they are not a balanced long/short pair.

use std::collections::BTreeMap;

use bb_strategy_sdk::{
    Alert, BULLET, Candle, CandleInterval, Decimal, Event, ExchangeIntent, HistoryNeed, Intent,
    MarketEvent, MarketHistoryNeed, MarketView, StrategyAdapter, StrategyError, View, Warmup,
};
use bb_strategy_support::ClientIdIssuer;
use bb_strategy_support::leg::{Leg, opening_side};
use bb_strategy_support::taker::{mid, spread_bps};

use crate::PairsSpreadReport;
use crate::model::Window;
use crate::settings::PairsSpreadSettings;

pub const ALERT_CLOSE: &str = "pairs_spread_close_failing";
pub const CLOSE_ALERT_AFTER: u32 = 5;
const MS_PER_HOUR: u64 = 3_600_000;
/// Legs further apart than this share of `leg_usd` are not a pair: both are closed.
const MAX_IMBALANCE: Decimal = Decimal::from_parts(25, 0, 0, false, 2);

/// `pairs-spread`'s state.
#[derive(Debug)]
pub struct PairsSpread {
    pub(crate) s: PairsSpreadSettings,
    ids: ClientIdIssuer,
    window: Window,
    a: Leg,
    b: Leg,
    /// The open hour and the last mids of `a` and `b` in it.
    bucket: Option<(u64, Decimal, Decimal)>,
    past: BTreeMap<String, Vec<Candle>>,
    /// The pair held or being entered: `true` long the spread (long `a`, short `b`).
    pub(crate) side: Option<bool>,
    entered_ms: Option<u64>,
    pub(crate) closing: Option<&'static str>,
    alerted: bool,
    last_exit_ms: Option<u64>,
    pub(crate) z: Option<Decimal>,
    pub(crate) beta: Option<Decimal>,
    pub(crate) entries: u64,
    pub(crate) exits: u64,
    pub(crate) note: String,
    pub(crate) warmed: String,
}

impl PairsSpread {
    /// # Errors
    /// Settings out of their bounds.
    pub fn new(s: PairsSpreadSettings) -> Result<Self, StrategyError> {
        s.validate()?;
        Ok(Self {
            ids: ClientIdIssuer::session_seeded(),
            window: Window::new(usize::try_from(s.lookback_hours).unwrap_or(168)),
            a: Leg::new(s.market_a.trim()),
            b: Leg::new(s.market_b.trim()),
            s,
            bucket: None,
            past: BTreeMap::new(),
            side: None,
            entered_ms: None,
            closing: None,
            alerted: false,
            last_exit_ms: None,
            z: None,
            beta: None,
            entries: 0,
            exits: 0,
            note: "warming up".into(),
            warmed: "not yet".into(),
        })
    }

    fn need(&self) -> HistoryNeed {
        let n = self.s.lookback_hours;
        HistoryNeed { interval: CandleInterval::H1, want: n, need: n }
    }

    /// The mids at `now_ms`: a bar of both closes when the hour turns.
    fn record(&mut self, now_ms: u64, pa: Decimal, pb: Decimal) {
        let open = CandleInterval::H1.open_of(now_ms);
        match self.bucket {
            Some((was, la, lb)) if open > was => {
                self.window.push(la, lb);
                self.bucket = Some((open, pa, pb));
            }
            Some((was, _, _)) if open < was => {}
            _ => self.bucket = Some((open, pa, pb)),
        }
    }

    fn cooling(&self, now_ms: u64) -> bool {
        let span = u64::from(self.s.cooldown_hours).saturating_mul(MS_PER_HOUR);
        self.last_exit_ms.is_some_and(|t| now_ms < t.saturating_add(span))
    }

    fn evaluate(&mut self, view: &View<'_>) -> Vec<Intent> {
        let now = view.now_ms;
        let Some(bullet) = view.exchange(BULLET) else { return Vec::new() };
        let (Some(ma), Some(mb)) = (bullet.market(self.a.symbol()), bullet.market(self.b.symbol()))
        else {
            self.note = format!(
                "add {} and {} to exchanges.bullet.markets",
                self.a.symbol(),
                self.b.symbol()
            );
            return Vec::new();
        };
        let (Some(pa), Some(pb)) = (mid(ma), mid(mb)) else { return Vec::new() };
        self.record(now, pa, pb);
        let fit = self.window.fit();
        self.beta = fit.map(|f| f.beta);
        self.z = fit.and_then(|f| f.z(pa, pb));
        if bullet.venue_halt.is_some() {
            return Vec::new();
        }
        let (qa, qb) = (ma.position, mb.position);
        let busy = self.a.busy(now) | self.b.busy(now);
        if self.closing.is_some() {
            if qa.is_zero() && qb.is_zero() {
                self.exited(now);
                return Vec::new();
            }
            return self.close_both(ma, mb, now);
        }
        if qa.is_zero() && qb.is_zero() {
            if self.side.is_some() && !busy {
                self.side = None;
                self.entered_ms = None;
                self.note = "the entry did not fill".into();
            }
            if self.side.is_some() || busy || bullet.path_stop.is_some() {
                return Vec::new();
            }
            return self.enter(ma, mb, now);
        }
        if busy {
            return Vec::new();
        }
        if let Some(why) = self.exit_reason(qa, qb, pa, pb, now) {
            self.closing = Some(why);
            self.note = format!("closing: {why}");
            return self.close_both(ma, mb, now);
        }
        Vec::new()
    }

    /// Why the pair held should close now, if it should.
    fn exit_reason(
        &mut self,
        qa: Decimal,
        qb: Decimal,
        pa: Decimal,
        pb: Decimal,
        now: u64,
    ) -> Option<&'static str> {
        let usd = |q: Decimal, p: Decimal| q.checked_mul(p).map(|v| v.abs());
        let paired = !qa.is_zero() && !qb.is_zero() && (qa > Decimal::ZERO) != (qb > Decimal::ZERO);
        let gap = usd(qa, pa).zip(usd(qb, pb)).and_then(|(x, y)| x.checked_sub(y)).map(|g| g.abs());
        let tolerance = self.s.leg_usd.checked_mul(MAX_IMBALANCE)?;
        if !paired || gap.is_none_or(|g| g > tolerance) {
            return Some("legs not a balanced pair");
        }
        let long = qa > Decimal::ZERO;
        self.side = Some(long);
        let since = *self.entered_ms.get_or_insert(now);
        let held_ms = now.saturating_sub(since);
        if held_ms >= u64::from(self.s.max_hold_hours).saturating_mul(MS_PER_HOUR) {
            return Some("max hold");
        }
        // How far the spread sits on the side entered: a long pair went in at z <= -entry_z.
        let away =
            self.z.and_then(|z| if long { Decimal::ZERO.checked_sub(z) } else { Some(z) })?;
        if away >= self.s.stop_z {
            Some("z stop")
        } else if away <= self.s.exit_z {
            Some("spread reverted")
        } else {
            None
        }
    }

    fn enter(&mut self, ma: &MarketView, mb: &MarketView, now: u64) -> Vec<Intent> {
        if self.cooling(now) {
            self.note = "cooling down after an exit".into();
            return Vec::new();
        }
        let Some(z) = self.z else {
            self.note = format!(
                "warming up: {} of {} hourly bars",
                self.window.bars(),
                self.s.lookback_hours
            );
            return Vec::new();
        };
        if z.abs() < self.s.entry_z {
            self.note = "waiting for the spread to stretch".into();
            return Vec::new();
        }
        // Below zero, `a` is cheap: long the spread (buy `a`, sell `b`).
        let long = z < Decimal::ZERO;
        if z.abs() >= self.s.stop_z {
            self.note = "past the stop z: no entry".into();
            return Vec::new();
        }
        let wide = |m: &MarketView| {
            m.book().and_then(spread_bps).is_none_or(|s| s > self.s.max_spread_bps)
        };
        if wide(ma) || wide(mb) {
            self.note = "a spread is too wide".into();
            return Vec::new();
        }
        let (usd, slip, spread) = (self.s.leg_usd, self.s.slippage_bps, self.s.max_spread_bps);
        let first =
            self.a.enter(ma, opening_side(long), usd, usd, slip, spread, &mut self.ids, now);
        let Ok(first) = first else {
            self.note = "the first leg could not be sized".into();
            return Vec::new();
        };
        let mut out = vec![first];
        // Sent alone, the first leg is closed by the repair once it fills.
        out.extend(
            self.b.enter(mb, opening_side(!long), usd, usd, slip, spread, &mut self.ids, now).ok(),
        );
        self.side = Some(long);
        self.entered_ms = Some(now);
        self.entries = self.entries.saturating_add(1);
        self.note = format!(
            "entered {} the spread at z {}",
            if long { "long" } else { "short" },
            z.round_dp(2)
        );
        out
    }

    fn close_both(&mut self, ma: &MarketView, mb: &MarketView, now: u64) -> Vec<Intent> {
        let slip = self.s.slippage_bps;
        let mut out: Vec<Intent> = self.a.close(ma, slip, &mut self.ids, now).into_iter().collect();
        out.extend(self.b.close(mb, slip, &mut self.ids, now));
        let attempts = self.a.close_attempts().max(self.b.close_attempts());
        if attempts >= CLOSE_ALERT_AFTER && !self.alerted {
            self.alerted = true;
            out.push(Intent::Notify(Alert::Raise {
                key: ALERT_CLOSE.into(),
                text: format!(
                    "pairs-spread close of {} / {} still open after {attempts} attempts.",
                    ma.symbol, mb.symbol
                ),
            }));
        }
        out
    }

    fn exited(&mut self, now: u64) {
        self.closing = None;
        self.side = None;
        self.entered_ms = None;
        self.alerted = false;
        self.last_exit_ms = Some(now);
        self.exits = self.exits.saturating_add(1);
    }

    /// Both markets' past closes, matched by hour, into the window.
    fn seed(&mut self) {
        let (Some(pa), Some(pb)) = (self.past.get(self.a.symbol()), self.past.get(self.b.symbol()))
        else {
            return;
        };
        let by_open: BTreeMap<u64, Decimal> = pb.iter().map(|c| (c.open_ms, c.close)).collect();
        let pairs: Vec<(Decimal, Decimal)> =
            pa.iter().filter_map(|c| by_open.get(&c.open_ms).map(|b| (c.close, *b))).collect();
        for (a, b) in &pairs {
            self.window.push(*a, *b);
        }
        self.warmed = format!("{} past hourly bars of both markets", pairs.len());
    }
}

impl StrategyAdapter for PairsSpread {
    type Report = PairsSpreadReport;

    fn start(&mut self, view: &View<'_>) -> Result<Vec<Intent>, StrategyError> {
        self.ids = ClientIdIssuer::own(view.now_ms);
        let mut out = vec![Intent::Notify(Alert::Resolve { key: ALERT_CLOSE.into() })];
        out.extend(self.evaluate(view));
        Ok(out)
    }

    fn on_event(&mut self, event: &Event, view: &View<'_>) -> Vec<Intent> {
        self.a.observe(event);
        self.b.observe(event);
        match event {
            Event::Tick => self.evaluate(view),
            Event::Market { exchange, event: MarketEvent::Book, .. } if exchange == BULLET => {
                self.evaluate(view)
            }
            _ => Vec::new(),
        }
    }

    fn stop(&mut self, _view: &View<'_>) -> Vec<Intent> {
        vec![Intent::on(BULLET, ExchangeIntent::CancelAll(None))]
    }

    fn report(&self) -> PairsSpreadReport {
        PairsSpreadReport::of(self)
    }

    fn market_histories(&self) -> Vec<MarketHistoryNeed> {
        let need = self.need();
        vec![
            MarketHistoryNeed::for_symbol(self.a.symbol(), need),
            MarketHistoryNeed::for_symbol(self.b.symbol(), need),
        ]
    }

    fn warm_up_market(&mut self, symbol: Option<&str>, _need: HistoryNeed, warmup: Warmup) {
        let Some(symbol) = symbol.filter(|s| *s == self.a.symbol() || *s == self.b.symbol()) else {
            return;
        };
        match warmup {
            Warmup::Loaded { candles, .. } => {
                self.past.insert(symbol.to_string(), candles);
                self.seed();
            }
            Warmup::Unavailable(why) => {
                self.warmed = format!("live: no past bars for {symbol} ({why})");
            }
        }
    }
}

#[cfg(test)]
#[path = "strategy_tests.rs"]
mod tests;
