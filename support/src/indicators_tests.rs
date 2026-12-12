use bb_strategy_sdk::{Candle, CandleInterval};
use rust_decimal::Decimal;

use super::*;

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

#[test]
fn sma_and_ema_warm_up_on_period_and_update() {
    let mut sma = Sma::new(3);
    assert_eq!(sma.push(d("10")), None);
    assert_eq!(sma.push(d("20")), None);
    assert!(!sma.is_ready());
    assert_eq!(sma.push(d("30")), Some(d("20")));
    assert!(sma.is_ready());
    assert_eq!(sma.push(d("40")), Some(d("30")));

    let mut ema = Ema::new(3);
    assert_eq!(ema.push(d("10")), None);
    assert_eq!(ema.push(d("20")), None);
    // First value is 3-bar SMA = 20.
    assert_eq!(ema.push(d("30")), Some(d("20")));
    // Next with alpha = 2/(3+1) = 0.5: 0.5*30 + 0.5*20 = 25.
    assert_eq!(ema.push(d("30")), Some(d("25")));
}

#[test]
fn rsi_tracks_extreme_up_down_and_mixed_moves() {
    let mut up = Rsi::new(3);
    for p in ["10", "11", "12", "13"] {
        up.push(d(p));
    }
    assert_eq!(up.value(), Some(d("100")));

    let mut flat = Rsi::new(2);
    for p in ["50", "50", "50"] {
        flat.push(d(p));
    }
    assert_eq!(flat.value(), Some(d("50")));

    let mut down = Rsi::new(3);
    for p in ["20", "19", "18", "17"] {
        down.push(d(p));
    }
    assert_eq!(down.value(), Some(d("0")));
}

#[test]
fn atr_computes_true_range_and_smooths() {
    let mut atr = Atr::new(2);
    // Bar 1: H=12 L=10 C=11 => TR=2
    assert_eq!(atr.push_hlc(d("12"), d("10"), d("11")), None);
    // Bar 2: H=15 L=13 C=14 (prev_close=11) => max(2, 4, 2) = 4; avg = 3
    assert_eq!(atr.push_hlc(d("15"), d("13"), d("14")), Some(d("3")));
    // Bar 3: H=14 L=12 C=13 (prev_close=14) => TR=2; next = (3*1 + 2)/2 = 2.5
    assert_eq!(atr.push_hlc(d("14"), d("12"), d("13")), Some(d("2.5")));
}

#[test]
fn bollinger_donchian_and_zscore_work_together() {
    let mut bb = Bollinger::new(4, d("2"));
    // Sample [2, 4, 4, 4, 5, 5, 7, 9] -> last 4 = [5, 5, 7, 9] -> mean 6.5?
    // Wait: [10, 10, 10, 10] => mid=10, std=0; [2, 4, 6, 8] => mean=5, var=(9+1+1+9)/4=5
    for v in ["8", "10", "12"] {
        assert_eq!(bb.push(d(v)), None);
    }
    // Symmetric set with exact integer sqrt: [10, 12, 10, 8] -> mean 10, diff^2 sum = 0+4+0+4=8, var=2 -> skip;
    // try [8, 12, 8, 12]: mean 10, diff^2 sum = 16, var = 4, std = 2!
    let mut bb2 = Bollinger::new(4, d("2"));
    assert_eq!(bb2.push(d("8")), None);
    assert_eq!(bb2.push(d("12")), None);
    assert_eq!(bb2.push(d("8")), None);
    let bands = bb2.push(d("12")).unwrap();
    assert_eq!(bands.mid, d("10"));
    assert_eq!(bands.std_dev, d("2"));
    assert_eq!(bands.upper, d("14"));
    assert_eq!(bands.lower, d("6"));

    let mut dc = Donchian::new(2);
    assert_eq!(dc.push_hl(d("105"), d("95")), None);
    let ch = dc.push_hl(d("110"), d("100")).unwrap();
    assert_eq!(ch.high, d("110"));
    assert_eq!(ch.low, d("95"));
    assert_eq!(ch.mid, d("102.5"));

    let mut z = RollingZScore::new(4);
    for v in ["8", "12", "8"] {
        assert_eq!(z.push(d(v)), None);
    }
    // Last pushed = 12, mean = 10, std = 2 => z = +1.0
    assert_eq!(z.push(d("12")), Some(d("1")));
    assert_eq!(z.mean(), Some(d("10")));
    assert_eq!(z.std_dev(), Some(d("2")));
    assert_eq!(z.z_score(), Some(d("1")));
}

#[test]
fn candle_resampler_aggregates_ticks_and_candles_into_buckets() {
    let mut r = CandleResampler::new(CandleInterval::M5);
    let b0 = CandleInterval::M5.ms();
    assert_eq!(r.push_tick(b0 + 1_000, d("100"), d("1")), None);
    assert_eq!(r.push_tick(b0 + 60_000, d("105"), d("2")), None);
    assert_eq!(r.push_tick(b0 + 120_000, d("98"), d("3")), None);
    // Out-of-order earlier tick is ignored.
    assert_eq!(r.push_tick(b0 - 10_000, d("1"), d("10")), None);

    let closed = r.push_tick(b0 + CandleInterval::M5.ms() + 500, d("102"), d("1")).unwrap();
    assert_eq!(closed.open_ms, b0);
    assert_eq!(closed.open, d("100"));
    assert_eq!(closed.high, d("105"));
    assert_eq!(closed.low, d("98"));
    assert_eq!(closed.close, d("98"));
    assert_eq!(closed.volume, d("6"));

    let mut h1 = CandleResampler::new(CandleInterval::H1);
    let h0 = CandleInterval::H1.ms();
    let c1 = Candle {
        open_ms: h0,
        open: d("10"),
        high: d("12"),
        low: d("9"),
        close: d("11"),
        volume: d("5"),
    };
    let c2 = Candle {
        open_ms: h0 + CandleInterval::M15.ms(),
        open: d("11"),
        high: d("14"),
        low: d("10"),
        close: d("13"),
        volume: d("7"),
    };
    let c3 = Candle {
        open_ms: h0 + CandleInterval::H1.ms(),
        open: d("13"),
        high: d("15"),
        low: d("12"),
        close: d("14"),
        volume: d("2"),
    };
    assert_eq!(h1.push_candle(&c1), None);
    assert_eq!(h1.push_candle(&c2), None);
    let closed_h1 = h1.push_candle(&c3).unwrap();
    assert_eq!(closed_h1.open_ms, h0);
    assert_eq!(closed_h1.open, d("10"));
    assert_eq!(closed_h1.high, d("14"));
    assert_eq!(closed_h1.low, d("9"));
    assert_eq!(closed_h1.close, d("13"));
    assert_eq!(closed_h1.volume, d("12"));
}
