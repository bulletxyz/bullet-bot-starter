//! avellaneda-stoikov as the bot registers it: its name, its settings and its build from them.

use bb_strategy_sdk::{
    BULLET, Describe, Descriptor, ExchangeNeed, FromSettings, SettingSpec, StrategyError,
};

use crate::{AvellanedaStoikov, AvellanedaStoikovConfig};

impl Describe for AvellanedaStoikov {
    const NAME: &'static str = "avellaneda-stoikov";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    fn describe() -> Descriptor {
        Descriptor {
            summary: "Avellaneda-Stoikov market maker on one Bullet market: a post-only ladder \
                      around a reservation price that leans against inventory, the spread from \
                      rolling volatility within a floor and a ceiling, capped at max_position."
                .into(),
            settings: crate::settings().iter().map(SettingSpec::from).collect(),
            settings_schema: schemars::schema_for!(AvellanedaStoikovConfig),
            exchanges: vec![ExchangeNeed::new(BULLET)],
            ..Descriptor::default()
        }
    }
}

impl FromSettings for AvellanedaStoikov {
    fn from_settings(settings: &str) -> Result<Self, StrategyError> {
        let config: AvellanedaStoikovConfig = serde_json::from_str(settings)
            .map_err(|e| StrategyError(format!("avellaneda-stoikov settings: {e}")))?;
        config.validate().map_err(StrategyError)?;
        Ok(Self::new(config))
    }
}
