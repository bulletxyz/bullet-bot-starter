//! `signal-tilt`'s settings, their defaults and their bounds.

use bb_strategy_sdk::{Decimal, Loosening, Range, SettingSpec, StrategyError, Tier};
use bb_strategy_support::ioc::MAX_IOC_BPS_FROM_MID;
use serde::{Deserialize, Serialize};

pub const MAX_SLOW: u32 = 200;
pub const MAX_COOLDOWN_HOURS: u32 = 168;

/// Plain-English knobs for `signal-tilt`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[expect(clippy::struct_excessive_bools, reason = "one switch per signal and the short side")]
pub struct SignalTiltSettings {
    /// Fast EMA, hourly bars.
    #[serde(default = "d_fast")]
    pub fast_period: u32,
    /// Slow EMA, hourly bars.
    #[serde(default = "d_slow")]
    pub slow_period: u32,
    /// Read the `fear_greed` signal (0 to 100).
    #[serde(default = "on")]
    pub use_fear_greed: bool,
    /// Fear & Greed at or above this is bullish.
    #[serde(default = "d_fg_bull")]
    pub fear_greed_bull_above: Decimal,
    /// Fear & Greed at or below this is bearish.
    #[serde(default = "d_fg_bear")]
    pub fear_greed_bear_below: Decimal,
    /// Read the `news_tone` signal (about -10 to 10).
    #[serde(default = "on")]
    pub use_news_tone: bool,
    /// News tone at or above this is bullish, at or below minus this bearish.
    #[serde(default = "d_tone")]
    pub news_tone_threshold: Decimal,
    /// Read the `ai_score` signal (-1 to 1 by default).
    #[serde(default = "on")]
    pub use_ai_score: bool,
    /// AI score at or above this is bullish, at or below minus this bearish.
    #[serde(default = "d_ai")]
    pub ai_score_threshold: Decimal,
    /// Signals that must agree with the trend (none may disagree).
    #[serde(default = "d_min_agree")]
    pub min_agree: u32,
    /// Dollars per entry.
    #[serde(default = "d_trade_usd")]
    pub trade_usd: Decimal,
    /// The most the position may be worth, in dollars.
    #[serde(default = "d_max_usd")]
    pub max_position_usd: Decimal,
    /// Close when the price moves this % against the entry.
    #[serde(default = "d_stop")]
    pub stop_loss_pct: Decimal,
    /// Take short entries in a downtrend the signals agree with. Off: long only.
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

const fn on() -> bool {
    true
}
const fn d_fast() -> u32 {
    20
}
const fn d_slow() -> u32 {
    50
}
fn d_fg_bull() -> Decimal {
    Decimal::from(55)
}
fn d_fg_bear() -> Decimal {
    Decimal::from(45)
}
fn d_tone() -> Decimal {
    Decimal::ONE
}
fn d_ai() -> Decimal {
    Decimal::new(2, 1)
}
const fn d_min_agree() -> u32 {
    2
}
fn d_trade_usd() -> Decimal {
    Decimal::from(50)
}
fn d_max_usd() -> Decimal {
    Decimal::from(50)
}
fn d_stop() -> Decimal {
    Decimal::from(3)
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

impl Default for SignalTiltSettings {
    fn default() -> Self {
        Self {
            fast_period: d_fast(),
            slow_period: d_slow(),
            use_fear_greed: true,
            fear_greed_bull_above: d_fg_bull(),
            fear_greed_bear_below: d_fg_bear(),
            use_news_tone: true,
            news_tone_threshold: d_tone(),
            use_ai_score: true,
            ai_score_threshold: d_ai(),
            min_agree: d_min_agree(),
            trade_usd: d_trade_usd(),
            max_position_usd: d_max_usd(),
            stop_loss_pct: d_stop(),
            allow_short: false,
            cooldown_hours: d_cooldown(),
            slippage_bps: d_slippage(),
            max_spread_bps: d_spread(),
        }
    }
}

impl SignalTiltSettings {
    /// # Errors
    /// The first setting out of its bounds, in words.
    pub fn validate(&self) -> Result<(), StrategyError> {
        let fail = |why: String| Err(StrategyError(format!("signal-tilt: {why}")));
        if self.fast_period < 2
            || self.slow_period <= self.fast_period
            || self.slow_period > MAX_SLOW
        {
            return fail(format!("need 2 <= fast_period < slow_period <= {MAX_SLOW}"));
        }
        let hundred = Decimal::ONE_HUNDRED;
        let fg = (self.fear_greed_bear_below, self.fear_greed_bull_above);
        if fg.0 < Decimal::ZERO || fg.0 >= fg.1 || fg.1 > hundred {
            return fail("need 0 <= fear_greed_bear_below < fear_greed_bull_above <= 100".into());
        }
        if self.news_tone_threshold <= Decimal::ZERO || self.news_tone_threshold > Decimal::TEN {
            return fail("news_tone_threshold must be above 0 and at most 10".into());
        }
        if self.ai_score_threshold <= Decimal::ZERO || self.ai_score_threshold > Decimal::ONE {
            return fail("ai_score_threshold must be above 0 and at most 1".into());
        }
        let enabled = [self.use_fear_greed, self.use_news_tone, self.use_ai_score]
            .iter()
            .filter(|on| **on)
            .count();
        if self.min_agree == 0 || u32::try_from(enabled).unwrap_or(0) < self.min_agree {
            return fail(format!("min_agree must be 1 to the {enabled} signals enabled"));
        }
        if self.trade_usd < Decimal::ONE || self.max_position_usd < self.trade_usd {
            return fail("trade_usd must be at least 1 and at most max_position_usd".into());
        }
        if self.stop_loss_pct < Decimal::new(5, 1) || self.stop_loss_pct > Decimal::from(25) {
            return fail("stop_loss_pct must be 0.5 to 25".into());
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
    vec![
        SettingSpec::int("fast_period", d_fast(), whole(2, 199), "Fast EMA, hourly bars."),
        SettingSpec::int("slow_period", d_slow(), whole(3, 200), "Slow EMA, hourly bars."),
        SettingSpec::flag("use_fear_greed", true, "Read the fear_greed signal."),
        SettingSpec::decimal(
            "fear_greed_bull_above",
            d_fg_bull(),
            whole(0, 100),
            "Fear & Greed bullish at or above.",
        ),
        SettingSpec::decimal(
            "fear_greed_bear_below",
            d_fg_bear(),
            whole(0, 100),
            "Fear & Greed bearish at or below.",
        ),
        SettingSpec::flag("use_news_tone", true, "Read the news_tone signal."),
        SettingSpec::decimal(
            "news_tone_threshold",
            d_tone(),
            Range::new(Decimal::new(1, 1), d(10)),
            "News tone bullish at or above this, bearish at or below minus this.",
        ),
        SettingSpec::flag("use_ai_score", true, "Read the ai_score signal."),
        SettingSpec::decimal(
            "ai_score_threshold",
            d_ai(),
            Range::new(Decimal::new(1, 2), d(1)),
            "AI score bullish at or above this, bearish at or below minus this.",
        ),
        SettingSpec::int(
            "min_agree",
            d_min_agree(),
            whole(1, 3),
            "Signals that must agree with the trend.",
        )
        .tier(Tier::Limit)
        .loosening(Loosening::Down),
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
        SettingSpec::decimal(
            "stop_loss_pct",
            d_stop(),
            Range::new(Decimal::new(5, 1), d(25)),
            "Close when the price moves this % against the entry.",
        )
        .tier(Tier::Limit)
        .loosening(Loosening::Up),
        SettingSpec::flag("allow_short", false, "Short a downtrend the signals agree with."),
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
