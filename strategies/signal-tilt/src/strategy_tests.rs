#![expect(clippy::arithmetic_side_effects, reason = "test arithmetic")]

use bb_strategy_sdk::testing::{Market, closed_candles, d, fill_of, placed};
use bb_strategy_sdk::{
    CandleInterval, Describe, Event, FromSettings, NewOrder, Side, SignalValue, StrategyAdapter,
    Warmup,
};

use super::*;

const HOUR: u64 = 3_600_000;
const T0: u64 = 500_000 * HOUR;

fn tilt(extra: &serde_json::Value) -> SignalTilt {
    let mut s = serde_json::json!({ "fast_period": 2, "slow_period": 4, "trade_usd": "100", "max_position_usd": "100" });
    for (k, v) in extra.as_object().into_iter().flatten() {
        s[k] = v.clone();
    }
    let mut t = SignalTilt::from_settings(&s.to_string()).unwrap();
    let rising = closed_candles(CandleInterval::H1, T0, &["90", "92", "94", "96", "98", "100"]);
    t.warm_up(Warmup::Loaded { candles: rising, source: "test".into(), now_ms: T0 });
    t
}

fn signal(name: &str, value: &str, stale: bool) -> SignalValue {
    SignalValue { name: name.into(), value: d(value), event_at_ms: T0, observed_at_ms: T0, stale }
}

fn bullish() -> Vec<SignalValue> {
    vec![
        signal("fear_greed", "70", false),
        signal("news_tone", "2.5", false),
        signal("ai_score", "0.5", false),
    ]
}

fn eth(now: u64, price: &str, position: &str, signals: Vec<SignalValue>) -> Market {
    let p = d(price);
    let mut m =
        Market::new("ETH-USD", &(p - d("0.01")).to_string(), &(p + d("0.01")).to_string(), now);
    let main = m.main_mut().unwrap();
    main.facts.step_size = Some(d("0.001"));
    main.position = d(position);
    main.avg_entry = (!main.position.is_zero()).then(|| d("100"));
    m.signals = signals;
    m
}

fn tick(t: &mut SignalTilt, m: &Market) -> Vec<NewOrder> {
    placed(&t.on_event(&Event::Tick, &m.view())).into_iter().cloned().collect()
}

#[test]
fn it_declares_its_three_signals_and_refuses_bad_settings() {
    let names: Vec<String> = SignalTilt::describe().signals.into_iter().map(|s| s.name).collect();
    assert_eq!(names, ["fear_greed", "news_tone", "ai_score"]);
    assert!(SignalTilt::describe().check().is_ok());
    assert!(SignalTilt::from_settings("{}").is_ok());
    for bad in [
        r#"{"min_agree": 0}"#,
        r#"{"use_news_tone": false, "use_ai_score": false, "min_agree": 2}"#,
        r#"{"fear_greed_bull_above": "40"}"#,
        r#"{"stop_loss_pct": "0"}"#,
    ] {
        assert!(SignalTilt::from_settings(bad).is_err(), "{bad}");
    }
}

#[test]
fn an_uptrend_the_signals_agree_with_buys_trade_usd() {
    let mut t = tilt(&serde_json::json!({}));
    t.start(&eth(T0, "100", "0", Vec::new()).view()).unwrap();
    let orders = tick(&mut t, &eth(T0 + 1_000, "100", "0", bullish()));
    assert_eq!(orders.len(), 1, "{}", t.note);
    let o = &orders[0];
    assert_eq!((o.side, o.reduce_only), (Side::Buy, false));
    assert!(o.quantity * d("100") <= d("100"));
}

#[test]
fn it_stands_aside_when_a_signal_is_stale_missing_or_disagrees() {
    let cases = [
        (
            "stale",
            vec![
                signal("fear_greed", "70", true),
                signal("news_tone", "2", false),
                signal("ai_score", "0.5", false),
            ],
        ),
        ("missing", vec![signal("fear_greed", "70", false), signal("news_tone", "2", false)]),
        (
            "disagrees",
            vec![
                signal("fear_greed", "70", false),
                signal("news_tone", "2", false),
                signal("ai_score", "-0.5", false),
            ],
        ),
        (
            "agree",
            vec![
                signal("fear_greed", "50", false),
                signal("news_tone", "0", false),
                signal("ai_score", "0.5", false),
            ],
        ),
    ];
    for (why, signals) in cases {
        let mut t = tilt(&serde_json::json!({}));
        t.start(&eth(T0, "100", "0", Vec::new()).view()).unwrap();
        assert!(tick(&mut t, &eth(T0 + 1_000, "100", "0", signals)).is_empty(), "{why}");
        assert!(t.note.contains(why), "{why}: {}", t.note);
    }
    let mut off = tilt(&serde_json::json!({ "use_ai_score": false }));
    off.start(&eth(T0, "100", "0", Vec::new()).view()).unwrap();
    let two = vec![signal("fear_greed", "70", false), signal("news_tone", "2", false)];
    assert_eq!(
        tick(&mut off, &eth(T0 + 1_000, "100", "0", two)).len(),
        1,
        "a disabled signal is not read"
    );
}

#[test]
fn a_signal_turning_against_the_position_or_the_stop_closes_it() {
    let mut t = tilt(&serde_json::json!({}));
    t.start(&eth(T0, "100", "0", Vec::new()).view()).unwrap();
    let entry = tick(&mut t, &eth(T0 + 1_000, "100", "0", bullish()));
    let held = eth(T0 + 2_000, "100", "1", bullish());
    t.on_event(&fill_of(&entry[0]), &held.view());
    assert!(tick(&mut t, &held).is_empty());
    let mut turned = bullish();
    turned[1] = signal("news_tone", "-3", false);
    let close = tick(&mut t, &eth(T0 + 3_000, "100", "1", turned));
    assert_eq!(t.closing, Some("a signal turned against it"));
    assert_eq!(
        (close[0].side, close[0].quantity, close[0].reduce_only),
        (Side::Sell, d("1"), true)
    );

    let mut s = tilt(&serde_json::json!({}));
    s.start(&eth(T0, "100", "1", bullish()).view()).unwrap();
    let stale = vec![signal("fear_greed", "70", true)];
    assert!(
        tick(&mut s, &eth(T0 + 1_000, "99", "1", stale.clone())).is_empty(),
        "stale alone holds"
    );
    assert_eq!(tick(&mut s, &eth(T0 + 2_000, "96.9", "1", stale)).len(), 1);
    assert_eq!(s.closing, Some("stop loss"));
}

#[test]
fn after_an_exit_it_waits_out_the_cooldown() {
    let mut t = tilt(&serde_json::json!({ "cooldown_hours": 2 }));
    t.start(&eth(T0, "100", "1", bullish()).view()).unwrap();
    assert!(tick(&mut t, &eth(T0 + 1_000, "100", "0", bullish())).is_empty());
    assert_eq!(t.exits, 1);
    assert!(t.note.contains("cooling"));
    assert_eq!(tick(&mut t, &eth(T0 + 1_000 + 2 * HOUR, "100", "0", bullish())).len(), 1);
}
