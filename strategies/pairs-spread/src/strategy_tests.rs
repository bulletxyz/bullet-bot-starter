#![expect(clippy::arithmetic_side_effects, reason = "test arithmetic")]

use bb_strategy_sdk::testing::{Market, d, exchange, fill_of, market, placed};
use bb_strategy_sdk::{Candle, Event, FromSettings, NewOrder, Side, StrategyAdapter, Warmup};

use super::*;

const HOUR: u64 = 3_600_000;
const T0: u64 = 500_000 * HOUR;
const A: &str = "BTC-USD";
const B: &str = "ETH-USD";

/// `b` around 100 and `a = b^2 / 100`, give or take 0.4% each hour.
fn fair_a(b: Decimal) -> Decimal {
    b * b / d("100")
}

fn past() -> (Vec<Candle>, Vec<Candle>) {
    let bar = |i: u64, close: Decimal| Candle {
        open_ms: T0 - (24 - i) * HOUR,
        open: close,
        high: close,
        low: close,
        close,
        volume: Decimal::ZERO,
    };
    (0..24)
        .map(|i| {
            let b = Decimal::from(100 + (i % 7) * 2);
            let wobble = if i % 2 == 0 { d("1.004") } else { d("0.996") };
            (bar(i, fair_a(b) * wobble), bar(i, b))
        })
        .unzip()
}

fn strategy(extra: &serde_json::Value) -> PairsSpread {
    let mut s = serde_json::json!({ "lookback_hours": 24, "leg_usd": "100", "cooldown_hours": 6 });
    for (k, v) in extra.as_object().into_iter().flatten() {
        s[k] = v.clone();
    }
    let mut p = PairsSpread::from_settings(&s.to_string()).unwrap();
    let (pa, pb) = past();
    for (symbol, candles) in [(A, pa), (B, pb)] {
        let loaded = Warmup::Loaded { candles, source: "test".into(), now_ms: T0 };
        p.warm_up_market(Some(symbol), p.need(), loaded);
    }
    p
}

/// Both markets at `now`: `a` at `pa`, `b` at 110, holding `qa` and `qb`.
fn shown(now: u64, pa: Decimal, qa: &str, qb: &str) -> Market {
    let book_at = |symbol, p: Decimal| {
        let mut m = market(symbol, &(p - d("0.01")).to_string(), &(p + d("0.01")).to_string());
        m.facts.step_size = Some(d("0.0001"));
        m
    };
    let mut ma = book_at(A, pa);
    ma.position = d(qa);
    let mut mb = book_at(B, d("110"));
    mb.position = d(qb);
    Market::of(now, vec![exchange(BULLET, vec![ma, mb])])
}

fn tick(p: &mut PairsSpread, m: &Market) -> Vec<NewOrder> {
    placed(&p.on_event(&Event::Tick, &m.view())).into_iter().cloned().collect()
}

/// Started, then a tick with `a` rich by `pct` percent (flat).
fn stretched(p: &mut PairsSpread, pct: &str) -> Vec<NewOrder> {
    let fair = fair_a(d("110"));
    p.start(&shown(T0, fair, "0", "0").view()).unwrap();
    assert!(p.z.unwrap().abs() < d("1"), "fair: {:?}", p.z);
    tick(p, &shown(T0 + 1_000, fair * (d("1") + d(pct) / d("100")), "0", "0"))
}

#[test]
fn the_defaults_are_valid_and_bad_settings_are_refused() {
    assert!(PairsSpread::from_settings("{}").is_ok());
    for bad in [
        r#"{"market_a": "ETH-USD"}"#,
        r#"{"exit_z": "2", "entry_z": "2"}"#,
        r#"{"stop_z": "1.5"}"#,
        r#"{"lookback_hours": 10}"#,
        r#"{"symbol": "BTC-USD"}"#,
    ] {
        assert!(PairsSpread::from_settings(bad).is_err(), "{bad}");
    }
}

#[test]
fn without_both_markets_it_says_which_to_add_and_trades_nothing() {
    let mut p = strategy(&serde_json::json!({}));
    let only_a = Market::of(T0, vec![exchange(BULLET, vec![market(A, "99", "101")])]);
    assert!(placed(&p.start(&only_a.view()).unwrap()).is_empty());
    assert!(p.note.contains("ETH-USD"), "{}", p.note);
}

