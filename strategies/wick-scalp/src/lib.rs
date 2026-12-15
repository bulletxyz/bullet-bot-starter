//! Zero-fee taker wick / mean-reversion scalp on any Bullet market.
//!
//! - Tracks a rolling SMA over `ma_period` closed bars of `interval` (warmed up from past candles).
//! - When flat and live mid drops `wick_pct`% below the SMA, buys `trade_usd` via marketable IOC.
//!   When `allow_short` is true and live mid spikes `wick_pct`% above the SMA, sells short `trade_usd`.
//! - Exits the full position reduce-only IOC when price reverts to the SMA, hits `take_profit_pct`,
//!   hits `stop_loss_pct`, or exceeds `max_hold_mins`.
//! - Every IOC price is capped within [`MAX_IOC_BPS_FROM_MID`] of two-sided mid.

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

/// Alert key raised when a reduce-only scalp exit fails [`CLOSE_ALERT_AFTER`] attempts in a row.
pub const ALERT_CLOSE: &str = "wick_scalp_close_failing";
/// Consecutive close attempts before notifying the owner (closing continues regardless).
pub const CLOSE_ALERT_AFTER: u32 = 5;
/// In-flight entry timeout (ms) if no fill/order update arrives.
pub const ENTRY_SETTLE_MS: u64 = 15_000;
/// Maximum SMA lookback period in bars.
pub const MAX_MA_PERIOD: u32 = 200;

const MS_PER_MIN: u64 = 60_000;
const HUNDRED: Decimal = Decimal::ONE_HUNDRED;

/// Plain-English settings for `wick-scalp`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WickScalpSettings {
    /// Bar interval for the reference moving average (`1m`, `5m`, `15m`, `30m`, `1h`).
    #[serde(default = "default_interval")]
    pub interval: String,
    /// Bars in the moving average (5 to 200).
    #[serde(default = "default_ma_period")]
    pub ma_period: u32,
    /// Minimum % deviation from the moving average to fade a wick (0.1 to 25).
    #[serde(default = "default_wick_pct")]
    pub wick_pct: Decimal,
    /// Dollar notional of each scalp trade.
    #[serde(default = "default_trade_usd")]
    pub trade_usd: Decimal,
    /// Take-profit % from entry (0.05 to 50).
    #[serde(default = "default_take_profit_pct")]
    pub take_profit_pct: Decimal,
    /// Stop-loss % from entry (0.05 to 25).
    #[serde(default = "default_stop_loss_pct")]
    pub stop_loss_pct: Decimal,
    /// Maximum minutes to hold a scalp before exiting reduce-only (`0` = no time stop).
    #[serde(default = "default_max_hold_mins")]
    pub max_hold_mins: u32,
    /// Cooldown minutes after a close before taking another scalp.
    #[serde(default = "default_cooldown_mins")]
    pub cooldown_mins: u32,
    /// Allow shorting upward wicks above the moving average (default `false` = long only).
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
    "5m".into()
}
fn default_ma_period() -> u32 {
    20
}
fn default_wick_pct() -> Decimal {
    Decimal::ONE
}
fn default_trade_usd() -> Decimal {
    Decimal::from(50)
}
fn default_take_profit_pct() -> Decimal {
    Decimal::new(6, 1) // 0.6%
}
fn default_stop_loss_pct() -> Decimal {
    Decimal::new(6, 1) // 0.6%
}
fn default_max_hold_mins() -> u32 {
    30
}
fn default_cooldown_mins() -> u32 {
    30
}
fn default_slippage_bps() -> Decimal {
    Decimal::from(10)
}
fn default_max_spread_bps() -> Decimal {
    Decimal::from(20)
}

impl Default for WickScalpSettings {
    fn default() -> Self {
        Self {
            interval: default_interval(),
            ma_period: default_ma_period(),
            wick_pct: default_wick_pct(),
            trade_usd: default_trade_usd(),
            take_profit_pct: default_take_profit_pct(),
            stop_loss_pct: default_stop_loss_pct(),
            max_hold_mins: default_max_hold_mins(),
            cooldown_mins: default_cooldown_mins(),
            allow_short: false,
            slippage_bps: default_slippage_bps(),
            max_spread_bps: default_max_spread_bps(),
        }
    }
}

