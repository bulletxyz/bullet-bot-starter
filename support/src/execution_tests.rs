use std::collections::BTreeMap;

use bb_strategy_sdk::{
    BULLET, Event, ExchangeIntent, Intent, MarketFacts, Order, OrderBook, OrderResult, OrderStatus,
    OrderType, Side,
};
use rust_decimal::Decimal;

use super::*;

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn book(bid: &str, ask: &str) -> OrderBook {
    OrderBook {
        bids: BTreeMap::from([(d(bid), d("1"))]),
        asks: BTreeMap::from([(d(ask), d("1"))]),
        last_update_id: 1,
    }
}

fn outcome(
    intent: ExchangeIntent,
    success: bool,
    order_id: Option<&str>,
    cid: Option<&str>,
) -> (Intent, OrderResult) {
    (
        Intent::on(BULLET, intent),
        OrderResult {
            order_id: order_id.map(str::to_string),
            client_id: cid.map(str::to_string),
            success,
            error: (!success).then(|| "rejected".into()),
        },
    )
}

#[test]
fn order_slot_handles_place_unknown_reconcile_lag_and_cancel() {
    let mut slot = OrderSlot::new("BTC-USD", Side::Buy);
    assert!(slot.is_idle());

    let ex = slot.place(1_000, "cid-1".into(), d("100"), d("0.5"), OrderType::PostOnly, false);
    assert_eq!(slot.state(), OrderSlotState::PendingPlace);
    // Unknown must keep the slot occupied, not free it for a duplicate order.
    let intent = Intent::on(BULLET, ex.clone());
    assert!(slot.on_unknown(&intent));
    assert_eq!(slot.state(), OrderSlotState::PendingPlace);

    // Within lag window, an empty open_orders list keeps the slot held.
    slot.reconcile(10_000, &[], DEFAULT_LIST_LAG_MS);
    assert!(slot.is_active());

    // After lag window, missing order clears slot.
    slot.reconcile(32_000, &[], DEFAULT_LIST_LAG_MS);
    assert!(slot.is_idle());

    // Place again -> Outcome ok -> Resting -> Cancel -> Outcome ok -> Idle.
    let ex2 = slot.place(40_000, "cid-2".into(), d("100"), d("0.5"), OrderType::PostOnly, false);
    let (i2, r2) = outcome(ex2, true, Some("oid-2"), Some("cid-2"));
    assert!(slot.on_outcome(&i2, &r2));
    assert_eq!(slot.state(), OrderSlotState::Resting);
    assert_eq!(slot.resting_price(), Some(d("100")));
    assert!(!slot.needs_reprice(d("100.05"), d("0.5"), d("10"), d("0.1")));
    assert!(slot.needs_reprice(d("100.2"), d("0.5"), d("10"), d("0.1")));

    let cxl = slot.cancel(41_000).unwrap();
    assert_eq!(slot.state(), OrderSlotState::PendingCancel);
    let (ci, cr) = outcome(cxl, true, Some("oid-2"), Some("cid-2"));
    assert!(slot.on_outcome(&ci, &cr));
    assert!(slot.is_idle());
}

#[test]
fn order_slot_processes_terminal_order_event() {
    let mut slot = OrderSlot::new("ETH-USD", Side::Sell);
    let ex = slot.place(1_000, "c-1".into(), d("2000"), d("1"), OrderType::PostOnly, false);
    let (i, r) = outcome(ex, true, Some("v-1"), Some("c-1"));
    slot.on_outcome(&i, &r);

    let ord = Order {
        id: "v-1".into(),
        client_id: Some("c-1".into()),
        symbol: "ETH-USD".into(),
        side: Side::Sell,
        order_type: OrderType::PostOnly,
        price: d("2000"),
        quantity: d("1"),
        filled_quantity: d("1"),
        status: OrderStatus::Filled,
    };
    assert!(slot.on_order(&ord));
    assert!(slot.is_idle());
}

#[test]
fn quote_pair_skips_crossing_orders_and_reprices_on_drift() {
    let mut issuer = ClientIdIssuer::own(1_000);
    let mut qp = QuotePair::new("SOL-USD");
    let facts = MarketFacts {
        tick_size: Some(d("0.01")),
        step_size: Some(d("0.1")),
        ..MarketFacts::default()
    };
    let b = book("99.50", "100.50");

    // Bid crosses ask -> skipped; ask valid -> placed.
    let intents = qp.sync_quotes(
        1_000,
        Some(&b),
        &facts,
        Some((d("100.55"), d("1.23"))),
        Some((d("101.003"), d("1.23"))),
        d("10"),
        &mut issuer,
    );
    assert_eq!(intents.len(), 1);
    let ExchangeIntent::Place(new_ord) = &intents[0] else {
        panic!("expected Place");
    };
    assert_eq!(new_ord.side, Side::Sell);
    assert_eq!(new_ord.price, d("101.01")); // ceiled for Sell
    assert_eq!(new_ord.quantity, d("1.2")); // floored to step 0.1

    // Mark ask resting, then move ask target -> emits Cancel.
    let (i, r) = outcome(intents[0].clone(), true, Some("ask-1"), new_ord.client_id.as_deref());
    let _ = Event::Outcome { intent: i.clone(), result: r.clone() };
    assert!(qp.on_outcome(&i, &r));

    let next = qp.sync_quotes(
        2_000,
        Some(&b),
        &facts,
        None,
        Some((d("102.00"), d("1.2"))),
        d("10"),
        &mut issuer,
    );
    assert!(matches!(next.as_slice(), [ExchangeIntent::Cancel(_)]));
}

#[test]
fn trailing_stop_and_twap_schedule_behave_accurately() {
    let mut ts = TrailingStop::from_fraction(Side::Buy, d("100"), d("0.05")).unwrap();
    assert!(!ts.update(d("110")));
    assert_eq!(ts.stop_price(), Some(d("104.5")));
    assert!(!ts.update(d("105")));
    assert!(ts.update(d("104.5")));
    assert!(ts.is_triggered());

    let mut short_ts = TrailingStop::from_distance(Side::Sell, d("100"), d("5")).unwrap();
    assert!(!short_ts.update(d("90")));
    assert_eq!(short_ts.stop_price(), Some(d("95")));
    assert!(short_ts.update(d("96")));

    let mut twap = TwapSchedule::new(d("10"), 3, 1_000);
    // Slice 1 at t=0: floor(10/3, 0.1) = 3.3
    assert_eq!(twap.due_qty(0, d("0.1")), d("3.3"));
    // Before interval elapses -> 0
    assert_eq!(twap.due_qty(500, d("0.1")), Decimal::ZERO);
    // Slice 2 at t=1000: remaining 6.7 / 2 = 3.35 -> floor 3.3
    assert_eq!(twap.due_qty(1_000, d("0.1")), d("3.3"));
    // Slice 3 at t=2000: exact remaining 3.4
    assert_eq!(twap.due_qty(2_000, d("0.1")), d("3.4"));
    assert_eq!(twap.remaining(), d("10"));
    twap.record_fill(d("10"));
    assert!(twap.is_complete());
    assert_eq!(twap.remaining(), Decimal::ZERO);
}
