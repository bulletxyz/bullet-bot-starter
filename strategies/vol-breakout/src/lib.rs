//! Zero-fee taker tight-stop volatility breakout on any Bullet market.
//!
//! - Tracks the rolling high/low channel across `lookback_bars` closed candles of `interval`
//!   (warmed up on start from past candles via `HistoryNeed`).
//! - When flat and live mid clears the channel high by `breakout_buffer_bps`, enters long
//!   `trade_usd` via marketable IOC (and optionally short on a channel breakdown when
//!   `allow_short` is true).
//! - Exits reduce-only IOC on tight fixed `stop_loss_pct`, `trailing_stop_pct` from peak favorable
//!   price since entry, or optional `take_profit_pct`.
//! - Every IOC price is bounded within [`MAX_IOC_BPS_FROM_MID`] of two-sided mid.

use std::collections::VecDeque;

use bb_strategy_sdk::{
    Alert, BULLET, CandleInterval, Decimal, Describe, Descriptor, Event, ExchangeIntent,
    ExchangeNeed, FromSettings, HistoryNeed, Intent, Loosening, MAX_FIELD_TEXT, MarketEvent,
    MarketView, NewOrder, OrderBook, OrderStatus, OrderType, Range, ReportField, SettingKind,
    SettingSpec, Side, StrategyAdapter, StrategyError, StrategyReport, Tier, View, Warmup,
};
use bb_strategy_support::ClientIdIssuer;
use bb_strategy_support::ioc::{MAX_IOC_BPS_FROM_MID, capped_ioc_price, two_sided_mid};
use bb_strategy_support::taker::spread_bps;
use rust_decimal::RoundingStrategy;
use serde::{Deserialize, Serialize};

/// Alert key raised when a reduce-only breakout exit fails [`CLOSE_ALERT_AFTER`] times in a row.
pub const ALERT_CLOSE: &str = "vol_breakout_close_failing";
/// Consecutive close attempts before notifying the owner (closing continues regardless).
pub const CLOSE_ALERT_AFTER: u32 = 5;
/// In-flight entry timeout (ms) if no fill/order event arrives.
pub const ENTRY_SETTLE_MS: u64 = 15_000;
/// Maximum Donchian lookback in bars.
pub const MAX_LOOKBACK_BARS: u32 = 200;

const MS_PER_MIN: u64 = 60_000;
const HUNDRED: Decimal = Decimal::ONE_HUNDRED;
const TEN_THOUSAND: Decimal = Decimal::from_parts(10_000, 0, 0, false, 0);

/// Plain-English knobs for `vol-breakout`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VolBreakoutSettings {
    /// Bar interval for the breakout channel (`1m`, `5m`, `15m`, `30m`, `1h`, `4h`, `1d`).
    #[serde(default = "default_interval")]
    pub interval: String,
    /// Number of closed bars forming the breakout high/low channel (5 to 200).
    #[serde(default = "default_lookback_bars")]
    pub lookback_bars: u32,
    /// Extra basis points past the channel high/low required to confirm a breakout (0 to 200).
    #[serde(default = "default_breakout_buffer_bps")]
    pub breakout_buffer_bps: Decimal,
    /// Dollar notional per breakout trade.
    #[serde(default = "default_trade_usd")]
    pub trade_usd: Decimal,
    /// Tight fixed stop-loss % from entry (0.1 to 25).
    #[serde(default = "default_stop_loss_pct")]
    pub stop_loss_pct: Decimal,
    /// Trailing stop % from peak favorable price since entry (`0` = off).
    #[serde(default = "default_trailing_stop_pct")]
    pub trailing_stop_pct: Decimal,
    /// Optional take-profit % from entry (`0` = ride trend until trailing/fixed stop).
    #[serde(default = "default_take_profit_pct")]
    pub take_profit_pct: Decimal,
    /// Cooldown minutes after an exit before taking another breakout.
    #[serde(default = "default_cooldown_mins")]
    pub cooldown_mins: u32,
    /// Allow shorting breakdowns below the channel low (default `false` = long only).
    #[serde(default)]
    pub allow_short: bool,
    /// IOC cross allowance in basis points from best touch (1 to 200).
    #[serde(default = "default_slippage_bps")]
    pub slippage_bps: Decimal,
    /// No entry while the book's spread is wider than this, in bps (1 to 200).
    #[serde(default = "default_max_spread_bps")]
    pub max_spread_bps: Decimal,
}

