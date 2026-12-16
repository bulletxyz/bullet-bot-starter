#![expect(clippy::arithmetic_side_effects, reason = "test arithmetic")]

use bb_strategy_sdk::testing::d;

use super::*;

/// `b` wanders; `a` is `b` squared (beta 2 in logs) times a small wobble.
fn window(len: usize) -> Window {
    let mut w = Window::new(len);
    for i in 0..len {
        let b = Decimal::from(100 + (i % 7) * 3);
        let wobble = if i % 2 == 0 { d("1.001") } else { d("0.999") };
        w.push(b * b * wobble, b);
    }
    w
}

#[test]
fn the_hedge_ratio_is_the_slope_of_the_logs() {
    let fit = window(40).fit().unwrap();
    assert!((fit.beta - d("2")).abs() < d("0.05"), "{fit:?}");
    assert!(fit.std_dev > Decimal::ZERO);
}

#[test]
fn a_wide_spread_scores_far_from_zero_and_a_fair_one_near_it() {
    let fit = window(40).fit().unwrap();
    let b = d("110");
    let fair = fit.z(b * b, b).unwrap();
    assert!(fair.abs() < d("1"), "{fair}");
    assert!(fit.z(b * b * d("1.01"), b).unwrap() > d("3"));
    assert!(fit.z(b * b * d("0.99"), b).unwrap() < d("-3"));
    assert!(fit.z(Decimal::ZERO, b).is_none());
}

#[test]
fn no_fit_before_the_window_fills_or_when_b_stands_still() {
    assert_eq!(window(40).bars(), 40);
    let mut short = Window::new(40);
    short.push(d("1"), d("2"));
    assert!(short.fit().is_none());
    let mut flat = Window::new(3);
    for a in ["1", "2", "3"] {
        flat.push(d(a), d("5"));
    }
    assert!(flat.fit().is_none());
}
