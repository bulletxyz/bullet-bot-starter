//! rsi-momentum as a plugin: the bot's defaults run it on the instance's market, sized in dollars.

#![expect(clippy::arithmetic_side_effects, reason = "test arithmetic")]

use std::collections::BTreeMap;

use bb_strategy_sdk::testing::{Market, on_bullet, placed};
use bb_strategy_sdk::{Describe, FromSettings, MarketEvent, OrderBook, StrategyAdapter};
use bb_strategy_support::plugin::{Plugin, default_settings};
use rust_decimal::Decimal;
use serde_json::Value;

use crate::RsiMomentum;

const MIN: u64 = 60_000;
const T0: u64 = 20_000 * 1_440 * MIN;
/// Period-2 closes crossing up through 60 at the close of the sixth candle (as `adapter_tests`).
const LONG: [&str; 7] = ["100", "101", "102", "103", "99", "104", "104"];

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// The bot's defaults with `extra` over them.
fn settings(extra: &Value) -> String {
    let mut table = default_settings(&Plugin::<RsiMomentum>::describe());
    if let Value::Object(extra) = extra {
        table.extend(extra.clone());
    }
    Value::Object(table).to_string()
}

fn eth(now_ms: u64, mid: Decimal) -> Market {
    let mut shown = Market::new("ETH-USD", "0", "0", now_ms);
    let half = d("0.05");
    shown.set_book(Some(OrderBook {
        bids: BTreeMap::from([(mid - half, d("1000"))]),
        asks: BTreeMap::from([(mid + half, d("1000"))]),
        last_update_id: 0,
    }));
    shown.main_mut().unwrap().facts.step_size = Some(d("0.001"));
    shown.bullet_mut().unwrap().positions = Some(Vec::new());
    shown
}

#[test]
fn the_plugin_declares_no_market_no_base_unit_cap_and_no_loss_stop_of_its_own() {
    let paths: Vec<String> =
        Plugin::<RsiMomentum>::describe().settings.into_iter().map(|s| s.path).collect();
    for hidden in ["symbol", "max_position", "daily_loss_usd"] {
        assert!(!paths.iter().any(|p| p == hidden), "{hidden} is declared");
    }
    assert!(paths.iter().any(|p| p == "notional_usd"));
    assert_eq!(<Plugin<RsiMomentum> as Describe>::NAME, "rsi-momentum");
    assert!(Plugin::<RsiMomentum>::from_settings(&settings(&Value::Null)).is_ok());
    let crossed = serde_json::json!({ "short_below": "70" });
    assert!(Plugin::<RsiMomentum>::from_settings(&settings(&crossed)).is_err());
}

#[test]
fn a_cross_buys_notional_usd_on_the_instances_market() {
    let extra = serde_json::json!({ "interval": "1m", "rsi_period": 2, "notional_usd": "100" });
    let mut plugin = Plugin::<RsiMomentum>::from_settings(&settings(&extra)).unwrap();
    let start = eth(T0 + 1_000, d("100"));
    plugin.start(&start.view()).unwrap();
    let mut orders = Vec::new();
    for (i, price) in LONG.iter().enumerate() {
        let now_ms = T0 + u64::try_from(i).unwrap() * MIN + 1_000;
        let mut shown = eth(now_ms, d(price));
        shown.bullet_mut().unwrap().positions = None;
        let out =
            plugin.on_event(&on_bullet("ETH-USD", MarketEvent::Mark(d(price))), &shown.view());
        orders.extend(placed(&out).into_iter().cloned());
    }
    assert_eq!(orders.len(), 1, "{orders:?}");
    let entry = &orders[0];
    assert_eq!(entry.symbol, "ETH-USD");
    assert!(!entry.reduce_only);
    assert!(entry.quantity * d("104") <= d("100"), "never past notional_usd");
}

/// A warm-up that failed with a long error: the report's fields stay within a plugin host's
/// limits (the note clipped), so the report never faults.
#[test]
fn a_long_warm_up_note_is_reported_within_the_hosts_limits() {
    let report = crate::RsiReport {
        symbol: "ETH-USD".into(),
        interval: "1m".into(),
        rsi: None,
        closes_to_warm: 14,
        mark: Some(d("3000.5")),
        cooldown_candles_left: 0,
        close_attempts: None,
        close_failing: false,
        history: Some(format!("It couldn't load past prices ({}).", "e".repeat(600))),
    };
    bb_strategy_support::within_host_limits(&report).unwrap();
}
