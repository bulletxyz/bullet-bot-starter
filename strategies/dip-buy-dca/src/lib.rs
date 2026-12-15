//! Dip-buy & scheduled DCA with optional take-profit / stop-loss on any Bullet market.
//!
//! Designed for zero-fee taker execution across crypto, Gold, Oil, and equity perps:
//! - Tracks a rolling `lookback_hours` high (warmed up from 1-hour past candles on start).
//! - Buys `buy_usd` via marketable IOC when price drops `dip_pct`% off the rolling high (respecting
//!   `cooldown_mins`), and/or on a fixed `interval_hours` DCA schedule.
//! - Hard-capped at `max_usd` total long notional (trimmed to remaining room, never overshooting).
//! - Closes the full position reduce-only IOC when mid reaches `+take_profit_pct`% or
//!   `-stop_loss_pct`% from average entry, retrying cleanly until flat.
//! - Every IOC price is bounded within [`MAX_IOC_BPS_FROM_MID`] of two-sided mid.

use std::collections::{BTreeMap, VecDeque};

use bb_strategy_sdk::param_spec::{ParamSpec, Range as ParamRange, whole};
use bb_strategy_sdk::profile::{Amounts, PresetMarket, money, pct, text};
use bb_strategy_sdk::{
    About, Alert, BULLET, CandleInterval, Decimal, Describe, Descriptor, Event, ExchangeIntent,
    ExchangeNeed, ExchangeRole, Featured, FromSettings, HistoryNeed, Intent, Loosening,
    MAX_FIELD_TEXT, MarketEvent, MarketView, Needs, NewOrder, OrderBook, OrderStatus, OrderType,
    Preset, Profile, ReportField, Risk, RiskLevel, Setting, SettingSpec, Side, StrategyAdapter,
    StrategyError, StrategyReport, Tier, ValidateConfig, View, Warmup,
};
use bb_strategy_support::ClientIdIssuer;
use bb_strategy_support::ioc::{MAX_IOC_BPS_FROM_MID, capped_ioc_price, two_sided_mid};
use bb_strategy_support::taker::spread_bps;
use rust_decimal::RoundingStrategy;
use serde::{Deserialize, Serialize};

/// Alert key raised when a reduce-only TP/SL close fails [`CLOSE_ALERT_AFTER`] times in a row.
pub const ALERT_CLOSE: &str = "dip_buy_dca_close_failing";
/// Consecutive close attempts before notifying the owner (closing continues regardless).
pub const CLOSE_ALERT_AFTER: u32 = 5;
/// How long an in-flight entry IOC blocks another buy before timing out if no fill/order event arrives.
pub const ENTRY_SETTLE_MS: u64 = 15_000;
/// Maximum `lookback_hours` for the rolling high window (7 days).
pub const MAX_LOOKBACK_HOURS: u32 = 168;
/// Maximum `interval_hours` for scheduled DCA (30 days).
pub const MAX_INTERVAL_HOURS: u32 = 720;
/// No buy while the book's spread is wider than this (bps): a fixed guard, so the settings (which
/// the bot builds natively too) keep their fields.
pub const MAX_SPREAD_BPS: Decimal = Decimal::from_parts(20, 0, 0, false, 0);
/// Maximum `cooldown_mins` between dip buys (7 days).
pub const MAX_COOLDOWN_MINS: u32 = 10_080;

const MS_PER_MIN: u64 = 60_000;
const MS_PER_HOUR: u64 = 3_600_000;
const HUNDRED: Decimal = Decimal::ONE_HUNDRED;
const STATE_VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
struct PersistedTiming {
    version: u32,
    #[serde(default)]
    last_dip_buy_ms: Option<u64>,
    #[serde(default)]
    last_dca_buy_ms: Option<u64>,
    #[serde(default)]
    started_ms: u64,
    #[serde(default)]
    buys: u64,
    #[serde(default)]
    closes: u64,
}

/// Plain-English knobs for `dip-buy-dca`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DipBuyDcaSettings {
    /// Bullet perp market to trade (e.g. `"BTC-USD"`, `"SOL-USD"`, `"XAU-USD"`).
    #[serde(default = "default_symbol")]
    pub symbol: String,
    /// Buy when price drops this % below the rolling high (`0` = scheduled DCA only).
    #[serde(default = "default_dip_pct")]
    pub dip_pct: Decimal,
    /// Scheduled DCA buy interval in hours (`0` = dip-buy only).
    #[serde(default = "default_interval_hours")]
    pub interval_hours: u32,
    /// Dollar size of each dip-buy or scheduled DCA order.
    #[serde(default = "default_buy_usd")]
    pub buy_usd: Decimal,
    /// Take-profit % above average entry (`0` = hold without auto take-profit).
    #[serde(default = "default_take_profit_pct")]
    pub take_profit_pct: Decimal,
    /// Stop-loss % below average entry (`0` = no per-position stop, rely on host daily loss stop).
    #[serde(default = "default_stop_loss_pct")]
    pub stop_loss_pct: Decimal,
    /// Hard cap on total long position notional in USD.
    #[serde(default = "default_max_usd")]
    pub max_usd: Decimal,
    /// Rolling lookback window in hours for tracking the recent high (1 to 168).
    #[serde(default = "default_lookback_hours")]
    pub lookback_hours: u32,
    /// Minimum minutes between dip buys so one sharp candle does not spend `max_usd` at once.
    #[serde(default = "default_cooldown_mins")]
    pub cooldown_mins: u32,
    /// IOC cross allowance in basis points from best touch (1 to 100).
    #[serde(default = "default_slippage_bps")]
    pub slippage_bps: Decimal,
}

