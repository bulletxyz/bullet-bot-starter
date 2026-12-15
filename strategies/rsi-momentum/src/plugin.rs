//! rsi-momentum as a plugin (`bb_strategy_support::plugin`): on the instance's market, with no
//! cap in base units of the owner's and no daily loss stop of its own declared (the bot's limits are
//! the plugin's stop). It enters only when flat, `notional_usd` at the mark, so that is its cap.

use bb_strategy_sdk::{FromSettings, StrategyError};
use bb_strategy_support::plugin::{PluginBuild, on_first_market};
use serde_json::{Map, Value};

use crate::RsiMomentum;

/// The base-unit cap a plugin runs with: past any entry `notional_usd` buys (an entry only when
/// flat, sized `notional_usd / mark`), so the dollar size is the cap.
const UNCAPPED_BASE: &str = "1000000000";

impl PluginBuild for RsiMomentum {
    const HIDDEN: &'static [&'static str] = &["symbol", "max_position", "daily_loss_usd"];

    fn build(mut settings: Map<String, Value>, markets: &[String]) -> Result<Self, StrategyError> {
        settings.entry("max_position").or_insert_with(|| Value::String(UNCAPPED_BASE.into()));
        Self::from_settings(&on_first_market(settings, markets)?)
    }

    fn seed_client_ids(&mut self, now_ms: u64) {
        self.reseed_client_ids(now_ms);
    }
}

#[cfg(test)]
#[path = "plugin_tests.rs"]
mod tests;
