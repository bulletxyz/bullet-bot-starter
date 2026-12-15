//! `ma-trend`'s settings, their defaults and their bounds.

use bb_strategy_sdk::{Decimal, Loosening, Range, SettingSpec, StrategyError, Tier};
use bb_strategy_support::ioc::MAX_IOC_BPS_FROM_MID;
use serde::{Deserialize, Serialize};

/// The longest slow average, in hourly bars.
pub const MAX_SLOW: u32 = 200;
/// The longest cooldown, in hours (a week).
pub const MAX_COOLDOWN_HOURS: u32 = 168;
/// The moving averages it can cross.
pub const AVERAGES: [&str; 2] = ["ema", "sma"];

/// Plain-English knobs for `ma-trend`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MaTrendSettings {
    /// The moving average: `ema` or `sma`.
    #[serde(default = "d_average")]
    pub average: String,
    /// Fast average length, in hourly bars.
    #[serde(default = "d_fast")]
    pub fast_period: u32,
    /// Slow average length, in hourly bars.
    #[serde(default = "d_slow")]
    pub slow_period: u32,
    /// ATR length, in hourly bars.
    #[serde(default = "d_atr_period")]
    pub atr_period: u32,
    /// The trailing stop sits this many ATRs behind the best close since entry.
    #[serde(default = "d_atr_mult")]
    pub atr_stop_mult: Decimal,
    /// Dollars per entry.
    #[serde(default = "d_trade_usd")]
    pub trade_usd: Decimal,
    /// The most the position may be worth, in dollars.
    #[serde(default = "d_max_usd")]
    pub max_position_usd: Decimal,
    /// Take short entries on a cross down too. Off: long only.
    #[serde(default)]
    pub allow_short: bool,
    /// Hours after an exit before another entry.
    #[serde(default = "d_cooldown")]
    pub cooldown_hours: u32,
    /// How far past the touch an IOC may fill (bps).
    #[serde(default = "d_slippage")]
    pub slippage_bps: Decimal,
    /// No entry while the book's spread is wider than this (bps).
    #[serde(default = "d_spread")]
    pub max_spread_bps: Decimal,
}

fn d_average() -> String {
    "ema".into()
}
const fn d_fast() -> u32 {
    20
}
const fn d_slow() -> u32 {
    50
}
const fn d_atr_period() -> u32 {
    14
}
fn d_atr_mult() -> Decimal {
    Decimal::new(25, 1)
}
fn d_trade_usd() -> Decimal {
    Decimal::from(50)
}
fn d_max_usd() -> Decimal {
    Decimal::from(50)
}
const fn d_cooldown() -> u32 {
    6
}
fn d_slippage() -> Decimal {
    Decimal::from(10)
}
fn d_spread() -> Decimal {
    Decimal::from(20)
}

impl Default for MaTrendSettings {
    fn default() -> Self {
        Self {
            average: d_average(),
            fast_period: d_fast(),
            slow_period: d_slow(),
            atr_period: d_atr_period(),
            atr_stop_mult: d_atr_mult(),
            trade_usd: d_trade_usd(),
            max_position_usd: d_max_usd(),
            allow_short: false,
            cooldown_hours: d_cooldown(),
            slippage_bps: d_slippage(),
            max_spread_bps: d_spread(),
        }
    }
}

impl MaTrendSettings {
    /// Whether it can run with these; `true` for an EMA.
    ///
    /// # Errors
    /// The first setting out of its bounds, in words.
    pub fn validate(&self) -> Result<bool, StrategyError> {
        let fail = |why: String| Err(StrategyError(format!("ma-trend: {why}")));
        let ema = match self.average.as_str() {
            "ema" => true,
            "sma" => false,
            other => return fail(format!("average must be ema or sma, got {other:?}")),
        };
        if self.fast_period < 2
            || self.slow_period <= self.fast_period
            || self.slow_period > MAX_SLOW
        {
            return fail(format!("need 2 <= fast_period < slow_period <= {MAX_SLOW}"));
        }
        if !(2..=100).contains(&self.atr_period) {
            return fail("atr_period must be 2 to 100".into());
        }
        if self.atr_stop_mult < Decimal::new(5, 1) || self.atr_stop_mult > Decimal::TEN {
            return fail("atr_stop_mult must be 0.5 to 10".into());
        }
        if self.trade_usd < Decimal::ONE || self.max_position_usd < self.trade_usd {
            return fail("trade_usd must be at least 1 and at most max_position_usd".into());
        }
        if self.cooldown_hours > MAX_COOLDOWN_HOURS {
            return fail(format!("cooldown_hours must be 0 to {MAX_COOLDOWN_HOURS}"));
        }
        if self.slippage_bps <= Decimal::ZERO || self.slippage_bps > MAX_IOC_BPS_FROM_MID {
            return fail(format!(
                "slippage_bps must be above 0 and at most {MAX_IOC_BPS_FROM_MID}"
            ));
        }
        if self.max_spread_bps <= Decimal::ZERO || self.max_spread_bps > Decimal::from(200) {
            return fail("max_spread_bps must be above 0 and at most 200".into());
        }
        Ok(ema)
    }
}

/// The declared settings, as the bot shows and fills them.
#[must_use]
pub fn settings() -> Vec<SettingSpec> {
    let d = Decimal::from;
    let whole = |lo: i64, hi: i64| Range::new(d(lo), d(hi));
    vec![
        SettingSpec::choice("average", &AVERAGES, 0, "Moving average: ema or sma."),
        SettingSpec::int("fast_period", d_fast(), whole(2, 199), "Fast average, hourly bars."),
        SettingSpec::int("slow_period", d_slow(), whole(3, 200), "Slow average, hourly bars."),
        SettingSpec::int("atr_period", d_atr_period(), whole(2, 100), "ATR length, hourly bars."),
        SettingSpec::decimal(
            "atr_stop_mult",
            d_atr_mult(),
            Range::new(Decimal::new(5, 1), d(10)),
            "Trailing stop distance in ATRs behind the best close since entry.",
        )
        .tier(Tier::Limit)
        .loosening(Loosening::Up),
        SettingSpec::decimal("trade_usd", d_trade_usd(), whole(1, 100_000), "Dollars per entry.")
            .tier(Tier::Limit)
            .loosening(Loosening::Up),
        SettingSpec::decimal(
            "max_position_usd",
            d_max_usd(),
            whole(1, 1_000_000),
            "The most the position may be worth (USD).",
        )
        .tier(Tier::Limit)
        .loosening(Loosening::Up),
        SettingSpec::flag("allow_short", false, "Short on a cross down too; off is long only."),
        SettingSpec::int(
            "cooldown_hours",
            d_cooldown(),
            whole(0, i64::from(MAX_COOLDOWN_HOURS)),
            "Hours after an exit before another entry.",
        )
        .tier(Tier::Limit)
        .loosening(Loosening::Down),
        SettingSpec::decimal(
            "slippage_bps",
            d_slippage(),
            Range::new(Decimal::ONE, MAX_IOC_BPS_FROM_MID),
            "How far past the touch an IOC may fill (bps).",
        ),
        SettingSpec::decimal(
            "max_spread_bps",
            d_spread(),
            whole(1, 200),
            "No entry while the spread is wider than this (bps).",
        ),
    ]
}