fn default_symbol() -> String {
    "BTC-USD".into()
}
fn default_dip_pct() -> Decimal {
    Decimal::new(25, 1) // 2.5%
}
fn default_interval_hours() -> u32 {
    24
}
fn default_buy_usd() -> Decimal {
    Decimal::from(25)
}
fn default_take_profit_pct() -> Decimal {
    Decimal::from(5)
}
fn default_stop_loss_pct() -> Decimal {
    Decimal::from(4)
}
fn default_max_usd() -> Decimal {
    Decimal::from(200)
}
fn default_lookback_hours() -> u32 {
    24
}
fn default_cooldown_mins() -> u32 {
    240
}
fn default_slippage_bps() -> Decimal {
    Decimal::from(10)
}

impl Default for DipBuyDcaSettings {
    fn default() -> Self {
        Self {
            symbol: default_symbol(),
            dip_pct: default_dip_pct(),
            interval_hours: default_interval_hours(),
            buy_usd: default_buy_usd(),
            take_profit_pct: default_take_profit_pct(),
            stop_loss_pct: default_stop_loss_pct(),
            max_usd: default_max_usd(),
            lookback_hours: default_lookback_hours(),
            cooldown_mins: default_cooldown_mins(),
            slippage_bps: default_slippage_bps(),
        }
    }
}

impl DipBuyDcaSettings {
    /// Checks all parameter bounds before the strategy starts.
    pub fn validate(&self) -> Result<(), StrategyError> {
        if self.symbol.trim().is_empty() {
            return Err(StrategyError("dip-buy-dca: symbol must not be empty".into()));
        }
        if self.dip_pct < Decimal::ZERO || self.dip_pct > Decimal::from(50) {
            return Err(StrategyError("dip-buy-dca: dip_pct must be between 0 and 50".into()));
        }
        if self.interval_hours > MAX_INTERVAL_HOURS {
            return Err(StrategyError(format!(
                "dip-buy-dca: interval_hours must be 0 to {MAX_INTERVAL_HOURS}"
            )));
        }
        if self.dip_pct.is_zero() && self.interval_hours == 0 {
            return Err(StrategyError(
                "dip-buy-dca: set dip_pct > 0, interval_hours > 0, or both".into(),
            ));
        }
        if self.buy_usd < Decimal::ONE {
            return Err(StrategyError("dip-buy-dca: buy_usd must be at least 1".into()));
        }
        if self.max_usd < self.buy_usd {
            return Err(StrategyError("dip-buy-dca: max_usd must be at least buy_usd".into()));
        }
        if self.take_profit_pct < Decimal::ZERO || self.take_profit_pct > Decimal::from(500) {
            return Err(StrategyError(
                "dip-buy-dca: take_profit_pct must be between 0 and 500".into(),
            ));
        }
        if self.stop_loss_pct < Decimal::ZERO || self.stop_loss_pct >= Decimal::from(95) {
            return Err(StrategyError("dip-buy-dca: stop_loss_pct must be 0 or below 95".into()));
        }
        if self.lookback_hours == 0 || self.lookback_hours > MAX_LOOKBACK_HOURS {
            return Err(StrategyError(format!(
                "dip-buy-dca: lookback_hours must be 1 to {MAX_LOOKBACK_HOURS}"
            )));
        }
        if self.cooldown_mins == 0 || self.cooldown_mins > MAX_COOLDOWN_MINS {
            return Err(StrategyError(format!(
                "dip-buy-dca: cooldown_mins must be 1 to {MAX_COOLDOWN_MINS}"
            )));
        }
        if self.slippage_bps <= Decimal::ZERO || self.slippage_bps > MAX_IOC_BPS_FROM_MID {
            return Err(StrategyError(format!(
                "dip-buy-dca: slippage_bps must be above 0 and at most {MAX_IOC_BPS_FROM_MID}"
            )));
        }
        Ok(())
    }
}

impl ValidateConfig for DipBuyDcaSettings {
    fn validate(&self) -> Result<(), String> {
        Self::validate(self).map_err(|e| e.0)
    }
}

