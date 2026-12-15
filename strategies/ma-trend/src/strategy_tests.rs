#![expect(clippy::arithmetic_side_effects, reason = "test arithmetic")]

use std::sync::Arc;

use bb_strategy_sdk::testing::{Market, book, closed_candles, d, fill_of, placed};
use bb_strategy_sdk::{
    CandleInterval, Event, FromSettings, NewOrder, Side, StrategyAdapter, Warmup,
};

use super::*;

const HOUR: u64 = 3_600_000;
const T0: u64 = 500_000 * HOUR;

/// SMA 2 over SMA 4, ATR 2, 100 USD entries: a short history to cross quickly.
fn quick(extra: &serde_json::Value) -> MaTrend {
    let mut s = serde_json::json!({
        "average": "sma", "fast_period": 2, "slow_period": 4, "atr_period": 2,
        "trade_usd": "100", "max_position_usd": "100", "atr_stop_mult": "1"
    });
    for (k, v) in extra.as_object().into_iter().flatten() {
        s[k] = v.clone();
    }
    MaTrend::from_settings(&s.to_string()).unwrap()
}

fn eth(now_ms: u64, mid: Decimal) -> Market {
    let half = d("0.01");
    let mut m = Market::new("ETH-USD", "0", "0", now_ms);
    m.set_book(Some(book(&(mid - half).to_string(), &(mid + half).to_string(), "100")));
    m.main_mut().unwrap().facts.step_size = Some(d("0.001"));
    m
}

/// Warmed on a falling market, then one tick an hour at `mids`: every order placed, in order.
fn run(s: &mut MaTrend, mids: &[&str]) -> Vec<NewOrder> {
    let past = closed_candles(CandleInterval::H1, T0, &["110", "108", "106", "104", "102", "100"]);
    s.warm_up(Warmup::Loaded { candles: past, source: "test".into(), now_ms: T0 });
    s.start(&eth(T0, d(mids[0])).view()).unwrap();
    let mut orders = Vec::new();
    for (k, m) in mids.iter().enumerate() {
        let now = T0 + HOUR * u64::try_from(k).unwrap() + 1_000;
        let out = s.on_event(&Event::Tick, &eth(now, d(m)).view());
        orders.extend(placed(&out).into_iter().cloned());
    }
    orders
}

#[test]
fn the_defaults_are_valid_and_bad_settings_are_refused() {
    assert!(MaTrend::from_settings("{}").is_ok());
    for bad in [
        r#"{"fast_period": 50, "slow_period": 50}"#,
        r#"{"average": "wma"}"#,
        r#"{"trade_usd": "100", "max_position_usd": "50"}"#,
        r#"{"atr_stop_mult": "0"}"#,
        r#"{"max_spread_bps": "0"}"#,
        r#"{"symbol": "BTC-USD"}"#,
    ] {
        assert!(MaTrend::from_settings(bad).is_err(), "{bad}");
    }
}

#[test]
fn a_past_cross_is_not_a_signal_and_a_trend_alone_does_not_enter() {
    let mut s = quick(&serde_json::json!({}));
    let orders = run(&mut s, &["100", "99", "98", "97"]);
    assert!(orders.is_empty(), "{orders:?}");
    assert_eq!(s.trend_up, Some(false));
}

#[test]
fn a_live_cross_up_buys_trade_usd_once() {
    let mut s = quick(&serde_json::json!({}));
    let orders = run(&mut s, &["104", "110", "116", "118", "120"]);
    assert_eq!(orders.len(), 1, "one entry, then busy or held: {orders:?}");
    let o = &orders[0];
    assert_eq!((o.side, o.reduce_only, o.symbol.as_str()), (Side::Buy, false, "ETH-USD"));
    assert!(o.quantity * d("116") <= d("100.01"));
}

#[test]
fn a_cross_down_is_not_shorted_unless_allowed() {
    let rising = ["100", "102", "104", "106", "108", "110"];
    let fall = ["110", "100", "90", "85"];
    for (allow, want) in [(false, 0), (true, 1)] {
        let mut s = quick(&serde_json::json!({ "allow_short": allow }));
        let past = closed_candles(CandleInterval::H1, T0, &rising);
        s.warm_up(Warmup::Loaded { candles: past, source: "test".into(), now_ms: T0 });
        s.start(&eth(T0, d("110")).view()).unwrap();
        let mut shorts = 0;
        for (k, m) in fall.iter().enumerate() {
            let now = T0 + HOUR * u64::try_from(k).unwrap() + 1_000;
            let out = s.on_event(&Event::Tick, &eth(now, d(m)).view());
            shorts += placed(&out).iter().filter(|o| o.side == Side::Sell).count();
        }
        assert_eq!(shorts, want, "allow_short {allow}");
    }
}

#[test]
fn the_atr_stop_closes_the_whole_position_reduce_only_and_retries() {
    let mut s = quick(&serde_json::json!({}));
    let entry = run(&mut s, &["104", "110", "116"]);
    let now = T0 + 2 * HOUR + 5_000;
    let mut held = eth(now, d("116"));
    held.main_mut().unwrap().position = d("0.862");
    held.main_mut().unwrap().avg_entry = Some(d("116"));
    assert!(placed(&s.on_event(&fill_of(&entry[0]), &held.view())).is_empty());
    assert!(placed(&s.on_event(&Event::Tick, &held.view())).is_empty(), "held above its stop");
    let stop = s.stop.unwrap();
    assert!(stop < d("116"));
    let mut crash = eth(now + 1_000, stop - d("1"));
    crash.main_mut().unwrap().position = d("0.862");
    let out = s.on_event(&Event::Tick, &crash.view());
    let close = placed(&out);
    assert_eq!(close.len(), 1);
    assert_eq!(
        (close[0].side, close[0].quantity, close[0].reduce_only),
        (Side::Sell, d("0.862"), true)
    );
    assert_eq!(s.closing, Some("ATR stop"));
    assert!(placed(&s.on_event(&Event::Tick, &crash.view())).is_empty(), "one in flight");
    crash.now_ms += 20_000;
    assert_eq!(placed(&s.on_event(&Event::Tick, &crash.view())).len(), 1, "retried once let go");
}

#[test]
fn no_entry_while_cooling_down_or_on_a_wide_spread() {
    let mut s = quick(&serde_json::json!({ "cooldown_hours": 6 }));
    run(&mut s, &["104", "110", "116"]);
    let now = T0 + 3 * HOUR;
    let mut held = eth(now, d("116"));
    held.main_mut().unwrap().position = d("0.862");
    s.on_event(&Event::Tick, &held.view());
    // Flat again: an exit, then a cross inside the cooldown.
    s.on_event(&Event::Tick, &eth(now + 30_000, d("116")).view());
    assert_eq!(s.exits, 1);
    s.cross = Some(true);
    assert!(placed(&s.on_event(&Event::Tick, &eth(now + 60_000, d("116")).view())).is_empty());
    assert!(s.note.contains("cooling"));

    let mut wide = quick(&serde_json::json!({}));
    run(&mut wide, &["104"]);
    wide.cross = Some(true);
    let mut m = eth(T0 + 10_000, d("104"));
    m.main_mut().unwrap().book = Some(Arc::new(book("103", "105", "100")));
    assert!(placed(&wide.on_event(&Event::Tick, &m.view())).is_empty());
    assert!(wide.note.contains("spread"));
}
