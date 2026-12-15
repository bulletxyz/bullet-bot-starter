//! Dollar-neutral pairs trade on two Bullet markets, on hourly bars.
//!
//! - [`settings`]: the knobs, their defaults and bounds.
//! - [`model`]: the rolling OLS hedge ratio of the log prices and the log spread's z-score.
//! - [`strategy`]: [`PairsSpread`]: past `entry_z` it sells the rich leg and buys the cheap one,
//!   `leg_usd` each; it closes both on `exit_z`, `stop_z` or `max_hold_hours`, and whenever the legs
//!   are not a balanced pair; `cooldown_hours` after each exit.

pub mod model;
pub mod settings;
pub mod strategy;

use bb_strategy_sdk::{
    BULLET, Decimal, Describe, Descriptor, ExchangeNeed, FromSettings, ReportField, StrategyError,
    StrategyReport,
};
use bb_strategy_support::{MAX_REPORT_TEXT, clip};

pub use settings::PairsSpreadSettings;
pub use strategy::PairsSpread;

/// What it shows of itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairsSpreadReport {
    pub pair: String,
    pub z: Option<Decimal>,
    pub beta: Option<Decimal>,
    pub side: Option<&'static str>,
    pub closing: Option<&'static str>,
    pub entries: u64,
    pub exits: u64,
    pub note: String,
    pub warmed: String,
}

impl PairsSpreadReport {
    fn of(s: &PairsSpread) -> Self {
        Self {
            pair: format!("{} / {}", s.s.market_a, s.s.market_b),
            z: s.z.map(|z| z.round_dp(2)),
            beta: s.beta.map(|b| b.round_dp(3)),
            side: s.side.map(|long| if long { "long spread" } else { "short spread" }),
            closing: s.closing,
            entries: s.entries,
            exits: s.exits,
            note: s.note.clone(),
            warmed: s.warmed.clone(),
        }
    }
}

impl StrategyReport for PairsSpreadReport {
    fn headline(&self) -> String {
        let z = self.z.map_or_else(|| "z n/a".into(), |z| format!("z {z}"));
        let what = self.side.unwrap_or("flat");
        clip(&format!("{} {what}, {z}: {}", self.pair, self.note), MAX_REPORT_TEXT)
    }

    fn fields(&self) -> Vec<ReportField> {
        let mut fields = vec![
            ReportField::number("entries", Decimal::from(self.entries)),
            ReportField::number("exits", Decimal::from(self.exits)),
            ReportField::text("warmed_up", clip(&self.warmed, bb_strategy_sdk::MAX_FIELD_TEXT)),
        ];
        fields.extend(self.z.map(|z| ReportField::number("z", z)));
        fields.extend(self.beta.map(|b| ReportField::number("hedge_ratio", b)));
        fields.extend(self.side.map(|s| ReportField::text("side", s)));
        fields.extend(self.closing.map(|c| ReportField::text("closing", c)));
        fields
    }
}

impl FromSettings for PairsSpread {
    fn from_settings(settings: &str) -> Result<Self, StrategyError> {
        let parsed: PairsSpreadSettings = serde_json::from_str(settings)
            .map_err(|e| StrategyError(format!("pairs-spread settings: {e}")))?;
        Self::new(parsed)
    }
}

impl Describe for PairsSpread {
    const NAME: &'static str = "pairs-spread";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    fn describe() -> Descriptor {
        Descriptor {
            summary:
                "Dollar-neutral pairs trade on two Bullet markets: sells the rich leg and buys \
                      the cheap one when the log spread's z-score stretches, closes both when it \
                      reverts, runs to the stop z, or is held too long."
                    .into(),
            settings: settings::settings(),
            settings_schema: schemars::schema_for!(PairsSpreadSettings),
            exchanges: vec![ExchangeNeed::new(BULLET)],
            ..Descriptor::default()
        }
        .with_multi_symbol(true)
    }
}

bb_strategy_sdk::export_strategy!(PairsSpread);
