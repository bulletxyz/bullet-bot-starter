//! A trend filter gated by outside signals, on any Bullet market, on hourly candles.
//!
//! - [`settings`]: the knobs, their defaults and bounds.
//! - [`votes`]: how `fear_greed`, `news_tone` and `ai_score` vote, and when the gate opens.
//! - [`strategy`]: [`SignalTilt`]: in the hourly EMA trend's direction (long only by default), only
//!   while every enabled signal is fresh, none disagrees and `min_agree` agree; out on the trend's
//!   reversal, a signal turning against it, or `stop_loss_pct`; `cooldown_hours` after each exit.

pub mod settings;
pub mod strategy;
pub mod votes;

use bb_strategy_sdk::{
    BULLET, Decimal, Describe, Descriptor, ExchangeNeed, FromSettings, ReportField, StrategyError,
    StrategyReport,
};
use bb_strategy_support::{MAX_REPORT_TEXT, clip};

pub use settings::SignalTiltSettings;
pub use strategy::SignalTilt;

/// What it shows of itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignalTiltReport {
    pub symbol: Option<String>,
    pub trend: Option<&'static str>,
    pub closing: Option<&'static str>,
    pub entries: u64,
    pub exits: u64,
    pub note: String,
    pub warmed: String,
}

impl SignalTiltReport {
    fn of(s: &SignalTilt) -> Self {
        Self {
            symbol: s.symbol.clone(),
            trend: s.trend_up.map(|up| if up { "up" } else { "down" }),
            closing: s.closing,
            entries: s.entries,
            exits: s.exits,
            note: s.note.clone(),
            warmed: s.warmed.clone(),
        }
    }
}

impl StrategyReport for SignalTiltReport {
    fn headline(&self) -> String {
        let sym = self.symbol.as_deref().unwrap_or("market");
        let text = match self.closing {
            Some(why) => format!("Closing {sym} ({why})"),
            None => format!("{sym}: {}", self.note),
        };
        clip(&text, MAX_REPORT_TEXT)
    }

    fn fields(&self) -> Vec<ReportField> {
        let mut fields = vec![
            ReportField::number("entries", Decimal::from(self.entries)),
            ReportField::number("exits", Decimal::from(self.exits)),
            ReportField::text("warmed_up", clip(&self.warmed, bb_strategy_sdk::MAX_FIELD_TEXT)),
        ];
        fields.extend(self.trend.map(|t| ReportField::text("trend", t)));
        fields.extend(self.closing.map(|c| ReportField::text("closing", c)));
        fields
    }
}

impl FromSettings for SignalTilt {
    fn from_settings(settings: &str) -> Result<Self, StrategyError> {
        let parsed: SignalTiltSettings = serde_json::from_str(settings)
            .map_err(|e| StrategyError(format!("signal-tilt settings: {e}")))?;
        Self::new(parsed)
    }
}

impl Describe for SignalTilt {
    const NAME: &'static str = "signal-tilt";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    fn describe() -> Descriptor {
        Descriptor {
            summary: "Hourly EMA trend filter that trades only when the fear_greed, news_tone and \
                      ai_score signals agree with the trend; stands aside when any is stale or \
                      disagrees, with a fixed stop, a dollar cap and a cooldown."
                .into(),
            settings: settings::settings(),
            settings_schema: schemars::schema_for!(SignalTiltSettings),
            exchanges: vec![ExchangeNeed::new(BULLET)],
            signals: votes::needs(),
            ..Descriptor::default()
        }
    }
}

bb_strategy_sdk::export_strategy!(SignalTilt);
