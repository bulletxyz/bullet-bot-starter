//! Moving-average crossover trend follower on any Bullet market, on hourly candles.
//!
//! - [`settings`]: the knobs, their defaults and bounds.
//! - [`strategy`]: [`MaTrend`]: a fresh fast/slow cross enters `trade_usd` (within
//!   `max_position_usd`) with a marketable IOC; the opposite cross or an ATR trailing stop closes
//!   it reduce-only; `cooldown_hours` after each exit. One position at a time.

pub mod settings;
pub mod strategy;

use bb_strategy_sdk::{
    BULLET, Decimal, Describe, Descriptor, ExchangeNeed, FromSettings, ReportField, StrategyError,
    StrategyReport,
};
use bb_strategy_support::clip;

pub use settings::MaTrendSettings;
pub use strategy::MaTrend;

/// What it shows of itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaTrendReport {
    pub symbol: Option<String>,
    pub trend: Option<&'static str>,
    pub stop: Option<Decimal>,
    pub closing: Option<&'static str>,
    pub entries: u64,
    pub exits: u64,
    pub note: String,
    pub warmed: String,
}

impl MaTrendReport {
    fn of(s: &MaTrend) -> Self {
        Self {
            symbol: s.symbol.clone(),
            trend: s.trend_up.map(|up| if up { "up" } else { "down" }),
            stop: s.stop,
            closing: s.closing,
            entries: s.entries,
            exits: s.exits,
            note: s.note.clone(),
            warmed: s.warmed.clone(),
        }
    }
}

impl StrategyReport for MaTrendReport {
    fn headline(&self) -> String {
        let sym = self.symbol.as_deref().unwrap_or("market");
        let text = match (self.closing, self.trend) {
            (Some(why), _) => format!("Closing {sym} ({why})"),
            (None, Some(trend)) => format!("{sym} trend {trend}: {}", self.note),
            (None, None) => format!("{sym}: warming up the averages"),
        };
        clip(&text, bb_strategy_support::MAX_REPORT_TEXT)
    }

    fn fields(&self) -> Vec<ReportField> {
        let mut fields = vec![
            ReportField::number("entries", Decimal::from(self.entries)),
            ReportField::number("exits", Decimal::from(self.exits)),
            ReportField::text("warmed_up", clip(&self.warmed, bb_strategy_sdk::MAX_FIELD_TEXT)),
        ];
        fields.extend(self.trend.map(|t| ReportField::text("trend", t)));
        fields.extend(self.stop.map(|s| ReportField::number("stop", s.round_dp(6).normalize())));
        fields.extend(self.closing.map(|c| ReportField::text("closing", c)));
        fields
    }
}

impl FromSettings for MaTrend {
    fn from_settings(settings: &str) -> Result<Self, StrategyError> {
        let parsed: MaTrendSettings = serde_json::from_str(settings)
            .map_err(|e| StrategyError(format!("ma-trend settings: {e}")))?;
        Self::new(parsed)
    }
}

impl Describe for MaTrend {
    const NAME: &'static str = "ma-trend";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    fn describe() -> Descriptor {
        Descriptor {
            summary:
                "Trend follower on hourly candles: enters on a fresh fast/slow moving-average \
                      cross, exits on the opposite cross or an ATR trailing stop; one position, \
                      capped in dollars, with a cooldown after each exit."
                    .into(),
            settings: settings::settings(),
            settings_schema: schemars::schema_for!(MaTrendSettings),
            exchanges: vec![ExchangeNeed::new(BULLET)],
            ..Descriptor::default()
        }
    }
}

bb_strategy_sdk::export_strategy!(MaTrend);
