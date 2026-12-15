use bb_strategy_sdk::testing::{book, d, market};

use super::*;

#[test]
fn sizes_dollars_down_to_the_lot() {
    assert_eq!(size_for_usd(d("100"), d("30000"), Some(d("0.001"))), Some(d("0.003")));
    assert_eq!(size_for_usd(d("100"), d("3"), None), Some(d("33.333333")));
    assert_eq!(size_for_usd(d("1"), d("30000"), Some(d("0.001"))), None, "under one lot");
    assert_eq!(size_for_usd(d("0"), d("3"), None), None);
    assert_eq!(size_for_usd(d("10"), d("0"), None), None);
}

#[test]
fn a_price_stays_marketable_on_the_tick() {
    assert_eq!(round_price(d("100.013"), Side::Buy, Some(d("0.01"))), Some(d("100.02")));
    assert_eq!(round_price(d("100.013"), Side::Sell, Some(d("0.01"))), Some(d("100.01")));
    assert_eq!(round_price(d("0"), Side::Sell, None), None);
}

#[test]
fn an_ioc_crosses_the_touch_and_widens_on_retry_within_the_cap() {
    let mut m = market("ETH-USD", "99", "101");
    m.facts.tick_size = Some(d("0.01"));
    let first = ioc(&m, Side::Buy, d("1"), d("10"), 0, false, "1".into()).unwrap();
    assert_eq!(first.price, d("101.11"), "101 x 1.001, up to the tick");
    assert_eq!(first.order_type, OrderType::Market);
    let third = ioc(&m, Side::Buy, d("1"), d("10"), 2, false, "2".into()).unwrap();
    assert_eq!(third.price, d("101.31"));
    // However wide, never past 200 bps of the mid (100).
    let wide = ioc(&m, Side::Buy, d("1"), d("100"), 9, false, "3".into()).unwrap();
    assert_eq!(wide.price, d("102"));
    let sell = ioc(&m, Side::Sell, d("1"), d("100"), 9, true, "4".into()).unwrap();
    assert_eq!(sell.price, d("98"));
    assert!(sell.reduce_only);
}

#[test]
fn no_ioc_without_a_two_sided_book_or_quantity() {
    let mut m = market("ETH-USD", "99", "101");
    assert!(ioc(&m, Side::Buy, d("0"), d("10"), 0, false, "1".into()).is_none());
    m.book = Some(std::sync::Arc::new(book("101", "99", "1")));
    assert!(ioc(&m, Side::Buy, d("1"), d("10"), 0, false, "1".into()).is_none(), "crossed");
}

#[test]
fn a_close_takes_the_whole_position_reduce_only() {
    let mut m = market("ETH-USD", "99", "101");
    assert!(close(&m, d("10"), 0, "1".into()).is_none(), "flat");
    m.position = d("-2.5");
    let order = close(&m, d("10"), 0, "1".into()).unwrap();
    assert_eq!((order.side, order.quantity, order.reduce_only), (Side::Buy, d("2.5"), true));
    assert_eq!(spread_bps(m.book().unwrap()), Some(d("200")));
    assert_eq!(mid(&m), Some(d("100")));
}
