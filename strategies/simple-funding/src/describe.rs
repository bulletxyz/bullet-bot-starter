//! simple-funding as the bot registers it: its name, its settings and its build from them.

use bb_strategy_sdk::{
    BULLET, Describe, Descriptor, ExchangeNeed, SettingSpec, StrategyError, ValidateConfig,
};

use crate::{SimpleFunding, SimpleFundingActor, SimpleFundingConfig};

impl Describe for SimpleFunding {
    const NAME: &'static str = "simple-funding";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    fn describe() -> Descriptor {
        Descriptor {
            summary: "Bullet-only funding carry: shorts the markets paying the most funding and \
                      longs those paying the least, dollar-neutral at entry, in small legs under \
                      position, leverage and daily loss caps."
                .into(),
            settings: crate::settings().iter().map(SettingSpec::from).collect(),
            settings_schema: schemars::schema_for!(SimpleFundingConfig),
            exchanges: vec![ExchangeNeed::new(BULLET)],
            ..Descriptor::default()
        }
        .with_multi_symbol(true)
    }
}

impl SimpleFunding {
    /// Built from its settings (JSON text) over `symbols`, the Bullet markets it may trade.
    ///
    /// # Errors
    /// Settings it can't run with.
    pub fn from_settings_over(settings: &str, symbols: Vec<String>) -> Result<Self, StrategyError> {
        let config: SimpleFundingConfig = serde_json::from_str(settings)
            .map_err(|e| StrategyError(format!("simple-funding settings: {e}")))?;
        config.validate().map_err(StrategyError)?;
        Ok(Self::new(SimpleFundingActor::new(config, symbols)))
    }
}