impl WickScalpSettings {
    /// Validates all bounds and returns the parsed candle interval.
    pub fn validate(&self) -> Result<CandleInterval, StrategyError> {
        let Some(interval) = CandleInterval::parse(&self.interval) else {
            return Err(StrategyError(format!(
                "wick-scalp: interval must be one of {}, got {:?}",
                CandleInterval::NAMES.join(", "),
                self.interval
            )));
        };
        if self.ma_period < 5 || self.ma_period > MAX_MA_PERIOD {
            return Err(StrategyError(format!(
                "wick-scalp: ma_period must be 5 to {MAX_MA_PERIOD}"
            )));
        }
        if self.wick_pct < Decimal::new(1, 1) || self.wick_pct > Decimal::from(25) {
            return Err(StrategyError("wick-scalp: wick_pct must be 0.1 to 25".into()));
        }
        if self.trade_usd < Decimal::ONE {
            return Err(StrategyError("wick-scalp: trade_usd must be at least 1".into()));
        }
        if self.take_profit_pct <= Decimal::ZERO || self.take_profit_pct > Decimal::from(50) {
            return Err(StrategyError(
                "wick-scalp: take_profit_pct must be above 0 and at most 50".into(),
            ));
        }
        if self.stop_loss_pct <= Decimal::ZERO || self.stop_loss_pct > Decimal::from(25) {
            return Err(StrategyError(
                "wick-scalp: stop_loss_pct must be above 0 and at most 25".into(),
            ));
        }
        if self.slippage_bps <= Decimal::ZERO || self.slippage_bps > MAX_IOC_BPS_FROM_MID {
            return Err(StrategyError(format!(
                "wick-scalp: slippage_bps must be above 0 and at most {MAX_IOC_BPS_FROM_MID}"
            )));
        }
        if self.cooldown_mins == 0 || self.cooldown_mins > 1_440 {
            return Err(StrategyError("wick-scalp: cooldown_mins must be 1 to 1440".into()));
        }
        if self.max_spread_bps <= Decimal::ZERO || self.max_spread_bps > Decimal::from(200) {
            return Err(StrategyError(
                "wick-scalp: max_spread_bps must be above 0 and at most 200".into(),
            ));
        }
        Ok(interval)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CloseReason {
    MeanRevert,
    TakeProfit,
    StopLoss,
    TimeStop,
}

impl CloseReason {
    fn label(self) -> &'static str {
        match self {
            Self::MeanRevert => "mean revert",
            Self::TakeProfit => "take profit",
            Self::StopLoss => "stop loss",
            Self::TimeStop => "time stop",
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

/// Wick / mean-reversion scalp strategy state.
#[derive(Debug)]
pub struct WickScalp {
    settings: WickScalpSettings,
    interval: CandleInterval,
    client_ids: ClientIdIssuer,
    closes_ma: VecDeque<Decimal>,
    live_bar: Option<(u64, Decimal)>,
    last_mid: Option<Decimal>,
    last_symbol: Option<String>,
    last_position: Decimal,
    last_avg_entry: Option<Decimal>,
    opened_ms: Option<u64>,
    last_exit_ms: Option<u64>,
    pending_entry: Option<PendingEntry>,
    closing: Option<Closing>,
    entries: u64,
    exits: u64,
    warmed: String,
}

impl WickScalp {
    /// Creates a validated `WickScalp` instance.
    pub fn new(settings: WickScalpSettings) -> Result<Self, StrategyError> {
        let interval = settings.validate()?;
        Ok(Self {
            settings,
            interval,
            client_ids: ClientIdIssuer::session_seeded(),
            closes_ma: VecDeque::new(),
            live_bar: None,
            last_mid: None,
            last_symbol: None,
            last_position: Decimal::ZERO,
            last_avg_entry: None,
            opened_ms: None,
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

    fn push_bar_close(&mut self, close: Decimal) {
        if close <= Decimal::ZERO {
            return;
        }
        self.closes_ma.push_back(close);
        let limit = usize::try_from(self.settings.ma_period).unwrap_or(20);
        while self.closes_ma.len() > limit {
            self.closes_ma.pop_front();
        }
    }

    fn record_bar(&mut self, now_ms: u64, mid: Decimal) {
        let open = self.interval.open_of(now_ms);
        match self.live_bar {
            Some((bar_open, close)) if open > bar_open => {
                self.push_bar_close(close);
                self.live_bar = Some((open, mid));
            }
            Some((bar_open, _)) if open < bar_open => {}
            _ => self.live_bar = Some((open, mid)),
        }
    }

    /// Reference SMA once `ma_period` closed bars are loaded.
    #[must_use]
    pub fn average(&self) -> Option<Decimal> {
        let need = usize::try_from(self.settings.ma_period).unwrap_or(20);
        if self.closes_ma.len() < need {
            return None;
        }
        let sum = self.closes_ma.iter().try_fold(Decimal::ZERO, |acc, c| acc.checked_add(*c))?;
        sum.checked_div(Decimal::from(self.settings.ma_period))
    }

    fn observe_view(&mut self, view: &View<'_>) -> Option<Decimal> {
        let market = view.sole_market(BULLET)?;
        self.last_symbol = Some(market.symbol.clone());
        self.last_position = market.position;
        self.last_avg_entry = market.avg_entry;
        if !market.position.is_zero() && self.opened_ms.is_none() {
            self.opened_ms = Some(view.now_ms);
        } else if market.position.is_zero() {
            self.opened_ms = None;
        }
        let mid = market.book().and_then(two_sided_mid)?;
        self.last_mid = Some(mid);
        self.record_bar(view.now_ms, mid);
        Some(mid)
    }

    fn check_exit(
        &self,
        now_ms: u64,
        mid: Decimal,
        position: Decimal,
        avg_entry: Option<Decimal>,
        ma: Option<Decimal>,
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
            if pnl_pct >= self.settings.take_profit_pct {
                return Some(CloseReason::TakeProfit);
            }
            if pnl_pct <= Decimal::ZERO.checked_sub(self.settings.stop_loss_pct)? {
                return Some(CloseReason::StopLoss);
            }
        }
        if let Some(avg) = ma
            && ((is_long && mid >= avg) || (!is_long && mid <= avg))
        {
            return Some(CloseReason::MeanRevert);
        }
        if self.settings.max_hold_mins > 0
            && let Some(opened) = self.opened_ms
        {
            let max_ms = u64::from(self.settings.max_hold_mins).saturating_mul(MS_PER_MIN);
            if now_ms >= opened.saturating_add(max_ms) {
                return Some(CloseReason::TimeStop);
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
                    "wick-scalp {} exit on {} still open after {} attempts (position {}).",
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
            self.exits = self.exits.saturating_add(1);
            self.last_exit_ms = Some(view.now_ms);
        }

        if bullet.venue_halt.is_some() {
            return Vec::new();
        }

        let ma = self.average();
        if self.closing.is_none()
            && let Some(reason) =
                self.check_exit(view.now_ms, mid, market.position, market.avg_entry, ma)
        {
            self.closing = Some(Closing { reason, attempts: 0, alerted: false });
            self.pending_entry = None;
            return self.close_intent(market, mid);
        }
        if self.closing.is_some() {
            return if allow_close_retry { self.close_intent(market, mid) } else { Vec::new() };
        }

        // Entries only when flat, warmed up, not stopped, not in flight, and past cooldown.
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
        let Some(avg) = ma else {
            return Vec::new();
        };
        let Some(dev_pct) = mid
            .checked_sub(avg)
            .and_then(|d| d.checked_mul(HUNDRED))
            .and_then(|d| d.checked_div(avg))
        else {
            return Vec::new();
        };
        let neg_wick = Decimal::ZERO.checked_sub(self.settings.wick_pct).unwrap_or(Decimal::MIN);
        let side = if dev_pct <= neg_wick {
            Some(Side::Buy)
        } else if self.settings.allow_short && dev_pct >= self.settings.wick_pct {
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
pub struct WickScalpReport {
    pub symbol: Option<String>,
    pub bars: usize,
    pub period: u32,
    pub ma: Option<Decimal>,
    pub deviation_pct: Option<Decimal>,
    pub entries: u64,
    pub exits: u64,
    pub closing: Option<&'static str>,
    pub warmed: String,
}

impl StrategyReport for WickScalpReport {
    fn headline(&self) -> String {
        let sym = self.symbol.as_deref().unwrap_or("market");
        if let Some(reason) = self.closing {
            return format!("Exiting {sym} scalp ({reason})");
        }
        match (self.ma, self.deviation_pct) {
            (Some(ma), Some(dev)) => {
                let sign = if dev >= Decimal::ZERO { "+" } else { "" };
                format!(
                    "Wick scalp {sym}: {sign}{}% vs SMA({}) {}",
                    dev.round_dp(2),
                    self.period,
                    ma.round_dp(4).normalize()
                )
            }
            _ => format!("Wick scalp {sym}: warming up {}/{} bars", self.bars, self.period),
        }
    }

    fn fields(&self) -> Vec<ReportField> {
        let mut fields = vec![
            ReportField::number("bars", Decimal::from(self.bars)),
            ReportField::number("entries", Decimal::from(self.entries)),
            ReportField::number("exits", Decimal::from(self.exits)),
            ReportField::text("warmed_up", cut(&self.warmed)),
        ];
        fields.extend(self.ma.map(|v| ReportField::number("ma", v)));
        fields.extend(
            self.deviation_pct.map(|v| ReportField::number("deviation_pct", v.round_dp(2))),
        );
        fields.extend(self.closing.map(|c| ReportField::text("closing", c)));
        fields
    }
}

impl StrategyAdapter for WickScalp {
    type Report = WickScalpReport;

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
                            self.opened_ms = Some(view.now_ms);
                        } else if self.last_position.is_zero() && self.closing.is_some() {
                            self.closing = None;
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

    fn report(&self) -> WickScalpReport {
        let ma = self.average();
        let deviation_pct = match (self.last_mid, ma) {
            (Some(mid), Some(avg)) if avg > Decimal::ZERO => mid
                .checked_sub(avg)
                .and_then(|d| d.checked_mul(HUNDRED))
                .and_then(|d| d.checked_div(avg)),
            _ => None,
        };
        WickScalpReport {
            symbol: self.last_symbol.clone(),
            bars: self.closes_ma.len(),
            period: self.settings.ma_period,
            ma,
            deviation_pct,
            entries: self.entries,
            exits: self.exits,
            closing: self.closing.map(|c| c.reason.label()),
            warmed: self.warmed.clone(),
        }
    }

    fn history(&self) -> Option<HistoryNeed> {
        Some(HistoryNeed {
            interval: self.interval,
            want: self.settings.ma_period,
            need: self.settings.ma_period,
        })
    }

    fn warm_up(&mut self, warmup: Warmup) {
        self.warmed = match warmup {
            Warmup::Loaded { candles, source, .. } => {
                for candle in &candles {
                    self.push_bar_close(candle.close);
                }
                format!("{} past bars from {source}", candles.len())
            }
            Warmup::Unavailable(why) => format!("live: no past bars ({why})"),
        };
    }
}

impl FromSettings for WickScalp {
    fn from_settings(settings: &str) -> Result<Self, StrategyError> {
        let parsed: WickScalpSettings = serde_json::from_str(settings)
            .map_err(|e| StrategyError(format!("wick-scalp settings: {e}")))?;
        Self::new(parsed)
    }
}

impl Describe for WickScalp {
    const NAME: &'static str = "wick-scalp";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    fn describe() -> Descriptor {
        let d = Decimal::from;
        let interval = SettingSpec {
            kind: SettingKind::Choice(CandleInterval::NAMES.iter().map(|n| (*n).into()).collect()),
            ..SettingSpec::int(
                "interval",
                1,
                Range::new(d(0), d(6)),
                "Bar length for the moving average.",
            )
        };
        Descriptor {
            summary: "Zero-fee taker wick / mean-reversion scalp: fades sharp drops below a short \
                      moving average with tight take-profit, stop-loss, and time stop."
                .into(),
            settings: vec![
                interval,
                SettingSpec::int(
                    "ma_period",
                    default_ma_period(),
                    Range::new(d(5), d(i64::from(MAX_MA_PERIOD))),
                    "Bars in the reference moving average.",
                ),
                SettingSpec::decimal(
                    "wick_pct",
                    default_wick_pct(),
                    Range::new(Decimal::new(1, 1), d(25)),
                    "Minimum % deviation from the moving average to enter.",
                ),
                SettingSpec::decimal(
                    "trade_usd",
                    default_trade_usd(),
                    Range::new(Decimal::ONE, d(100_000)),
                    "Dollar notional per scalp trade.",
                )
                .tier(Tier::Limit)
                .loosening(Loosening::Up),
                SettingSpec::decimal(
                    "take_profit_pct",
                    default_take_profit_pct(),
                    Range::new(Decimal::new(5, 2), d(50)),
                    "Take-profit % from entry.",
                ),
                SettingSpec::decimal(
                    "stop_loss_pct",
                    default_stop_loss_pct(),
                    Range::new(Decimal::new(5, 2), d(25)),
                    "Stop-loss % from entry.",
                ),
                SettingSpec::int(
                    "max_hold_mins",
                    default_max_hold_mins(),
                    Range::new(Decimal::ZERO, d(1_440)),
                    "Maximum hold time in minutes before exiting reduce-only (0 = off).",
                ),
                SettingSpec::int(
                    "cooldown_mins",
                    default_cooldown_mins(),
                    Range::new(Decimal::ONE, d(1_440)),
                    "Cooldown minutes after exiting before taking another scalp.",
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
            settings_schema: schemars::schema_for!(WickScalpSettings),
            exchanges: vec![ExchangeNeed::new(BULLET)],
            ..Descriptor::default()
        }
    }
}

bb_strategy_sdk::export_strategy!(WickScalp);

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