fn default_interval() -> String {
    "15m".into()
}
fn default_lookback_bars() -> u32 {
    20
}
fn default_breakout_buffer_bps() -> Decimal {
    Decimal::from(10)
}
fn default_trade_usd() -> Decimal {
    Decimal::from(50)
}
fn default_stop_loss_pct() -> Decimal {
    Decimal::ONE
}
fn default_trailing_stop_pct() -> Decimal {
    Decimal::new(15, 1) // 1.5%
}
fn default_take_profit_pct() -> Decimal {
    Decimal::from(4)
}
fn default_cooldown_mins() -> u32 {
    60
}
fn default_slippage_bps() -> Decimal {
    Decimal::from(10)
}
fn default_max_spread_bps() -> Decimal {
    Decimal::from(20)
}

impl Default for VolBreakoutSettings {
    fn default() -> Self {
        Self {
            interval: default_interval(),
            lookback_bars: default_lookback_bars(),
            breakout_buffer_bps: default_breakout_buffer_bps(),
            trade_usd: default_trade_usd(),
            stop_loss_pct: default_stop_loss_pct(),
            trailing_stop_pct: default_trailing_stop_pct(),
            take_profit_pct: default_take_profit_pct(),
            cooldown_mins: default_cooldown_mins(),
            allow_short: false,
            slippage_bps: default_slippage_bps(),
            max_spread_bps: default_max_spread_bps(),
        }
    }
}

