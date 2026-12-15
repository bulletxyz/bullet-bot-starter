//! simple-funding as a plugin: a multi-market descriptor, the bot's defaults, and a start over the
//! markets the instance trades.

use bb_strategy_sdk::testing::{Market, exchange, market};
use bb_strategy_sdk::{BULLET, Describe, FromSettings, Intent, StrategyAdapter};
use bb_strategy_support::plugin::{Plugin, default_settings};
use serde_json::Value;

use crate::SimpleFunding;

fn bot_defaults() -> String {
    Value::Object(default_settings(&Plugin::<SimpleFunding>::describe())).to_string()
}

#[test]
fn the_plugin_trades_many_markets_and_declares_every_setting() {
    let descriptor = Plugin::<SimpleFunding>::describe();
    assert!(descriptor.multi_symbol);
    assert!(descriptor.check().is_ok());
    let paths: Vec<String> = descriptor.settings.into_iter().map(|s| s.path).collect();
    let want: Vec<String> = crate::settings().into_iter().map(|s| s.path).collect();
    assert_eq!(paths, want);
    assert_eq!(<Plugin<SimpleFunding> as Describe>::NAME, "simple-funding");
}

#[test]
fn the_bots_defaults_build_it_and_bad_settings_are_refused() {
    assert!(Plugin::<SimpleFunding>::from_settings(&bot_defaults()).is_ok());
    let too_lev = serde_json::json!({ "max_leverage": "9" }).to_string();
    assert!(Plugin::<SimpleFunding>::from_settings(&too_lev).is_err());
}

#[test]
fn a_start_over_the_instances_markets_reads_the_venue_first() {
    let mut plugin = Plugin::<SimpleFunding>::from_settings(&bot_defaults()).unwrap();
    let sized = |symbol, bid, ask| {
        let mut m = market(symbol, bid, ask);
        m.facts.step_size = Some(rust_decimal::Decimal::new(1, 3));
        m
    };
    let markets = vec![sized("ETH-USD", "2999", "3001"), sized("SOL-USD", "149", "151")];
    let shown = Market::of(1_800_000_000_000, vec![exchange(BULLET, markets)]);
    let out = plugin.start(&shown.view()).unwrap();
    assert!(out.iter().any(|i| matches!(i, Intent::Request { .. })), "{out:?}");
    assert!(!out.iter().any(|i| matches!(i, Intent::On { .. })), "nothing traded before a read");
}

/// Every market's signal, position and live funding as the status shows them: its fields stay
/// within a plugin host's limits (one per market and map), not one JSON text per map.
#[test]
fn a_status_over_many_markets_reports_within_the_hosts_limits() {
    let per_market = |v: &str| -> serde_json::Map<String, Value> {
        (0..30).map(|i| (format!("MARKET{i}-USD"), Value::String(v.into()))).collect()
    };
    let status = crate::actor::report::SimpleFundingStatus {
        status: serde_json::json!({
            "strategy": "simple-funding", "halted": false, "markets": 30,
            "positions": per_market("-0.0123"), "signals": per_market("0.000125"),
            "live_funding_8h": per_market("0.0001"), "unwinds": per_market("0.5 3"),
            "equity": "10000.5",
        }),
    };
    bb_strategy_support::within_host_limits(&status).unwrap();
    let fields = bb_strategy_sdk::StrategyReport::fields(&status);
    assert!(fields.iter().any(|f| f.name == "signals.MARKET0-USD"));
}