/// Every `[strategies.dip-buy-dca]` setting, with guarded and hard ranges for `bb-config`.
#[must_use]
pub fn settings() -> Vec<Setting> {
    vec![
        Setting::of(
            ParamSpec::text("symbol", "BTC-USD", "Bullet perp market to trade.")
                .tier(Tier::Structural),
        )
        .required(),
        Setting::of(ParamSpec::decimal(
            "dip_pct",
            default_dip_pct(),
            ParamRange::new(Decimal::ZERO, whole(50)),
            ParamRange::new(Decimal::ZERO, whole(50)),
            "Buy when price drops this % below the rolling high (0 = DCA only).",
        )),
        Setting::of(ParamSpec::int(
            "interval_hours",
            default_interval_hours(),
            ParamRange::whole(0, MAX_INTERVAL_HOURS),
            ParamRange::whole(0, MAX_INTERVAL_HOURS),
            "Scheduled DCA buy interval in hours (0 = dip-buy only).",
        )),
        Setting::of(
            ParamSpec::decimal(
                "buy_usd",
                default_buy_usd(),
                ParamRange::whole(1, 500),
                ParamRange::whole(1, 100_000),
                "Dollar size of each dip-buy or DCA order.",
            )
            .tier(Tier::Limit)
            .loosening(Loosening::Up),
        ),
        Setting::of(ParamSpec::decimal(
            "take_profit_pct",
            default_take_profit_pct(),
            ParamRange::new(Decimal::ZERO, whole(500)),
            ParamRange::new(Decimal::ZERO, whole(500)),
            "Close full position when up this % from average entry (0 = hold).",
        )),
        Setting::of(
            ParamSpec::decimal(
                "stop_loss_pct",
                default_stop_loss_pct(),
                ParamRange::new(Decimal::new(5, 1), whole(10)),
                ParamRange::new(Decimal::ZERO, whole(94)),
                "Close full position when down this % from average entry (0 = off).",
            )
            .tier(Tier::Limit)
            .loosening(Loosening::Up),
        ),
        Setting::of(
            ParamSpec::decimal(
                "max_usd",
                default_max_usd(),
                ParamRange::whole(10, 2_000),
                ParamRange::whole(1, 1_000_000),
                "Maximum total long position notional in USD.",
            )
            .tier(Tier::Limit)
            .loosening(Loosening::Up),
        ),
        Setting::of(ParamSpec::int(
            "lookback_hours",
            default_lookback_hours(),
            ParamRange::whole(1, MAX_LOOKBACK_HOURS),
            ParamRange::whole(1, MAX_LOOKBACK_HOURS),
            "Hours of rolling high history used to detect dips.",
        )),
        Setting::of(
            ParamSpec::int(
                "cooldown_mins",
                default_cooldown_mins(),
                ParamRange::whole(5, 1_440),
                ParamRange::whole(1, MAX_COOLDOWN_MINS),
                "Minimum minutes between dip buys.",
            )
            .tier(Tier::Limit)
            .loosening(Loosening::Down),
        ),
        Setting::of(
            ParamSpec::decimal(
                "slippage_bps",
                default_slippage_bps(),
                ParamRange::whole(1, 50),
                ParamRange::new(Decimal::ONE, MAX_IOC_BPS_FROM_MID),
                "IOC cross limit in basis points from best touch.",
            )
            .tier(Tier::Limit)
            .loosening(Loosening::Up),
        ),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CloseReason {
    TakeProfit,
    StopLoss,
}

impl CloseReason {
    fn label(self) -> &'static str {
        match self {
            Self::TakeProfit => "take profit",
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BuyKind {
    Dip,
    Dca,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingEntry {
    client_id: String,
    kind: BuyKind,
    sent_ms: u64,
}

/// Dip-buy & DCA strategy state.
#[derive(Debug)]
pub struct DipBuyDca {
    settings: DipBuyDcaSettings,
    started_ms: u64,
    client_ids: ClientIdIssuer,
    /// Closed 1-hour bar highs, oldest first, at most `lookback_hours`.
    closed_highs: VecDeque<Decimal>,
    /// Current live 1-hour bar `(bar_open_ms, high)`.
    live_bar: Option<(u64, Decimal)>,
    last_mid: Option<Decimal>,
    last_symbol: Option<String>,
    last_position: Decimal,
    last_avg_entry: Option<Decimal>,
    last_dip_buy_ms: Option<u64>,
    last_dca_buy_ms: Option<u64>,
    pending_entry: Option<PendingEntry>,
    closing: Option<Closing>,
    buys: u64,
    closes: u64,
    warmed: String,
    now_ms: u64,
    /// Why the last buy that was due was not sent; `None` once one is.
    waiting: Option<String>,
}

impl DipBuyDca {
    /// Creates a validated `DipBuyDca` instance.
    pub fn new(settings: DipBuyDcaSettings) -> Result<Self, StrategyError> {
        settings.validate()?;
        Ok(Self {
            settings,
            started_ms: 0,
            client_ids: ClientIdIssuer::session_seeded(),
            closed_highs: VecDeque::new(),
            live_bar: None,
            last_mid: None,
            last_symbol: None,
            last_position: Decimal::ZERO,
            last_avg_entry: None,
            last_dip_buy_ms: None,
            last_dca_buy_ms: None,
            pending_entry: None,
            closing: None,
            buys: 0,
            closes: 0,
            warmed: "not yet".into(),
            now_ms: 0,
            waiting: None,
        })
    }

    /// Seeds restored buy/close timing before [`StrategyAdapter::start`] so a rebuild or restart
    /// preserves the dip cooldown and DCA schedule.
    #[must_use]
    pub const fn with_restored_timing(
        mut self,
        last_dip_buy_ms: Option<u64>,
        last_dca_buy_ms: Option<u64>,
    ) -> Self {
        self.last_dip_buy_ms = last_dip_buy_ms;
        self.last_dca_buy_ms = last_dca_buy_ms;
        self
    }

    fn next_client_id(&mut self) -> String {
        self.client_ids.issue()
    }

    fn push_closed_high(&mut self, high: Decimal) {
        if high <= Decimal::ZERO {
            return;
        }
        self.closed_highs.push_back(high);
        let limit = usize::try_from(self.settings.lookback_hours).unwrap_or(24);
        while self.closed_highs.len() > limit {
            self.closed_highs.pop_front();
        }
    }

    fn record_price(&mut self, now_ms: u64, price: Decimal) {
        if price <= Decimal::ZERO {
            return;
        }
        let open = CandleInterval::H1.open_of(now_ms);
        match self.live_bar {
            Some((bar_open, high)) if open > bar_open => {
                self.push_closed_high(high);
                self.live_bar = Some((open, price));
            }
            Some((bar_open, high)) if open == bar_open => {
                self.live_bar = Some((bar_open, high.max(price)));
            }
            Some(_) => {}
            None => self.live_bar = Some((open, price)),
        }
    }

    /// Resets the rolling high to `price` after a completed TP/SL exit so a stale pre-exit peak
    /// does not immediately re-trigger a dip buy on the very next tick.
    fn reset_peak(&mut self, now_ms: u64, price: Decimal) {
        if price <= Decimal::ZERO {
            return;
        }
        self.closed_highs.clear();
        let open = CandleInterval::H1.open_of(now_ms);
        self.live_bar = Some((open, price));
    }

    /// Rolling high across warmed-up 1h bars and the live 1h bar.
    #[must_use]
    pub fn recent_high(&self) -> Option<Decimal> {
        let closed = self.closed_highs.iter().copied().max();
        let live = self.live_bar.map(|(_, h)| h);
        match (closed, live) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        }
    }

    /// Percentage drop of `mid` below `recent_high` (0 when at/above peak).
    #[must_use]
    pub fn drawdown_pct(&self, mid: Decimal) -> Option<Decimal> {
        let high = self.recent_high()?;
        if high <= Decimal::ZERO {
            return None;
        }
        let drop = high.checked_sub(mid)?.max(Decimal::ZERO);
        drop.checked_mul(HUNDRED)?.checked_div(high)
    }

    fn observe_view(&mut self, view: &View<'_>) -> Option<Decimal> {
        self.now_ms = view.now_ms;
        let market = view.sole_market(BULLET)?;
        self.last_symbol = Some(market.symbol.clone());
        self.last_position = market.position;
        self.last_avg_entry = market.avg_entry;
        let mid = market.book().and_then(two_sided_mid)?;
        self.last_mid = Some(mid);
        self.record_price(view.now_ms, mid);
        Some(mid)
    }

    fn check_exit_trigger(
        &self,
        mid: Decimal,
        position: Decimal,
        avg_entry: Option<Decimal>,
    ) -> Option<CloseReason> {
        if position <= Decimal::ZERO {
            return None;
        }
        let entry = avg_entry.filter(|e| *e > Decimal::ZERO)?;
        if self.settings.take_profit_pct > Decimal::ZERO
            && let Some(tp_mult) = self
                .settings
                .take_profit_pct
                .checked_div(HUNDRED)
                .and_then(|r| Decimal::ONE.checked_add(r))
            && let Some(tp_price) = entry.checked_mul(tp_mult)
            && mid >= tp_price
        {
            return Some(CloseReason::TakeProfit);
        }
        if self.settings.stop_loss_pct > Decimal::ZERO
            && let Some(sl_mult) = self
                .settings
                .stop_loss_pct
                .checked_div(HUNDRED)
                .and_then(|r| Decimal::ONE.checked_sub(r))
            && let Some(sl_price) = entry.checked_mul(sl_mult)
            && mid <= sl_price
        {
            return Some(CloseReason::StopLoss);
        }
        None
    }

    fn close_intent(&mut self, market: &MarketView, mid: Decimal) -> Vec<Intent> {
        let Some(mut closing) = self.closing else {
            return Vec::new();
        };
        let qty = market.position;
        if qty <= Decimal::ZERO {
            self.closing = None;
            return Vec::new();
        }
        let best_bid = market.book().and_then(OrderBook::best_bid).map_or(mid, |l| l.price);
        let mult = Decimal::from(closing.attempts.saturating_add(1).min(10));
        let slip = self
            .settings
            .slippage_bps
            .checked_mul(mult)
            .unwrap_or(MAX_IOC_BPS_FROM_MID)
            .min(MAX_IOC_BPS_FROM_MID);
        let Some(raw_price) =
            capped_ioc_price(Side::Sell, best_bid, mid, slip, MAX_IOC_BPS_FROM_MID)
        else {
            return Vec::new();
        };
        let Some(price) = round_price(raw_price, Side::Sell, market.facts.tick_size) else {
            return Vec::new();
        };
        closing.attempts = closing.attempts.saturating_add(1);
        let mut out = Vec::new();
        if closing.attempts >= CLOSE_ALERT_AFTER && !closing.alerted {
            closing.alerted = true;
            out.push(Intent::Notify(Alert::Raise {
                key: ALERT_CLOSE.into(),
                text: format!(
                    "dip-buy-dca {} close on {} still open after {} attempts (position {}).",
                    closing.reason.label(),
                    market.symbol,
                    closing.attempts,
                    qty.normalize()
                ),
            }));
        }
        self.closing = Some(closing);
        let client_id = self.next_client_id();
        out.push(Intent::on(
            BULLET,
            ExchangeIntent::Place(NewOrder {
                symbol: market.symbol.clone(),
                side: Side::Sell,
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

    fn dip_due(&self, now_ms: u64, mid: Decimal) -> bool {
        if self.settings.dip_pct <= Decimal::ZERO {
            return false;
        }
        let cooldown_ms = u64::from(self.settings.cooldown_mins).saturating_mul(MS_PER_MIN);
        if let Some(last) = self.last_dip_buy_ms
            && now_ms < last.saturating_add(cooldown_ms)
        {
            return false;
        }
        self.drawdown_pct(mid).is_some_and(|dd| dd >= self.settings.dip_pct)
    }

    fn dca_due(&self, now_ms: u64) -> bool {
        if self.settings.interval_hours == 0 {
            return false;
        }
        let interval_ms = u64::from(self.settings.interval_hours).saturating_mul(MS_PER_HOUR);
        match self.last_dca_buy_ms {
            None => now_ms >= self.started_ms.saturating_add(interval_ms),
            Some(last) => now_ms >= last.saturating_add(interval_ms),
        }
    }

    /// The buy's size, or why there is none.
    fn size_buy(&self, market: &MarketView, mid: Decimal) -> Result<Decimal, String> {
        let overflow = || "its size overflows".to_string();
        let held = market.position.max(Decimal::ZERO);
        let current_notional = held.checked_mul(mid).ok_or_else(overflow)?;
        let room_usd = self.settings.max_usd.checked_sub(current_notional).ok_or_else(overflow)?;
        if room_usd <= Decimal::ZERO {
            return Err(format!("holding max_usd {}", self.settings.max_usd.normalize()));
        }
        let target_usd = self.settings.buy_usd.min(room_usd);
        let raw_qty = target_usd.checked_div(mid).ok_or_else(overflow)?;
        let step = market.facts.step_size.filter(|s| *s > Decimal::ZERO);
        let qty = match step {
            Some(step) => raw_qty
                .checked_div(step)
                .and_then(|n| n.floor().checked_mul(step))
                .ok_or_else(overflow)?
                .normalize(),
            None => raw_qty.round_dp_with_strategy(6, RoundingStrategy::ToZero).normalize(),
        };
        if qty <= Decimal::ZERO {
            let lot = step.and_then(|s| s.checked_mul(mid)).map_or_else(String::new, |usd| {
                format!(" (one lot of {} is ${})", step.unwrap_or_default(), usd.round_dp(2))
            });
            return Err(format!("${} is below one lot{lot}", target_usd.round_dp(2)));
        }
        // Final notional guard: never overshoot `max_usd` after rounding.
        let after_usd =
            held.checked_add(qty).and_then(|q| q.checked_mul(mid)).ok_or_else(overflow)?;
        if after_usd > self.settings.max_usd {
            return Err(format!("one lot more would pass max_usd {}", self.settings.max_usd));
        }
        Ok(qty)
    }

    fn evaluate(&mut self, view: &View<'_>, allow_close_retry: bool) -> Vec<Intent> {
        let Some(mid) = self.observe_view(view) else {
            return Vec::new();
        };
        let (Some(bullet), Some(market)) = (view.exchange(BULLET), view.sole_market(BULLET)) else {
            return Vec::new();
        };

        // Clear stale in-flight entry guard if the venue never sent an end event.
        if let Some(pending) = &self.pending_entry
            && view.now_ms >= pending.sent_ms.saturating_add(ENTRY_SETTLE_MS)
        {
            self.pending_entry = None;
        }

        // If position is flat after a close, clear closing state and reset peak so we don't
        // immediately re-buy the same pre-exit drawdown.
        if market.position <= Decimal::ZERO && self.closing.is_some() {
            self.closing = None;
            self.closes = self.closes.saturating_add(1);
            self.reset_peak(view.now_ms, mid);
            self.last_dip_buy_ms = Some(view.now_ms);
        }

        // Never place anything while the venue itself is halted.
        if bullet.venue_halt.is_some() {
            return Vec::new();
        }

        // Priority 1: Take-profit or stop-loss reduce-only close (allowed even if entry-only path
        // stop is active).
        if self.closing.is_none()
            && let Some(reason) = self.check_exit_trigger(mid, market.position, market.avg_entry)
        {
            self.closing = Some(Closing { reason, attempts: 0, alerted: false });
            self.pending_entry = None;
            return self.close_intent(market, mid);
        }
        if self.closing.is_some() {
            return if allow_close_retry { self.close_intent(market, mid) } else { Vec::new() };
        }

        // Priority 2: Entries (blocked by any path stop or an in-flight entry order).
        if bullet.path_stop.is_some() || self.pending_entry.is_some() {
            return Vec::new();
        }

        let kind = if self.dip_due(view.now_ms, mid) {
            Some(BuyKind::Dip)
        } else if self.dca_due(view.now_ms) {
            Some(BuyKind::Dca)
        } else {
            None
        };
        let Some(kind) = kind else {
            self.waiting = None;
            return Vec::new();
        };
        let label = match kind {
            BuyKind::Dip => "dip buy",
            BuyKind::Dca => "DCA buy",
        };
        match market.book().and_then(spread_bps) {
            Some(bps) if bps <= MAX_SPREAD_BPS => {}
            spread => {
                let spread = spread.map_or_else(|| "unknown".into(), |b| b.round_dp(1).to_string());
                self.waiting =
                    Some(format!("{label} due, spread {spread} bps is over {MAX_SPREAD_BPS}"));
                return Vec::new();
            }
        }

        let qty = match self.size_buy(market, mid) {
            Ok(qty) => qty,
            Err(why) => {
                self.waiting = Some(format!("{label} due, {why}"));
                return Vec::new();
            }
        };
        let best_ask = market.book().and_then(OrderBook::best_ask).map_or(mid, |l| l.price);
        let Some(raw_price) = capped_ioc_price(
            Side::Buy,
            best_ask,
            mid,
            self.settings.slippage_bps,
            MAX_IOC_BPS_FROM_MID,
        ) else {
            return Vec::new();
        };
        let Some(price) = round_price(raw_price, Side::Buy, market.facts.tick_size) else {
            return Vec::new();
        };
        let client_id = self.next_client_id();
        self.waiting = None;
        self.pending_entry =
            Some(PendingEntry { client_id: client_id.clone(), kind, sent_ms: view.now_ms });
        vec![Intent::on(
            BULLET,
            ExchangeIntent::Place(NewOrder {
                symbol: market.symbol.clone(),
                side: Side::Buy,
                order_type: OrderType::Market,
                price,
                quantity: qty,
                client_id: Some(client_id),
                reduce_only: false,
                protect: None,
            }),
        )]
    }

    fn note_entry_filled(&mut self, client_id: Option<&str>, now_ms: u64) {
        let matches_pending = self
            .pending_entry
            .as_ref()
            .is_some_and(|p| client_id.is_some_and(|id| id == p.client_id));
        if matches_pending && let Some(pending) = self.pending_entry.take() {
            self.buys = self.buys.saturating_add(1);
            match pending.kind {
                BuyKind::Dip => self.last_dip_buy_ms = Some(now_ms),
                BuyKind::Dca => self.last_dca_buy_ms = Some(now_ms),
            }
        }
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

    fn next_dca_mins(&self) -> Option<u64> {
        if self.settings.interval_hours == 0 {
            return None;
        }
        let interval_ms = u64::from(self.settings.interval_hours).saturating_mul(MS_PER_HOUR);
        let base = self.last_dca_buy_ms.unwrap_or(self.started_ms);
        let due_ms = base.saturating_add(interval_ms);
        Some(due_ms.saturating_sub(self.now_ms).div_ceil(MS_PER_MIN))
    }
}

fn round_price(raw: Decimal, side: Side, tick: Option<Decimal>) -> Option<Decimal> {
    let price = match tick.filter(|t| *t > Decimal::ZERO) {
        Some(t) => {
            let steps = raw.checked_div(t)?;
            // Buy IOCs round up to cross the ask; Sell IOCs round down to cross the bid.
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

/// Strategy report rendered on the owner's dashboard and in MCP briefings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DipBuyDcaReport {
    pub symbol: Option<String>,
    pub position_usd: Option<Decimal>,
    pub max_usd: Decimal,
    pub recent_high: Option<Decimal>,
    pub drawdown_pct: Option<Decimal>,
    pub pnl_pct: Option<Decimal>,
    pub buys: u64,
    pub closes: u64,
    pub closing: Option<&'static str>,
    pub next_dca_mins: Option<u64>,
    pub warmed: String,
    /// Why a buy that is due was not sent.
    pub waiting: Option<String>,
}

impl StrategyReport for DipBuyDcaReport {
    fn headline(&self) -> String {
        let sym = self.symbol.as_deref().unwrap_or("market");
        if let Some(reason) = self.closing {
            return format!("Closing {sym} ({reason})");
        }
        if let Some(pos_usd) = self.position_usd
            && pos_usd > Decimal::ZERO
        {
            let pnl = self.pnl_pct.map_or_else(String::new, |p| {
                let sign = if p >= Decimal::ZERO { "+" } else { "" };
                format!(" ({sign}{}% vs entry)", p.round_dp(2))
            });
            return format!(
                "Holding ${} / ${} on {sym}{pnl}",
                pos_usd.round_dp(2),
                self.max_usd.round_dp(2)
            );
        }
        if let Some(why) = &self.waiting {
            return cut(&format!("Watching {sym}: {why}"));
        }
        match (self.recent_high, self.drawdown_pct) {
            (Some(high), Some(dd)) => format!(
                "Watching {sym}: -{}% off high ({})",
                dd.round_dp(2),
                high.round_dp(4).normalize()
            ),
            _ => format!("Watching {sym}: waiting for a book"),
        }
    }

    fn fields(&self) -> Vec<ReportField> {
        let mut fields = vec![
            ReportField::number("max_usd", self.max_usd),
            ReportField::number("buys", Decimal::from(self.buys)),
            ReportField::number("closes", Decimal::from(self.closes)),
            ReportField::text("warmed_up", cut(&self.warmed)),
        ];
        fields
            .extend(self.position_usd.map(|v| ReportField::number("position_usd", v.round_dp(2))));
        fields.extend(self.recent_high.map(|v| ReportField::number("recent_high", v)));
        fields
            .extend(self.drawdown_pct.map(|v| ReportField::number("drawdown_pct", v.round_dp(2))));
        fields.extend(self.pnl_pct.map(|v| ReportField::number("pnl_pct", v.round_dp(2))));
        fields.extend(
            self.next_dca_mins.map(|m| ReportField::number("next_dca_mins", Decimal::from(m))),
        );
        fields.extend(self.closing.map(|c| ReportField::text("closing", c)));
        fields.extend(self.waiting.as_deref().map(|w| ReportField::text("waiting", cut(w))));
        fields
    }
}

impl StrategyAdapter for DipBuyDca {
    type Report = DipBuyDcaReport;

    fn start(&mut self, view: &View<'_>) -> Result<Vec<Intent>, StrategyError> {
        if self.started_ms == 0 {
            self.started_ms = view.now_ms;
        }
        self.now_ms = view.now_ms;
        self.client_ids = ClientIdIssuer::own(view.now_ms);
        let mut out = vec![Intent::Notify(Alert::Resolve { key: ALERT_CLOSE.into() })];
        out.extend(self.evaluate(view, false));
        Ok(out)
    }

    fn on_event(&mut self, event: &Event, view: &View<'_>) -> Vec<Intent> {
        match event {
            Event::Market { exchange, event, .. } if exchange == BULLET => match event {
                MarketEvent::Book => self.evaluate(view, false),
                MarketEvent::Fill(trade) => {
                    self.observe_view(view);
                    if trade.side == Side::Buy {
                        self.note_entry_filled(trade.client_id.as_deref(), view.now_ms);
                    } else if self.last_position <= Decimal::ZERO && self.closing.is_some() {
                        self.closing = None;
                        self.closes = self.closes.saturating_add(1);
                        if let Some(mid) = self.last_mid {
                            self.reset_peak(view.now_ms, mid);
                        }
                        self.last_dip_buy_ms = Some(view.now_ms);
                    }
                    Vec::new()
                }
                MarketEvent::Order(order)
                    if matches!(
                        order.status,
                        OrderStatus::Cancelled | OrderStatus::Rejected | OrderStatus::Filled
                    ) =>
                {
                    if order.status == OrderStatus::Filled && order.side == Side::Buy {
                        self.note_entry_filled(order.client_id.as_deref(), view.now_ms);
                    } else {
                        self.clear_pending_if(order.client_id.as_deref());
                    }
                    Vec::new()
                }
                MarketEvent::Order(_) | MarketEvent::Mark(_) | MarketEvent::PublicTrade(_) => {
                    Vec::new()
                }
            },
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

    fn report(&self) -> DipBuyDcaReport {
        let position_usd =
            self.last_mid.and_then(|mid| self.last_position.max(Decimal::ZERO).checked_mul(mid));
        let drawdown_pct = self.last_mid.and_then(|mid| self.drawdown_pct(mid));
        let pnl_pct = match (self.last_mid, self.last_avg_entry) {
            (Some(mid), Some(entry))
                if self.last_position > Decimal::ZERO && entry > Decimal::ZERO =>
            {
                mid.checked_sub(entry)
                    .and_then(|d| d.checked_mul(HUNDRED))
                    .and_then(|d| d.checked_div(entry))
            }
            _ => None,
        };
        DipBuyDcaReport {
            symbol: self.last_symbol.clone(),
            position_usd,
            max_usd: self.settings.max_usd,
            recent_high: self.recent_high(),
            drawdown_pct,
            pnl_pct,
            buys: self.buys,
            closes: self.closes,
            closing: self.closing.map(|c| c.reason.label()),
            next_dca_mins: self.next_dca_mins(),
            warmed: self.warmed.clone(),
            waiting: self.waiting.clone(),
        }
    }

    fn history(&self) -> Option<HistoryNeed> {
        Some(HistoryNeed {
            interval: CandleInterval::H1,
            want: self.settings.lookback_hours,
            need: 1,
        })
    }

    fn warm_up(&mut self, warmup: Warmup) {
        self.warmed = match warmup {
            Warmup::Loaded { candles, source, .. } => {
                for candle in &candles {
                    self.push_closed_high(candle.high);
                }
                format!("{} past 1h bars from {source}", candles.len())
            }
            Warmup::Unavailable(why) => format!("live: no past bars ({why})"),
        };
    }

    fn save_state(&self) -> Option<Vec<u8>> {
        serde_json::to_vec(&PersistedTiming {
            version: STATE_VERSION,
            last_dip_buy_ms: self.last_dip_buy_ms,
            last_dca_buy_ms: self.last_dca_buy_ms,
            started_ms: self.started_ms,
            buys: self.buys,
            closes: self.closes,
        })
        .ok()
    }

    fn load_state(&mut self, bytes: &[u8]) {
        let Ok(saved) = serde_json::from_slice::<PersistedTiming>(bytes) else {
            return;
        };
        if saved.version != STATE_VERSION {
            return;
        }
        if let Some(ts) = saved.last_dip_buy_ms {
            self.last_dip_buy_ms = Some(self.last_dip_buy_ms.map_or(ts, |cur| cur.max(ts)));
        }
        if let Some(ts) = saved.last_dca_buy_ms {
            self.last_dca_buy_ms = Some(self.last_dca_buy_ms.map_or(ts, |cur| cur.max(ts)));
        }
        if saved.started_ms > 0 {
            self.started_ms = saved.started_ms;
        }
        self.buys = self.buys.max(saved.buys);
        self.closes = self.closes.max(saved.closes);
    }
}

impl FromSettings for DipBuyDca {
    fn from_settings(settings: &str) -> Result<Self, StrategyError> {
        let parsed: DipBuyDcaSettings = serde_json::from_str(settings)
            .map_err(|e| StrategyError(format!("dip-buy-dca settings: {e}")))?;
        Self::new(parsed)
    }
}

impl Describe for DipBuyDca {
    const NAME: &'static str = "dip-buy-dca";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    fn describe() -> Descriptor {
        Descriptor {
            summary: "Zero-fee taker dip-buy and scheduled DCA with optional take-profit and \
                      stop-loss on any Bullet market (crypto, Gold, Oil, equities)."
                .into(),
            // A plugin trades the instance's market: the bot never hands it `symbol`.
            settings: settings()
                .iter()
                .filter(|s| s.path != "symbol")
                .map(SettingSpec::from)
                .collect(),
            settings_schema: schemars::schema_for!(DipBuyDcaSettings),
            exchanges: vec![ExchangeNeed::new(BULLET)],
            ..Descriptor::default()
        }
    }

    fn profile() -> Option<Profile> {
        Some(Profile {
            about: About {
                title: "Dip-buy & DCA",
                tagline: "Buys dips and schedules DCA with zero taker fees",
                blurb: "Buys a fixed dollar slice on dips below the recent high and/or on a \
                        schedule, capped at your max budget, with optional take-profit and \
                        stop-loss exits.",
                risk: Risk {
                    level: RiskLevel::Medium,
                    text: "Long-only and unhedged up to your max budget; a falling market hits \
                           the stop loss or daily loss cap.",
                },
                featured: vec![
                    Featured::new("dip_pct", "Buy dip", "% below recent high", "-{}% dip"),
                    Featured::new("buy_usd", "Slice size", "Dollars per buy", "${} / buy"),
                    Featured::new("max_usd", "Max budget", "Total position cap", "${} max"),
                ],
            },
            settings: settings(),
            supports_paper: true,
            has_loss_stop: true,
            exchanges: vec![ExchangeRole {
                role: "venue",
                setting: None,
                default: "bullet",
                tradable: true,
                required: true,
            }],
            presets: vec![BTC_DIP_DCA],
        })
    }

    fn needs() -> Needs {
        Needs { feeds: Vec::new(), resync: Some(2), flatten_on_wind_down: true }
    }
}

const LOSS_PCT: u32 = 5;

const BTC_DIP_DCA: Preset = Preset {
    id: "btc-dip-dca",
    title: "BTC dip-buy & DCA",
    symbol: Some("BTC-USD"),
    what: "Buys a quarter of your budget whenever BTC dips 2.5% off its 24h high (and once a \
           day on schedule), taking profit at +5% or stopping out at -4%.",
    money: "Earns when BTC bounces after dips with zero taker fees; loses if BTC trends down \
            into the stop loss.",
    amounts: Amounts { min: 50, default: 200, max: 5_000 },
    needs_market: false,
    settings: btc_dip_dca,
    worst_case: |amount| {
        format!(
            "Worst day: it stops itself after a {} loss, and never holds more than {} total.",
            money(pct(amount, LOSS_PCT)),
            money(amount)
        )
    },
};

#[expect(clippy::unnecessary_wraps, reason = "a preset's sizing may refuse; this one never does")]
fn btc_dip_dca(
    amount: Decimal,
    _: Option<PresetMarket>,
) -> Result<BTreeMap<String, String>, String> {
    let slice = amount
        .checked_div(Decimal::from(4))
        .unwrap_or(Decimal::ONE)
        .round_dp_with_strategy(2, RoundingStrategy::ToZero)
        .max(Decimal::ONE);
    Ok(BTreeMap::from([
        ("dip_pct".into(), "2.5".into()),
        ("interval_hours".into(), "24".into()),
        ("buy_usd".into(), text(slice)),
        ("max_usd".into(), text(amount)),
        ("take_profit_pct".into(), "5".into()),
        ("stop_loss_pct".into(), "4".into()),
    ]))
}

bb_strategy_sdk::export_strategy!(DipBuyDca);

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
