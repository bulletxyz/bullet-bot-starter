//! `pairs-spread`'s settings, their defaults and their bounds.

use bb_strategy_sdk::param_spec::ParamSpec;
use bb_strategy_sdk::{Decimal, Loosening, Range, Setting, SettingSpec, StrategyError, Tier};
use bb_strategy_support::ioc::MAX_IOC_BPS_FROM_MID;
use serde::{Deserialize, Serialize};

/// The longest window, in hourly bars (the host loads at most 999).
pub const MAX_LOOKBACK: u32 = 720;
pub const MAX_HOLD_HOURS: u32 = 720;
pub const MAX_COOLDOWN_HOURS: u32 = 168;

/// Plain-English knobs for `pairs-spread`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PairsSpreadSettings {
    /// The first market (`a` in `ln a - beta ln b`).
    #[serde(default = "d_a")]
    pub market_a: String,
    /// The second market.
    #[serde(default = "d_b")]
    pub market_b: String,
    /// Hourly bars in the hedge ratio and the z-score's window.
    #[serde(default = "d_lookback")]
    pub lookback_hours: u32,
    /// Enter when the z-score is at least this far from zero.
    #[serde(default = "d_entry")]
    pub entry_z: Decimal,
    /// Exit when it comes back within this of zero.
    #[serde(default = "d_exit")]
    pub exit_z: Decimal,
    /// Stop out when it runs this far from zero on the side entered.
    #[serde(default = "d_stop")]
    pub stop_z: Decimal,
    /// Close both legs after this many hours whatever the z-score.
    #[serde(default = "d_hold")]
    pub max_hold_hours: u32,
    /// Dollars in each leg: one long, one short, equal in USD at entry.
    #[serde(default = "d_leg")]
    pub leg_usd: Decimal,
    /// Hours after an exit before another entry.
    #[serde(default = "d_cooldown")]
    pub cooldown_hours: u32,
    /// How far past the touch an IOC may fill (bps).
    #[serde(default = "d_slippage")]
    pub slippage_bps: Decimal,
    /// No entry while either book's spread is wider than this (bps).
    #[serde(default = "d_spread")]
    pub max_spread_bps: Decimal,
}

pub const DEFAULT_A: &str = "BTC-USD";
pub const DEFAULT_B: &str = "ETH-USD";

fn d_a() -> String {
    DEFAULT_A.into()
}
fn d_b() -> String {
    DEFAULT_B.into()
}
const fn d_lookback() -> u32 {
    168
}
fn d_entry() -> Decimal {
    Decimal::TWO
}
fn d_exit() -> Decimal {
    Decimal::new(5, 1)
}
fn d_stop() -> Decimal {
    Decimal::new(35, 1)
}
const fn d_hold() -> u32 {
    48
}
fn d_leg() -> Decimal {
    Decimal::from(50)
}
const fn d_cooldown() -> u32 {
    12
}
fn d_slippage() -> Decimal {
    Decimal::from(10)
}
fn d_spread() -> Decimal {
    Decimal::from(20)
}

impl Default for PairsSpreadSettings {
    fn default() -> Self {
        Self {
            market_a: d_a(),
            market_b: d_b(),
            lookback_hours: d_lookback(),
            entry_z: d_entry(),
            exit_z: d_exit(),
            stop_z: d_stop(),
            max_hold_hours: d_hold(),
            leg_usd: d_leg(),
            cooldown_hours: d_cooldown(),
            slippage_bps: d_slippage(),
            max_spread_bps: d_spread(),
        }
    }
}

impl PairsSpreadSettings {
    /// # Errors
    /// The first setting out of its bounds, in words.
    pub fn validate(&self) -> Result<(), StrategyError> {
        let fail = |why: String| Err(StrategyError(format!("pairs-spread: {why}")));
        let (a, b) = (self.market_a.trim(), self.market_b.trim());
        if a.is_empty() || b.is_empty() || a == b {
            return fail("market_a and market_b must be two different markets".into());
        }
        if !(24..=MAX_LOOKBACK).contains(&self.lookback_hours) {
            return fail(format!("lookback_hours must be 24 to {MAX_LOOKBACK}"));
        }
        let z_ok = Decimal::ZERO <= self.exit_z
            && self.exit_z < self.entry_z
            && self.entry_z < self.stop_z
            && self.stop_z <= Decimal::TEN;
        if !z_ok {
            return fail("need 0 <= exit_z < entry_z < stop_z <= 10".into());
        }
        if !(1..=MAX_HOLD_HOURS).contains(&self.max_hold_hours) {
            return fail(format!("max_hold_hours must be 1 to {MAX_HOLD_HOURS}"));
        }
        if self.leg_usd < Decimal::ONE {
            return fail("leg_usd must be at least 1".into());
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
        Ok(())
    }
}

/// The declared settings, as the bot shows and fills them.
#[must_use]
pub fn settings() -> Vec<SettingSpec> {
    let d = Decimal::from;
    let whole = |lo: i64, hi: i64| Range::new(d(lo), d(hi));
    let text =
        |path, default, help| SettingSpec::from(&Setting::of(ParamSpec::text(path, default, help)));
    let z = |path, default, help| {
        SettingSpec::decimal(path, default, Range::new(Decimal::ZERO, d(10)), help)
    };
    vec![
        text("market_a", DEFAULT_A, "First market; add both to exchanges.bullet.markets."),
        text("market_b", DEFAULT_B, "Second market."),
        SettingSpec::int(
            "lookback_hours",
            d_lookback(),
            whole(24, i64::from(MAX_LOOKBACK)),
            "Hourly bars in the hedge ratio and z-score window.",
        ),
        z("entry_z", d_entry(), "Enter at this z-score (either side)."),
        z("exit_z", d_exit(), "Exit when the z-score is back within this."),
        z("stop_z", d_stop(), "Stop out at this z-score on the side entered.")
            .tier(Tier::Limit)
            .loosening(Loosening::Up),
        SettingSpec::int(
            "max_hold_hours",
            d_hold(),
            whole(1, i64::from(MAX_HOLD_HOURS)),
            "Close both legs after this many hours.",
        )
        .tier(Tier::Limit)
        .loosening(Loosening::Up),
        SettingSpec::decimal("leg_usd", d_leg(), whole(1, 100_000), "Dollars in each leg.")
            .tier(Tier::Limit)
            .loosening(Loosening::Up),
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
            "No entry while either spread is wider than this (bps).",
        ),
    ]
}
