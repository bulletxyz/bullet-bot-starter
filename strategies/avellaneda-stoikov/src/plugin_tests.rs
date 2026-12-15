//! avellaneda-stoikov as a plugin: the bot's defaults and the owner's sizes quote the instance's
//! market off Bullet's own book.

use std::collections::BTreeMap;

use bb_strategy_sdk::testing::{Market, on_bullet, placed};
use bb_strategy_sdk::{Describe, FromSettings, MarketEvent, NewOrder, OrderBook, StrategyAdapter};
use bb_strategy_support::plugin::{Plugin, default_settings};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use crate::AvellanedaStoikov;
use crate::report::tests as report_tests;

const T: u64 = 1_794_398_400_000;

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// The bot's defaults and the owner's sizes (the settings it requires).
fn settings() -> String {
    let mut table = default_settings(&Plugin::<AvellanedaStoikov>::describe());
    table.insert("order_size".into(), json!("0.1"));
    table.insert("max_position".into(), json!("0.3"));
    table.insert("min_refresh_interval_ms".into(), json!(0));
    Value::Object(table).to_string()
}

fn eth(bid: &str, ask: &str, now_ms: u64) -> Market {
    let mut m = Market::new("ETH-USD", "0", "0", now_ms);
    m.set_book(Some(OrderBook {
        bids: BTreeMap::from([(d(bid), d("5"))]),
        asks: BTreeMap::from([(d(ask), d("5"))]),
        last_update_id: 0,
    }));
    m
}

/// Sized in USD: the base sizes left at the bot's defaults.
fn usd_settings() -> String {
    let mut table = default_settings(&Plugin::<AvellanedaStoikov>::describe());
    table.insert("order_usd".into(), json!("300"));
    table.insert("max_position_usd".into(), json!("900"));
    table.insert("min_refresh_interval_ms".into(), json!(0));
    Value::Object(table).to_string()
}

/// The quotes placed over two book updates of `market(bid, ask, now)`.
#[expect(clippy::arithmetic_side_effects, reason = "test clock")]
fn quotes(settings: &str, market: impl Fn(&str, &str, u64) -> Market) -> Vec<NewOrder> {
    let mut plugin = Plugin::<AvellanedaStoikov>::from_settings(settings).unwrap();
    plugin.start(&market("3000", "3001", T).view()).unwrap();
    let mut orders = Vec::new();
    for (i, (bid, ask)) in [("3000.5", "3001.5"), ("3001", "3002")].iter().enumerate() {
        let now = T + 1_000 * (u64::try_from(i).unwrap() + 1) * 11;
        let view = market(bid, ask, now);
        let out = plugin.on_event(&on_bullet("ETH-USD", MarketEvent::Book), &view.view());
        orders.extend(placed(&out).into_iter().cloned());
    }
    report_tests::assert_within_host_limits(&plugin.report());
    orders
}

#[test]
fn the_plugin_declares_no_reference_venue_no_fees_and_defaults_its_model() {
    let descriptor = Plugin::<AvellanedaStoikov>::describe();
    let paths: Vec<&str> = descriptor.settings.iter().map(|s| s.path.as_str()).collect();
    for hidden in ["symbol", "exchange", "reference_exchange", "fees.maker_bps"] {
        assert!(!paths.contains(&hidden), "{hidden} is declared");
    }
    let required: Vec<&str> =
        descriptor.settings.iter().filter(|s| s.required).map(|s| s.path.as_str()).collect();
    assert!(required.is_empty(), "{required:?}");
    let defaults = default_settings(&descriptor);
    for size in ["order_size", "max_position", "order_usd", "max_position_usd"] {
        assert_eq!(defaults[size], json!("0"), "{size}");
    }
    assert_eq!(<Plugin<AvellanedaStoikov> as Describe>::NAME, "avellaneda-stoikov");
    assert!(descriptor.check().is_ok());
}

#[test]
fn settings_it_cannot_run_are_refused_at_init() {
    assert!(Plugin::<AvellanedaStoikov>::from_settings(&settings()).is_ok());
    assert!(Plugin::<AvellanedaStoikov>::from_settings(&usd_settings()).is_ok());
    let defaults = Value::Object(default_settings(&Plugin::<AvellanedaStoikov>::describe()));
    assert!(Plugin::<AvellanedaStoikov>::from_settings(&defaults.to_string()).is_err());
    let no_size = json!({ "max_position": "1" }).to_string();
    assert!(Plugin::<AvellanedaStoikov>::from_settings(&no_size).is_err());
    let no_cap = json!({ "order_usd": "10" }).to_string();
    assert!(Plugin::<AvellanedaStoikov>::from_settings(&no_cap).is_err());
    let usd_cap_below_size = json!({ "order_usd": "20", "max_position_usd": "10" }).to_string();
    assert!(Plugin::<AvellanedaStoikov>::from_settings(&usd_cap_below_size).is_err());
    let cap_below_size = json!({ "order_size": "2", "max_position": "1" }).to_string();
    assert!(Plugin::<AvellanedaStoikov>::from_settings(&cap_below_size).is_err());
}

#[test]
fn it_quotes_post_only_on_both_sides_of_the_instances_market() {
    let orders = quotes(&settings(), eth);
    assert!(!orders.is_empty());
    assert!(orders.iter().all(|o| o.symbol == "ETH-USD" && o.quantity <= d("0.3")));
    assert!(orders.iter().all(|o| o.order_type == bb_strategy_sdk::OrderType::PostOnly));
    let bids = orders.iter().filter(|o| o.side == bb_strategy_sdk::Side::Buy).count();
    assert!(bids > 0 && bids < orders.len(), "both sides");
}

#[test]
fn sized_in_usd_it_quotes_the_dollars_at_the_mid_in_whole_steps() {
    let stepped = |bid: &str, ask: &str, now: u64| {
        let mut m = eth(bid, ask, now);
        m.main_mut().unwrap().facts.step_size = Some(d("0.001"));
        m
    };
    let orders = quotes(&usd_settings(), stepped);
    assert!(!orders.is_empty());
    // $300 at a mid of about 3001 is 0.09997 ETH, rounded down to 0.099.
    assert!(orders.iter().all(|o| o.quantity == d("0.099")), "{orders:?}");
}

#[test]
fn sized_in_usd_below_one_step_it_quotes_nothing() {
    let mut table =
        serde_json::from_str::<serde_json::Map<String, Value>>(&usd_settings()).unwrap();
    table.insert("order_usd".into(), json!("1"));
    let coarse = |bid: &str, ask: &str, now: u64| {
        let mut m = eth(bid, ask, now);
        m.main_mut().unwrap().facts.step_size = Some(d("0.01"));
        m
    };
    assert!(quotes(&Value::Object(table).to_string(), coarse).is_empty());
}
