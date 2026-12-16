//! The report's fields stay within what a plugin host takes, however long the ladder; its JSON
//! still lists every quote.

#![expect(clippy::arithmetic_side_effects, reason = "test prices and ids")]

use bb_strategy_sdk::{FieldValue, Side, StrategyReport};
use rust_decimal::Decimal;

use super::{AvellanedaStoikovReport, QuoteReport};

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// Every field and the headline within the host's limits.
pub fn assert_within_host_limits(report: &dyn StrategyReport) {
    bb_strategy_support::within_host_limits(report).unwrap();
}

/// A ladder of `levels` per side around 45 000, with ids as long as the venue's.
fn ladder(levels: usize) -> AvellanedaStoikovReport {
    let slots = (0..levels)
        .flat_map(|level| {
            let n = u64::try_from(level).unwrap();
            let step = Decimal::from(n);
            [(Side::Buy, d("44990.5") - step), (Side::Sell, d("45009.5") + step)].map(
                |(side, price)| QuoteReport {
                    side,
                    level,
                    price,
                    size: d("0.0005"),
                    client_id: Some(format!("1797174000000{level:06}")),
                    order_id: Some((9_223_372_036_854_775_000_u64 + n).to_string()),
                    placed_at_ms: Some(1_797_174_000_000),
                },
            )
        })
        .collect();
    AvellanedaStoikovReport { slots, sigma: Some(0.000_123_456_789), vol_samples: 600 }
}

#[test]
fn a_long_ladder_is_summarised_within_the_hosts_limits() {
    for levels in [0, 1, 3, 10, 50] {
        assert_within_host_limits(&ladder(levels));
    }
}

#[test]
fn the_fields_count_the_ladder_and_name_its_inner_prices() {
    let fields = ladder(3).fields();
    let number = |name: &str| {
        fields.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("no {name}")).value.clone()
    };
    assert_eq!(number("bids"), FieldValue::Number(d("3")));
    assert_eq!(number("asks"), FieldValue::Number(d("3")));
    assert_eq!(number("bid_size"), FieldValue::Number(d("0.0015")));
    assert_eq!(number("best_bid"), FieldValue::Number(d("44990.5")));
    assert_eq!(number("best_ask"), FieldValue::Number(d("45009.5")));
    assert_eq!(number("vol_samples"), FieldValue::Number(d("600")));
    assert!(fields.iter().all(|f| f.name != "slots"));
}

#[test]
fn the_json_still_lists_every_quote() {
    let json = ladder(3).json();
    assert_eq!(json["slots"].as_array().map(Vec::len), Some(6));
}
