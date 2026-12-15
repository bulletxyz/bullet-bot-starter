//! The grid as a plugin: the settings the bot hands it build a derived grid on the instance's
//! market, laid from the candles loaded before the start.

#![expect(clippy::arithmetic_side_effects, reason = "test arithmetic")]

use std::collections::BTreeMap;

use bb_strategy_sdk::testing::{Market, SimHost, placed};
use bb_strategy_sdk::{
    Candle, CandleInterval, Describe, FromSettings, OrderBook, StrategyAdapter, Warmup,
};
use bb_strategy_support::plugin::{Plugin, default_settings};
use rust_decimal::Decimal;
use serde_json::Value;

use crate::GridStrategy;

const NOON: u64 = 1_794_398_400_000;

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn candle(c: &str, spread: &str) -> Candle {
    let (c, spread) = (d(c), d(spread));
    Candle {
        open_ms: 0,
        open: c,
        high: c + spread,
        low: c - spread,
        close: c,
        volume: Decimal::ZERO,
    }
}

/// The settings the bot hands the plugin when the owner set none.
fn bot_defaults() -> String {
    Value::Object(default_settings(&Plugin::<GridStrategy>::describe())).to_string()
}

/// SOL-USD on Bullet around 80, a tick of 0.001 and a lot of 0.01, flat.
fn sol() -> Market {
    let mut market = Market::new("SOL-USD", "0", "0", NOON);
    let bids = BTreeMap::from([(d("79.99"), d("10"))]);
    let asks = BTreeMap::from([(d("80.01"), d("10"))]);
    market.set_book(Some(OrderBook { bids, asks, last_update_id: 0 }));
    market.bullet_mut().unwrap().positions = Some(Vec::new());
    let facts = &mut market.main_mut().unwrap().facts;
    facts.tick_size = Some(d("0.001"));
    facts.step_size = Some(d("0.01"));
    market
}

#[test]
fn the_plugin_declares_no_setting_that_would_fix_the_grid() {
    let paths: Vec<String> =
        Plugin::<GridStrategy>::describe().settings.into_iter().map(|s| s.path).collect();
    for fixed in ["symbol", "exchange", "lower_price", "upper_price", "num_levels", "order_size"] {
        assert!(!paths.iter().any(|p| p == fixed), "{fixed} is declared");
    }
    assert!(paths.iter().any(|p| p == "amount_usd"));
    assert_eq!(<Plugin<GridStrategy> as Describe>::NAME, "grid");
    assert_eq!(<Plugin<GridStrategy> as Describe>::VERSION, env!("CARGO_PKG_VERSION"));
}

#[test]
fn the_bots_defaults_build_a_grid_and_bad_settings_are_refused() {
    assert!(Plugin::<GridStrategy>::from_settings(&bot_defaults()).is_ok());
    assert!(Plugin::<GridStrategy>::from_settings(r#"{"amount_usd":"-5"}"#).is_err());
}

#[test]
fn a_plugin_grid_lays_its_levels_on_the_instances_market_from_the_loaded_candles() {
    let mut plugin = Plugin::<GridStrategy>::from_settings(&bot_defaults()).unwrap();
    let needs = plugin.market_histories();
    assert!(!needs.is_empty(), "a derived grid reads its candles");
    for need in needs {
        let bars: Vec<Candle> = if need.need.interval == CandleInterval::D1 {
            (0..31).map(|i| candle(if i % 2 == 0 { "80" } else { "83.2" }, "1")).collect()
        } else {
            (0..15).map(|_| candle("80", "0.25")).collect()
        };
        let warmup = Warmup::Loaded { candles: bars, source: "Binance".into(), now_ms: NOON };
        plugin.warm_up_market(need.symbol.as_deref(), need.need, warmup);
    }
    let mut sim = SimHost::new(plugin, sol());
    let sent = sim.start().unwrap();
    let orders = placed(&sent);
    assert!(!orders.is_empty());
    assert!(orders.iter().all(|o| o.symbol == "SOL-USD"), "on the instance's market");
    let ids: Vec<_> = orders.iter().filter_map(|o| o.client_id.clone()).collect();
    assert_eq!(ids.len(), orders.len());
}

#[test]
fn a_plugin_grid_without_its_candles_refuses_to_start() {
    let mut plugin = Plugin::<GridStrategy>::from_settings(&bot_defaults()).unwrap();
    for need in plugin.market_histories() {
        plugin.warm_up_market(
            need.symbol.as_deref(),
            need.need,
            Warmup::Unavailable("down".into()),
        );
    }
    assert!(SimHost::new(plugin, sol()).start().is_err());
}
