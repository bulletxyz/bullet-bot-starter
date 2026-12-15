//! simple-funding as a plugin (`bb_strategy_support::plugin`): its universe is the Bullet markets
//! the instance trades (`exchanges.bullet.markets`). Nothing is kept across a restart (a plugin's
//! `Persist` is dropped): its own daily loss stop starts a new baseline at each start, and a
//! restart over open positions it can't know as its own is refused unless
//! `adopt_existing_positions` is on (see AGENTS.md).

use bb_strategy_sdk::StrategyError;
use bb_strategy_support::plugin::PluginBuild;
use serde_json::{Map, Value};

use crate::SimpleFunding;

impl PluginBuild for SimpleFunding {
    const HIDDEN: &'static [&'static str] = &[];

    fn build(settings: Map<String, Value>, markets: &[String]) -> Result<Self, StrategyError> {
        Self::from_settings_over(&Value::Object(settings).to_string(), markets.to_vec())
    }

    fn seed_client_ids(&mut self, now_ms: u64) {
        self.reseed_client_ids(now_ms);
    }
}

#[cfg(test)]
#[path = "plugin_tests.rs"]
mod tests;
