//! A typed report's fields within what a plugin host takes. The SDK's `fields_of` shows a nested
//! object or a list as its JSON text, which outgrows a field once a strategy holds a few markets or
//! levels; [`flat_fields`] names each nested value by its dotted path instead, counts a list, and
//! clips text, so a report never faults however much state it carries.

use bb_strategy_sdk::{
    Decimal, FieldValue, MAX_FIELD_NAME, MAX_FIELD_TEXT, MAX_FIELD_UNIT, MAX_HEADLINE,
    MAX_REPORT_FIELDS, ReportField, StrategyReport,
};
use serde::Serialize;
use serde_json::Value;

use crate::clip;

/// `report`'s fields: each number, text and flag at its dotted path (`pnl.total`), a list as its
/// length (`levels_count`), text clipped to `MAX_FIELD_TEXT`. Nulls are left out, and so is a
/// name past `MAX_FIELD_NAME`; at most `MAX_REPORT_FIELDS`, in order.
#[must_use]
pub fn flat_fields<T: Serialize>(report: &T) -> Vec<ReportField> {
    let mut out = Vec::new();
    if let Ok(Value::Object(map)) = serde_json::to_value(report) {
        for (name, value) in map {
            push(&mut out, name, value);
        }
    }
    out.truncate(MAX_REPORT_FIELDS);
    out
}

/// Whether a plugin host takes `report` as it is (its headline and fields within the limits), and
/// if not, the first limit it passes: for a plugin's tests.
///
/// # Errors
/// The headline or field past a limit, in words.
pub fn within_host_limits(report: &dyn StrategyReport) -> Result<(), String> {
    let headline = report.headline().chars().count();
    if headline > MAX_HEADLINE {
        return Err(format!("the headline is {headline} characters"));
    }
    let fields = report.fields();
    if fields.len() > MAX_REPORT_FIELDS {
        return Err(format!("{} fields", fields.len()));
    }
    for field in &fields {
        let name = field.name.chars().count();
        if name == 0 || name > MAX_FIELD_NAME {
            return Err(format!("field name {:?} is {name} characters", field.name));
        }
        if let FieldValue::Text(text) = &field.value
            && text.chars().count() > MAX_FIELD_TEXT
        {
            return Err(format!("{} is {} characters", field.name, text.chars().count()));
        }
        if field.unit.as_ref().is_some_and(|u| u.chars().count() > MAX_FIELD_UNIT) {
            return Err(format!("{}'s unit is too long", field.name));
        }
    }
    Ok(())
}

fn push(out: &mut Vec<ReportField>, name: String, value: Value) {
    if out.len() >= MAX_REPORT_FIELDS || name.chars().count() > MAX_FIELD_NAME {
        return;
    }
    let number = |text: &str| text.parse::<Decimal>().ok();
    match value {
        Value::Null => {}
        Value::Bool(b) => out.push(ReportField::flag(name, b)),
        Value::Number(n) => match number(&n.to_string()) {
            Some(d) => out.push(ReportField::number(name, d)),
            None => out.push(ReportField::text(name, clip(&n.to_string(), MAX_FIELD_TEXT))),
        },
        Value::String(s) => match number(&s) {
            Some(d) => out.push(ReportField::number(name, d)),
            None => out.push(ReportField::text(name, clip(&s, MAX_FIELD_TEXT))),
        },
        Value::Array(items) => {
            let name = format!("{name}_count");
            if name.chars().count() <= MAX_FIELD_NAME {
                out.push(ReportField::number(name, Decimal::from(items.len())));
            }
        }
        Value::Object(map) => {
            for (key, value) in map {
                push(out, format!("{name}.{key}"), value);
            }
        }
    }
}

#[cfg(test)]
#[path = "report_tests.rs"]
mod tests;
