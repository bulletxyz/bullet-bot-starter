//! avellaneda-stoikov as a plugin (`bb_strategy_support::plugin`): on the instance's market, quoting
//! off Bullet's own book (a plugin has no Binance feed, so no reference venue is declared) and with
//! no fee floor of the owner's (Bullet's maker fee is zero). The owner sizes it in the market's base
//! units (`order_size`, `max_position`) or in USD at the current mid (`order_usd`,
//! `max_position_usd`): the base settings default to 0 so the bot never fills a size of its own,
//! and one of each pair must be set. `gamma` and `kappa` take their defaults when not set.

use bb_strategy_sdk::{Descriptor, FromSettings, StrategyError};
use bb_strategy_support::plugin::{PluginBuild, on_first_market};
use serde_json::{Map, Value};

use crate::AvellanedaStoikov;

/// Model inputs the native build requires and a plugin defaults (to the declared default).
const DEFAULTED: &[(&str, &str)] = &[("gamma", "1"), ("kappa", "1")];

/// Sizes the native build requires in base units and a plugin may leave at 0 for its USD twin.
const SIZED_IN_USD_OR_BASE: &[&str] = &["order_size", "max_position"];

impl PluginBuild for AvellanedaStoikov {
    const HIDDEN: &'static [&'static str] = &[
        "exchange",
        "symbol",
        "reference_exchange",
        "reference_symbol",
        "reference_market",
        "reference_stale_secs",
        "fees",
    ];

    fn build(mut settings: Map<String, Value>, markets: &[String]) -> Result<Self, StrategyError> {
        for (path, default) in DEFAULTED {
            settings.entry(*path).or_insert_with(|| Value::String((*default).into()));
        }
        Self::from_settings(&on_first_market(settings, markets)?)
    }

    fn plugin_descriptor() -> Descriptor {
        let mut descriptor = <Self as bb_strategy_sdk::Describe>::describe();
        descriptor.settings.retain(|s| !bb_strategy_support::plugin::hidden(Self::HIDDEN, &s.path));
        for spec in &mut descriptor.settings {
            if DEFAULTED.iter().any(|(path, _)| *path == spec.path) {
                spec.required = false;
            }
            if SIZED_IN_USD_OR_BASE.contains(&spec.path.as_str()) {
                spec.required = false;
                spec.default = rust_decimal::Decimal::ZERO;
            }
        }
        descriptor
    }
}

#[cfg(test)]
#[path = "plugin_tests.rs"]
mod tests;
