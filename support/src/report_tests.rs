use bb_strategy_sdk::{
    FieldValue, MAX_FIELD_NAME, MAX_FIELD_TEXT, MAX_REPORT_FIELDS, ReportField, StrategyReport,
};
use serde_json::json;

use super::{flat_fields, within_host_limits};

fn find(fields: &[ReportField], name: &str) -> FieldValue {
    fields.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("no {name}")).value.clone()
}

#[test]
fn nested_values_are_named_by_path_lists_counted_and_text_clipped() {
    let fields = flat_fields(&json!({
        "paused": false,
        "range": "normal",
        "lower": "142.5",
        "levels": [{ "price": "1" }, { "price": "2" }, { "price": "3" }],
        "pnl": { "realized": "1.5", "total": "-2" },
        "history": "x".repeat(900),
        "stopped": null,
    }));
    assert_eq!(find(&fields, "paused"), FieldValue::Flag(false));
    assert_eq!(find(&fields, "range"), FieldValue::Text("normal".into()));
    assert_eq!(find(&fields, "lower"), FieldValue::Number("142.5".parse().unwrap()));
    assert_eq!(find(&fields, "levels_count"), FieldValue::Number(3.into()));
    assert_eq!(find(&fields, "pnl.total"), FieldValue::Number((-2).into()));
    let FieldValue::Text(history) = find(&fields, "history") else { panic!("text") };
    assert_eq!(history.chars().count(), MAX_FIELD_TEXT);
    assert!(fields.iter().all(|f| f.name != "stopped" && f.name != "levels"));
}

#[test]
fn a_report_with_many_markets_stays_within_the_field_count_and_name_length() {
    let markets: serde_json::Map<String, serde_json::Value> =
        (0..200).map(|i| (format!("SYM{i}-USD"), json!("0.0001"))).collect();
    let long_key = "k".repeat(MAX_FIELD_NAME + 1);
    let fields = flat_fields(&json!({ "signals": markets, long_key: 1 }));
    assert_eq!(fields.len(), MAX_REPORT_FIELDS);
    assert!(fields.iter().all(|f| f.name.chars().count() <= MAX_FIELD_NAME));
}

#[derive(Debug)]
struct Shows(Vec<ReportField>);

impl StrategyReport for Shows {
    fn headline(&self) -> String {
        "ok".into()
    }

    fn fields(&self) -> Vec<ReportField> {
        self.0.clone()
    }
}

#[test]
fn the_host_limits_refuse_a_long_text_and_take_a_short_one() {
    assert!(within_host_limits(&Shows(vec![ReportField::text("a", "x".repeat(200))])).is_ok());
    let long = within_host_limits(&Shows(vec![ReportField::text("a", "x".repeat(201))]));
    assert_eq!(long, Err("a is 201 characters".into()));
    assert!(within_host_limits(&Shows(vec![ReportField::flag("", true)])).is_err());
}