impl VolBreakoutSettings {
    /// Checks parameter bounds and returns the parsed candle interval.
    pub fn validate(&self) -> Result<CandleInterval, StrategyError> {
        let Some(interval) = CandleInterval::parse(&self.interval) else {
            return Err(StrategyError(format!(
                "vol-breakout: interval must be one of {}, got {:?}",
                CandleInterval::NAMES.join(", "),
                self.interval
            )));
        };
        if self.lookback_bars < 5 || self.lookback_bars > MAX_LOOKBACK_BARS {
            return Err(StrategyError(format!(
                "vol-breakout: lookback_bars must be 5 to {MAX_LOOKBACK_BARS}"
            )));
        }
        if self.breakout_buffer_bps < Decimal::ZERO || self.breakout_buffer_bps > Decimal::from(200)
        {
            return Err(StrategyError("vol-breakout: breakout_buffer_bps must be 0 to 200".into()));
        }
        if self.trade_usd < Decimal::ONE {
            return Err(StrategyError("vol-breakout: trade_usd must be at least 1".into()));
        }
        if self.stop_loss_pct < Decimal::new(1, 1) || self.stop_loss_pct > Decimal::from(25) {
            return Err(StrategyError("vol-breakout: stop_loss_pct must be 0.1 to 25".into()));
        }
        if self.trailing_stop_pct < Decimal::ZERO || self.trailing_stop_pct > Decimal::from(25) {
            return Err(StrategyError("vol-breakout: trailing_stop_pct must be 0 to 25".into()));
        }
        if self.take_profit_pct < Decimal::ZERO || self.take_profit_pct > Decimal::from(500) {
            return Err(StrategyError("vol-breakout: take_profit_pct must be 0 to 500".into()));
        }
        if self.slippage_bps <= Decimal::ZERO || self.slippage_bps > MAX_IOC_BPS_FROM_MID {
            return Err(StrategyError(format!(
                "vol-breakout: slippage_bps must be above 0 and at most {MAX_IOC_BPS_FROM_MID}"
            )));
        }
        if self.cooldown_mins == 0 || self.cooldown_mins > 1_440 {
            return Err(StrategyError("vol-breakout: cooldown_mins must be 1 to 1440".into()));
        }
        if self.max_spread_bps <= Decimal::ZERO || self.max_spread_bps > Decimal::from(200) {
            return Err(StrategyError(
                "vol-breakout: max_spread_bps must be above 0 and at most 200".into(),
            ));
        }
        Ok(interval)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BarRange {
    high: Decimal,
    low: Decimal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CloseReason {
    TakeProfit,
    TrailingStop,
    StopLoss,
}

impl CloseReason {
    fn label(self) -> &'static str {
        match self {
            Self::TakeProfit => "take profit",
            Self::TrailingStop => "trailing stop",
            Self::StopLoss => "stop loss",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Closing {
    reason: CloseReason,
    attempts: u32,
    alerted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingEntry {
    client_id: String,
    sent_ms: u64,
}

/// Volatility breakout strategy state.
#[derive(Debug)]
pub struct VolBreakout {
    settings: VolBreakoutSettings,
    interval: CandleInterval,
    client_ids: ClientIdIssuer,
    bars: VecDeque<BarRange>,
    live_bar: Option<(u64, BarRange)>,
    last_mid: Option<Decimal>,
    last_symbol: Option<String>,
    last_position: Decimal,
    last_avg_entry: Option<Decimal>,
    peak_favorable: Option<Decimal>,
    last_exit_ms: Option<u64>,
    pending_entry: Option<PendingEntry>,
    closing: Option<Closing>,
    entries: u64,
    exits: u64,
    warmed: String,
}

impl VolBreakout {
    /// Creates a validated `VolBreakout` instance.
    pub fn new(settings: VolBreakoutSettings) -> Result<Self, StrategyError> {
        let interval = settings.validate()?;
        Ok(Self {
            settings,
            interval,
            client_ids: ClientIdIssuer::session_seeded(),
            bars: VecDeque::new(),
            live_bar: None,
            last_mid: None,
            last_symbol: None,
            last_position: Decimal::ZERO,
            last_avg_entry: None,
            peak_favorable: None,
            last_exit_ms: None,
            pending_entry: None,
            closing: None,
            entries: 0,
            exits: 0,
            warmed: "not yet".into(),
        })
    }

    fn next_client_id(&mut self) -> String {
        self.client_ids.issue()
    }

    fn push_bar(&mut self, bar: BarRange) {
        if bar.high <= Decimal::ZERO || bar.low <= Decimal::ZERO {
            return;
        }
        self.bars.push_back(bar);
        let limit = usize::try_from(self.settings.lookback_bars).unwrap_or(20);
        while self.bars.len() > limit {
            self.bars.pop_front();
        }
    }

    fn record_bar(&mut self, now_ms: u64, mid: Decimal) {
        let open = self.interval.open_of(now_ms);
        match self.live_bar {
            Some((bar_open, range)) if open > bar_open => {
                self.push_bar(range);
                self.live_bar = Some((open, BarRange { high: mid, low: mid }));
            }
            Some((bar_open, range)) if open == bar_open => {
                self.live_bar = Some((
                    bar_open,
                    BarRange { high: range.high.max(mid), low: range.low.min(mid) },
                ));
            }
            Some(_) => {}
            None => self.live_bar = Some((open, BarRange { high: mid, low: mid })),
        }
    }

    /// Closed-bar Donchian channel `(high, low)` once `lookback_bars` are loaded.
    #[must_use]
    pub fn channel(&self) -> Option<(Decimal, Decimal)> {
        let need = usize::try_from(self.settings.lookback_bars).unwrap_or(20);
        if self.bars.len() < need {
            return None;
        }
        let high = self.bars.iter().map(|b| b.high).max()?;
        let low = self.bars.iter().map(|b| b.low).min()?;
        Some((high, low))
    }

    fn observe_view(&mut self, view: &View<'_>) -> Option<Decimal> {
        let market = view.sole_market(BULLET)?;
        self.last_symbol = Some(market.symbol.clone());
        self.last_position = market.position;
        self.last_avg_entry = market.avg_entry;
        let mid = market.book().and_then(two_sided_mid)?;
        self.last_mid = Some(mid);
        self.record_bar(view.now_ms, mid);
        match market.position.cmp(&Decimal::ZERO) {
            std::cmp::Ordering::Greater => {
                self.peak_favorable = Some(self.peak_favorable.map_or(mid, |p| p.max(mid)));
            }
            std::cmp::Ordering::Less => {
                self.peak_favorable = Some(self.peak_favorable.map_or(mid, |p| p.min(mid)));
            }
            std::cmp::Ordering::Equal => {
                self.peak_favorable = None;
            }
        }
        Some(mid)
    }

    fn check_exit(
        &self,
        mid: Decimal,
        position: Decimal,
        avg_entry: Option<Decimal>,
    ) -> Option<CloseReason> {
        if position.is_zero() {
            return None;
        }
        let is_long = position > Decimal::ZERO;
        if let Some(entry) = avg_entry.filter(|e| *e > Decimal::ZERO) {
            let pnl_pct = if is_long {
                mid.checked_sub(entry)?.checked_mul(HUNDRED)?.checked_div(entry)?
            } else {
                entry.checked_sub(mid)?.checked_mul(HUNDRED)?.checked_div(entry)?
            };
            if self.settings.take_profit_pct > Decimal::ZERO
                && pnl_pct >= self.settings.take_profit_pct
            {
                return Some(CloseReason::TakeProfit);
            }
            if pnl_pct <= Decimal::ZERO.checked_sub(self.settings.stop_loss_pct)? {
                return Some(CloseReason::StopLoss);
            }
        }
        if self.settings.trailing_stop_pct > Decimal::ZERO
            && let Some(peak) = self.peak_favorable.filter(|p| *p > Decimal::ZERO)
        {
            let pullback_pct = if is_long {
                peak.checked_sub(mid)?.checked_mul(HUNDRED)?.checked_div(peak)?
            } else {
                mid.checked_sub(peak)?.checked_mul(HUNDRED)?.checked_div(peak)?
            };
            if pullback_pct >= self.settings.trailing_stop_pct {
                return Some(CloseReason::TrailingStop);
            }
        }
        None
    }

    fn close_intent(&mut self, market: &MarketView, mid: Decimal) -> Vec<Intent> {
        let Some(mut closing) = self.closing else {
            return Vec::new();
        };
        if market.position.is_zero() {
            self.closing = None;
            return Vec::new();
        }
        let (side, qty) = if market.position > Decimal::ZERO {
            (Side::Sell, market.position)
        } else {
            (Side::Buy, market.position.abs())
        };
        let touch = match side {
            Side::Sell => market.book().and_then(OrderBook::best_bid).map_or(mid, |l| l.price),
            Side::Buy => market.book().and_then(OrderBook::best_ask).map_or(mid, |l| l.price),
        };
        let mult = Decimal::from(closing.attempts.saturating_add(1).min(10));
        let slip = self
            .settings
            .slippage_bps
            .checked_mul(mult)
            .unwrap_or(MAX_IOC_BPS_FROM_MID)
            .min(MAX_IOC_BPS_FROM_MID);
        let Some(raw_price) = capped_ioc_price(side, touch, mid, slip, MAX_IOC_BPS_FROM_MID) else {
            return Vec::new();
        };
        let Some(price) = round_price(raw_price, side, market.facts.tick_size) else {
            return Vec::new();
        };
        closing.attempts = closing.attempts.saturating_add(1);
        let mut out = Vec::new();
        if closing.attempts >= CLOSE_ALERT_AFTER && !closing.alerted {
            closing.alerted = true;
            out.push(Intent::Notify(Alert::Raise {
                key: ALERT_CLOSE.into(),
                text: format!(
                    "vol-breakout {} exit on {} still open after {} attempts (position {}).",
                    closing.reason.label(),
                    market.symbol,
                    closing.attempts,
                    market.position.normalize()
                ),
            }));
        }
        self.closing = Some(closing);
        let client_id = self.next_client_id();
        out.push(Intent::on(
            BULLET,
            ExchangeIntent::Place(NewOrder {
                symbol: market.symbol.clone(),
                side,
                order_type: OrderType::Market,
                price,
                quantity: qty,
                client_id: Some(client_id),
                reduce_only: true,
                protect: None,
            }),
        ));
        out
    }

    fn size_trade(&self, market: &MarketView, mid: Decimal) -> Option<Decimal> {
        let raw_qty = self.settings.trade_usd.checked_div(mid)?;
        let qty = match market.facts.step_size.filter(|s| *s > Decimal::ZERO) {
            Some(step) => raw_qty.checked_div(step)?.floor().checked_mul(step)?.normalize(),
            None => raw_qty.round_dp_with_strategy(6, RoundingStrategy::ToZero).normalize(),
        };
        (qty > Decimal::ZERO).then_some(qty)
    }

    fn evaluate(&mut self, view: &View<'_>, allow_close_retry: bool) -> Vec<Intent> {
        let Some(mid) = self.observe_view(view) else {
            return Vec::new();
        };
        let (Some(bullet), Some(market)) = (view.exchange(BULLET), view.sole_market(BULLET)) else {
            return Vec::new();
        };

        if let Some(pending) = &self.pending_entry
            && view.now_ms >= pending.sent_ms.saturating_add(ENTRY_SETTLE_MS)
        {
            self.pending_entry = None;
        }

        if market.position.is_zero() && self.closing.is_some() {
            self.closing = None;
            self.peak_favorable = None;
            self.exits = self.exits.saturating_add(1);
            self.last_exit_ms = Some(view.now_ms);
        }

        if bullet.venue_halt.is_some() {
            return Vec::new();
        }

        if self.closing.is_none()
            && let Some(reason) = self.check_exit(mid, market.position, market.avg_entry)
        {
            self.closing = Some(Closing { reason, attempts: 0, alerted: false });
            self.pending_entry = None;
            return self.close_intent(market, mid);
        }
        if self.closing.is_some() {
            return if allow_close_retry { self.close_intent(market, mid) } else { Vec::new() };
        }

        if !market.position.is_zero() || bullet.path_stop.is_some() || self.pending_entry.is_some()
        {
            return Vec::new();
        }
        if let Some(last_exit) = self.last_exit_ms {
            let cooldown_ms = u64::from(self.settings.cooldown_mins).saturating_mul(MS_PER_MIN);
            if view.now_ms < last_exit.saturating_add(cooldown_ms) {
                return Vec::new();
            }
        }
        let Some((chan_high, chan_low)) = self.channel() else {
            return Vec::new();
        };
        let Some(buf) = self.settings.breakout_buffer_bps.checked_div(TEN_THOUSAND) else {
            return Vec::new();
        };
        let Some(long_trigger) =
            Decimal::ONE.checked_add(buf).and_then(|m| chan_high.checked_mul(m))
        else {
            return Vec::new();
        };
        let Some(short_trigger) =
            Decimal::ONE.checked_sub(buf).and_then(|m| chan_low.checked_mul(m))
        else {
            return Vec::new();
        };
        let side = if mid >= long_trigger {
            Some(Side::Buy)
        } else if self.settings.allow_short && mid <= short_trigger {
            Some(Side::Sell)
        } else {
            None
        };
        let Some(side) = side else {
            return Vec::new();
        };
        if market.book().and_then(spread_bps).is_none_or(|bps| bps > self.settings.max_spread_bps) {
            return Vec::new();
        }

        let Some(qty) = self.size_trade(market, mid) else {
            return Vec::new();
        };
        let touch = match side {
            Side::Buy => market.book().and_then(OrderBook::best_ask).map_or(mid, |l| l.price),
            Side::Sell => market.book().and_then(OrderBook::best_bid).map_or(mid, |l| l.price),
        };
        let Some(raw_price) =
            capped_ioc_price(side, touch, mid, self.settings.slippage_bps, MAX_IOC_BPS_FROM_MID)
        else {
            return Vec::new();
        };
        let Some(price) = round_price(raw_price, side, market.facts.tick_size) else {
            return Vec::new();
        };
        let client_id = self.next_client_id();
        self.pending_entry =
            Some(PendingEntry { client_id: client_id.clone(), sent_ms: view.now_ms });
        vec![Intent::on(
            BULLET,
            ExchangeIntent::Place(NewOrder {
                symbol: market.symbol.clone(),
                side,
                order_type: OrderType::Market,
                price,
                quantity: qty,
                client_id: Some(client_id),
                reduce_only: false,
                protect: None,
            }),
        )]
    }

    fn clear_pending_if(&mut self, client_id: Option<&str>) {
        if self
            .pending_entry
            .as_ref()
            .is_some_and(|p| client_id.is_some_and(|id| id == p.client_id))
        {
            self.pending_entry = None;
        }
    }
}

fn round_price(raw: Decimal, side: Side, tick: Option<Decimal>) -> Option<Decimal> {
    let price = match tick.filter(|t| *t > Decimal::ZERO) {
        Some(t) => {
            let steps = raw.checked_div(t)?;
            let steps = if side == Side::Buy { steps.ceil() } else { steps.floor() };
            steps.checked_mul(t)?
        }
        None => raw,
    };
    (price > Decimal::ZERO).then_some(price)
}

fn cut(text: &str) -> String {
    text.chars().take(MAX_FIELD_TEXT).collect()
}

/// Strategy report rendered on the owner's dashboard and MCP briefings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolBreakoutReport {
    pub symbol: Option<String>,
    pub bars: usize,
    pub lookback: u32,
    pub channel_high: Option<Decimal>,
    pub channel_low: Option<Decimal>,
    pub peak_favorable: Option<Decimal>,
    pub entries: u64,
    pub exits: u64,
    pub closing: Option<&'static str>,
    pub warmed: String,
}

impl StrategyReport for VolBreakoutReport {
    fn headline(&self) -> String {
        let sym = self.symbol.as_deref().unwrap_or("market");
        if let Some(reason) = self.closing {
            return format!("Exiting {sym} breakout ({reason})");
        }
        match (self.channel_high, self.channel_low) {
            (Some(h), Some(l)) => format!(
                "Vol breakout {sym}: channel {}..{} ({} entries)",
                l.round_dp(4).normalize(),
                h.round_dp(4).normalize(),
                self.entries
            ),
            _ => format!("Vol breakout {sym}: warming up {}/{} bars", self.bars, self.lookback),
        }
    }

    fn fields(&self) -> Vec<ReportField> {
        let mut fields = vec![
            ReportField::number("bars", Decimal::from(self.bars)),
            ReportField::number("entries", Decimal::from(self.entries)),
            ReportField::number("exits", Decimal::from(self.exits)),
            ReportField::text("warmed_up", cut(&self.warmed)),
        ];
        fields.extend(self.channel_high.map(|v| ReportField::number("channel_high", v)));
        fields.extend(self.channel_low.map(|v| ReportField::number("channel_low", v)));
        fields.extend(self.peak_favorable.map(|v| ReportField::number("peak_favorable", v)));
        fields.extend(self.closing.map(|c| ReportField::text("closing", c)));
        fields
    }
}

impl StrategyAdapter for VolBreakout {
    type Report = VolBreakoutReport;

    fn start(&mut self, view: &View<'_>) -> Result<Vec<Intent>, StrategyError> {
        self.client_ids = ClientIdIssuer::own(view.now_ms);
        let mut out = vec![Intent::Notify(Alert::Resolve { key: ALERT_CLOSE.into() })];
        out.extend(self.evaluate(view, false));
        Ok(out)
    }

    fn on_event(&mut self, event: &Event, view: &View<'_>) -> Vec<Intent> {
        match event {
            Event::Market { exchange, event, .. } if exchange == BULLET => {
                match event {
                    MarketEvent::Book => self.evaluate(view, false),
                    MarketEvent::Fill(trade) => {
                        self.observe_view(view);
                        if self.pending_entry.as_ref().is_some_and(|p| {
                            trade.client_id.as_deref() == Some(p.client_id.as_str())
                        }) {
                            self.pending_entry = None;
                            self.entries = self.entries.saturating_add(1);
                            self.peak_favorable = Some(trade.price);
                        } else if self.last_position.is_zero() && self.closing.is_some() {
                            self.closing = None;
                            self.peak_favorable = None;
                            self.exits = self.exits.saturating_add(1);
                            self.last_exit_ms = Some(view.now_ms);
                        }
                        Vec::new()
                    }
                    MarketEvent::Order(order)
                        if matches!(
                            order.status,
                            OrderStatus::Cancelled | OrderStatus::Rejected | OrderStatus::Filled
                        ) =>
                    {
                        self.clear_pending_if(order.client_id.as_deref());
                        Vec::new()
                    }
                    MarketEvent::Order(_) | MarketEvent::Mark(_) | MarketEvent::PublicTrade(_) => {
                        Vec::new()
                    }
                }
            }
            Event::Tick => self.evaluate(view, true),
            Event::Outcome {
                intent: Intent::On { intent: ExchangeIntent::Place(order), .. },
                result,
            } if !result.success => {
                self.clear_pending_if(order.client_id.as_deref());
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn stop(&mut self, view: &View<'_>) -> Vec<Intent> {
        self.pending_entry = None;
        let symbol = view.sole_market(BULLET).map(|m| m.symbol.clone());
        vec![Intent::on(BULLET, ExchangeIntent::CancelAll(symbol))]
    }

    fn report(&self) -> VolBreakoutReport {
        let (channel_high, channel_low) = match self.channel() {
            Some((h, l)) => (Some(h), Some(l)),
            None => (None, None),
        };
        VolBreakoutReport {
            symbol: self.last_symbol.clone(),
            bars: self.bars.len(),
            lookback: self.settings.lookback_bars,
            channel_high,
            channel_low,
            peak_favorable: self.peak_favorable,
            entries: self.entries,
            exits: self.exits,
            closing: self.closing.map(|c| c.reason.label()),
            warmed: self.warmed.clone(),
        }
    }

    fn history(&self) -> Option<HistoryNeed> {
        Some(HistoryNeed {
            interval: self.interval,
            want: self.settings.lookback_bars,
            need: self.settings.lookback_bars,
        })
    }

    fn warm_up(&mut self, warmup: Warmup) {
        self.warmed = match warmup {
            Warmup::Loaded { candles, source, .. } => {
                for candle in &candles {
                    self.push_bar(BarRange { high: candle.high, low: candle.low });
                }
                format!("{} past bars from {source}", candles.len())
            }
            Warmup::Unavailable(why) => format!("live: no past bars ({why})"),
        };
    }
}

impl FromSettings for VolBreakout {
    fn from_settings(settings: &str) -> Result<Self, StrategyError> {
        let parsed: VolBreakoutSettings = serde_json::from_str(settings)
            .map_err(|e| StrategyError(format!("vol-breakout settings: {e}")))?;
        Self::new(parsed)
    }
}

impl Describe for VolBreakout {
    const NAME: &'static str = "vol-breakout";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    fn describe() -> Descriptor {
        let d = Decimal::from;
        let interval = SettingSpec {
            kind: SettingKind::Choice(CandleInterval::NAMES.iter().map(|n| (*n).into()).collect()),
            ..SettingSpec::int(
                "interval",
                2,
                Range::new(d(0), d(6)),
                "Bar length for the breakout channel.",
            )
        };
        Descriptor {
            summary: "Zero-fee taker tight-stop volatility breakout: buys breakouts above the \
                      rolling channel high with fixed stop-loss, trailing stop, and optional TP."
                .into(),
            settings: vec![
                interval,
                SettingSpec::int(
                    "lookback_bars",
                    default_lookback_bars(),
                    Range::new(d(5), d(i64::from(MAX_LOOKBACK_BARS))),
                    "Closed bars in the breakout channel.",
                ),
                SettingSpec::decimal(
                    "breakout_buffer_bps",
                    default_breakout_buffer_bps(),
                    Range::new(Decimal::ZERO, d(200)),
                    "Extra bps past the channel high/low required to confirm a breakout.",
                ),
                SettingSpec::decimal(
                    "trade_usd",
                    default_trade_usd(),
                    Range::new(Decimal::ONE, d(100_000)),
                    "Dollar notional per breakout trade.",
                )
                .tier(Tier::Limit)
                .loosening(Loosening::Up),
                SettingSpec::decimal(
                    "stop_loss_pct",
                    default_stop_loss_pct(),
                    Range::new(Decimal::new(1, 1), d(25)),
                    "Fixed stop-loss % from entry.",
                ),
                SettingSpec::decimal(
                    "trailing_stop_pct",
                    default_trailing_stop_pct(),
                    Range::new(Decimal::ZERO, d(25)),
                    "Trailing stop % from peak favorable price (0 = off).",
                ),
                SettingSpec::decimal(
                    "take_profit_pct",
                    default_take_profit_pct(),
                    Range::new(Decimal::ZERO, d(500)),
                    "Take-profit % from entry (0 = ride until trailing/fixed stop).",
                ),
                SettingSpec::int(
                    "cooldown_mins",
                    default_cooldown_mins(),
                    Range::new(Decimal::ONE, d(1_440)),
                    "Cooldown minutes after an exit before taking another breakout.",
                ),
                SettingSpec::decimal(
                    "slippage_bps",
                    default_slippage_bps(),
                    Range::new(Decimal::ONE, MAX_IOC_BPS_FROM_MID),
                    "IOC cross limit in basis points from best touch.",
                ),
                SettingSpec::decimal(
                    "max_spread_bps",
                    default_max_spread_bps(),
                    Range::new(Decimal::ONE, d(200)),
                    "No entry while the book's spread is wider than this (bps).",
                ),
            ],
            settings_schema: schemars::schema_for!(VolBreakoutSettings),
            exchanges: vec![ExchangeNeed::new(BULLET)],
            ..Descriptor::default()
        }
    }
}

bb_strategy_sdk::export_strategy!(VolBreakout);

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
