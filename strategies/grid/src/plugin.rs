//! The grid as a plugin (`bb_strategy_support::plugin`): on the instance's market, with no fixed
//! range, levels, size, cap or fee floor of the owner's (each is derived as when omitted), and the
//! trend filter on at its defaults, so a market trending through the range holds the opening orders.

use bb_strategy_sdk::{FromSettings, StrategyError};
use bb_strategy_support::plugin::{PluginBuild, on_first_market};
use serde_json::{Map, Value};

use crate::GridStrategy;

impl PluginBuild for GridStrategy {
    const HIDDEN: &'static [&'static str] = &[
        "exchange",
        "symbol",
        "lower_price",
        "upper_price",
        "num_levels",
        "anchor_price",
        "order_size",
        "max_position",
        "fees",
    ];

    fn build(settings: Map<String, Value>, markets: &[String]) -> Result<Self, StrategyError> {
        Self::from_settings(&on_first_market(settings, markets)?)
    }

    fn seed_client_ids(&mut self, now_ms: u64) {
        self.reseed_client_ids(now_ms);
    }
}

#[cfg(test)]
#[path = "plugin_tests.rs"]
mod tests;
