use bb_strategy_sdk::testing::{book, d, market};
use bb_strategy_sdk::{NewOrder, OrderResult, OrderType, Trade};

use super::*;

const NOW: u64 = 1_800_000_000_000;

fn eth() -> MarketView {
    let mut m = market("ETH-USD", "99.9", "100.1");
    m.facts.step_size = Some(d("0.01"));
    m.facts.tick_size = Some(d("0.01"));
    m
}

fn order(intent: &Intent) -> &NewOrder {
    match intent {
        Intent::On { intent: ExchangeIntent::Place(o), .. } => o,
        other => panic!("not a place: {other:?}"),
    }
}

fn fill(o: &NewOrder) -> Event {
    let trade = Trade {
        exchange: BULLET.into(),
        symbol: o.symbol.clone(),
        order_id: "1".into(),
        trade_id: None,
        client_id: o.client_id.clone(),
        side: o.side,
        price: o.price,
        quantity: o.quantity,
        timestamp: None,
    };
    Event::Market {
        exchange: BULLET.into(),
        symbol: o.symbol.clone(),
        event: MarketEvent::Fill(trade),
    }
}

fn enter(leg: &mut Leg, m: &MarketView, usd: &str, cap: &str, now: u64) -> Result<Intent, Skip> {
    let mut ids = ClientIdIssuer::own(NOW);
    leg.enter(m, Side::Buy, d(usd), d(cap), d("10"), d("30"), &mut ids, now)
}

#[test]
fn an_entry_is_sized_in_dollars_and_trimmed_to_the_cap() {
    let mut leg = Leg::new("ETH-USD");
    let intent = enter(&mut leg, &eth(), "50", "500", NOW).unwrap();
    let o = order(&intent);
    assert_eq!(
        (o.side, o.quantity, o.order_type, o.reduce_only),
        (Side::Buy, d("0.5"), OrderType::Market, false)
    );
    let mut held = eth();
    held.position = d("-4.8");
    let mut leg = Leg::new("ETH-USD");
    let o = enter(&mut leg, &held, "50", "500", NOW).unwrap();
    assert_eq!(order(&o).quantity, d("0.2"), "the cap counts a short too");
    held.position = d("5");
    assert_eq!(
        Leg::new("ETH-USD").clone().enter(
            &held,
            Side::Buy,
            d("50"),
            d("500"),
            d("10"),
            d("30"),
            &mut ClientIdIssuer::own(NOW),
            NOW
        ),
        Err(Skip::AtCap)
    );
}

#[test]
fn no_entry_on_a_wide_or_missing_book() {
    let mut wide = eth();
    wide.book = Some(std::sync::Arc::new(book("99", "101", "10")));
    assert_eq!(enter(&mut Leg::new("ETH-USD"), &wide, "50", "500", NOW), Err(Skip::WideSpread));
    let mut none = eth();
    none.book = None;
    assert_eq!(enter(&mut Leg::new("ETH-USD"), &none, "50", "500", NOW), Err(Skip::NoBook));
}

#[test]
fn one_ioc_in_flight_until_its_fill_or_the_settle_time() {
    let mut leg = Leg::new("ETH-USD");
    let first = enter(&mut leg, &eth(), "50", "500", NOW).unwrap();
    assert_eq!(enter(&mut leg, &eth(), "50", "500", NOW + 1_000), Err(Skip::Busy));
    leg.observe(&fill(order(&first)));
    assert!(enter(&mut leg, &eth(), "50", "500", NOW + 2_000).is_ok());
    assert_eq!(enter(&mut leg, &eth(), "50", "500", NOW + 3_000), Err(Skip::Busy));
    assert!(enter(&mut leg, &eth(), "50", "500", NOW + 2_000 + SETTLE_MS).is_ok(), "let go");
}

#[test]
fn a_refused_place_frees_the_leg_and_another_markets_fill_does_not() {
    let mut leg = Leg::new("ETH-USD");
    let sent = enter(&mut leg, &eth(), "50", "500", NOW).unwrap();
    let mut other = order(&sent).clone();
    other.symbol = "BTC-USD".into();
    leg.observe(&fill(&other));
    assert!(leg.busy(NOW + 1));
    let client_id = order(&sent).client_id.clone();
    let refused =
        OrderResult { order_id: None, client_id, success: false, error: Some("no".into()) };
    leg.observe(&Event::Outcome { intent: sent, result: refused });
    assert!(!leg.busy(NOW + 1));
}

#[test]
fn a_close_takes_the_whole_position_wider_each_attempt_until_flat() {
    let mut leg = Leg::new("ETH-USD");
    let mut ids = ClientIdIssuer::own(NOW);
    let mut m = eth();
    assert!(leg.close(&m, d("10"), &mut ids, NOW).is_none(), "flat");
    m.position = d("1.5");
    let first = leg.close(&m, d("10"), &mut ids, NOW).unwrap();
    let o1 = order(&first).clone();
    assert_eq!((o1.side, o1.quantity, o1.reduce_only), (Side::Sell, d("1.5"), true));
    assert!(leg.close(&m, d("10"), &mut ids, NOW + 1).is_none(), "one in flight");
    leg.observe(&fill(&o1));
    let second = leg.close(&m, d("10"), &mut ids, NOW + 2).unwrap();
    assert!(order(&second).price < o1.price, "wider");
    assert_eq!(leg.close_attempts(), 2);
    m.position = Decimal::ZERO;
    leg.observe(&fill(order(&second)));
    assert!(leg.close(&m, d("10"), &mut ids, NOW + 3).is_none());
    assert_eq!(leg.close_attempts(), 0);
}