#[test]
fn a_rich_a_sells_a_and_buys_b_equal_dollars() {
    let mut p = strategy(&serde_json::json!({}));
    let orders = stretched(&mut p, "1");
    let z = p.z.unwrap();
    assert!(z > d("2") && z < d("3.5"), "{z}");
    assert_eq!(orders.len(), 2, "{orders:?}");
    let (sell, buy) = (&orders[0], &orders[1]);
    assert_eq!((sell.symbol.as_str(), sell.side, sell.reduce_only), (A, Side::Sell, false));
    assert_eq!((buy.symbol.as_str(), buy.side, buy.reduce_only), (B, Side::Buy, false));
    for o in &orders {
        let usd = o.quantity * o.price;
        assert!(usd > d("95") && usd < d("101"), "{usd}");
    }
    assert_eq!(p.side, Some(false));
}

#[test]
fn past_the_stop_z_nothing_is_entered() {
    let mut p = strategy(&serde_json::json!({}));
    assert!(stretched(&mut p, "3").is_empty());
    assert!(p.note.contains("stop"));
}

#[test]
fn a_reverted_spread_closes_both_legs_then_cools_down() {
    let mut p = strategy(&serde_json::json!({}));
    let entry = stretched(&mut p, "1");
    let fair = fair_a(d("110"));
    let (qa, qb) = ("-0.8264", "0.9090");
    let held = shown(T0 + 2_000, fair * d("1.01"), qa, qb);
    for o in &entry {
        p.on_event(&fill_of(o), &held.view());
    }
    assert!(tick(&mut p, &held).is_empty(), "still stretched: hold");
    let closes = tick(&mut p, &shown(T0 + 3_000, fair, qa, qb));
    assert_eq!(p.closing, Some("spread reverted"));
    assert_eq!(closes.len(), 2);
    assert!(closes.iter().all(|o| o.reduce_only));
    assert_eq!((closes[0].side, closes[1].side), (Side::Buy, Side::Sell));
    assert!(tick(&mut p, &shown(T0 + 40_000, fair, "0", "0")).is_empty());
    assert_eq!(p.exits, 1);
    assert!(tick(&mut p, &shown(T0 + 50_000, fair * d("1.01"), "0", "0")).is_empty());
    assert!(p.note.contains("cooling"));
}

#[test]
fn one_leg_alone_or_out_of_balance_is_closed() {
    let mut p = strategy(&serde_json::json!({}));
    stretched(&mut p, "1");
    let fair = fair_a(d("110"));
    let late = T0 + 30_000;
    let closes = tick(&mut p, &shown(late, fair * d("1.01"), "-0.8264", "0"));
    assert_eq!(p.closing, Some("legs not a balanced pair"));
    assert_eq!(closes.len(), 1);
    assert_eq!(
        (closes[0].symbol.as_str(), closes[0].side, closes[0].reduce_only),
        (A, Side::Buy, true)
    );

    let mut q = strategy(&serde_json::json!({}));
    stretched(&mut q, "1");
    tick(&mut q, &shown(late, fair * d("1.01"), "-0.8264", "0.3"));
    assert_eq!(q.closing, Some("legs not a balanced pair"), "100 vs 33 dollars");
}

#[test]
fn the_z_stop_and_the_max_hold_close_the_pair() {
    let fair = fair_a(d("110"));
    let (qa, qb) = ("-0.8264", "0.9090");
    let mut p = strategy(&serde_json::json!({}));
    stretched(&mut p, "1");
    tick(&mut p, &shown(T0 + 30_000, fair * d("1.01"), qa, qb));
    tick(&mut p, &shown(T0 + 31_000, fair * d("1.03"), qa, qb));
    assert_eq!(p.closing, Some("z stop"));

    let mut q = strategy(&serde_json::json!({ "max_hold_hours": 1 }));
    stretched(&mut q, "1");
    tick(&mut q, &shown(T0 + 30_000, fair * d("1.01"), qa, qb));
    assert!(q.closing.is_none());
    tick(&mut q, &shown(T0 + 30_000 + HOUR, fair * d("1.01"), qa, qb));
    assert_eq!(q.closing, Some("max hold"));
}
