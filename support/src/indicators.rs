//! Pure fixed-point technical indicators and candle resamplers over [`Decimal`] and [`Candle`].
//! Zero floating-point dependencies and zero panicking arithmetic.

use std::collections::VecDeque;

use bb_strategy_sdk::{Candle, CandleInterval};
use rust_decimal::Decimal;

use crate::sqrt_decimal;

const HUNDRED: Decimal = Decimal::from_parts(100, 0, 0, false, 0);
const FIFTY: Decimal = Decimal::from_parts(50, 0, 0, false, 0);

fn checked_sum(iter: impl Iterator<Item = Decimal>) -> Option<Decimal> {
    let mut acc = Decimal::ZERO;
    for v in iter {
        acc = acc.checked_add(v)?;
    }
    Some(acc)
}

fn decimal_period(n: usize) -> Decimal {
    Decimal::from(u64::try_from(n.max(1)).unwrap_or(u64::MAX))
}

/// Simple Moving Average over the last `period` values.
#[derive(Debug, Clone)]
pub struct Sma {
    period: usize,
    window: VecDeque<Decimal>,
    last: Option<Decimal>,
}

impl Sma {
    #[must_use]
    pub fn new(period: usize) -> Self {
        let period = period.max(1);
        Self { period, window: VecDeque::with_capacity(period), last: None }
    }

    pub fn push(&mut self, value: Decimal) -> Option<Decimal> {
        if self.window.len() == self.period {
            self.window.pop_front();
        }
        self.window.push_back(value);
        if self.window.len() == self.period {
            self.last = checked_sum(self.window.iter().copied())
                .and_then(|s| s.checked_div(decimal_period(self.period)));
        }
        self.last
    }

    #[must_use]
    pub fn value(&self) -> Option<Decimal> {
        self.last
    }

    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.last.is_some()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.window.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.window.is_empty()
    }

    #[must_use]
    pub fn period(&self) -> usize {
        self.period
    }
}

/// Exponential Moving Average seeded by the initial `period`-bar SMA.
#[derive(Debug, Clone)]
pub struct Ema {
    period: usize,
    alpha: Option<Decimal>,
    one_minus_alpha: Option<Decimal>,
    seed: Sma,
    last: Option<Decimal>,
}

impl Ema {
    #[must_use]
    pub fn new(period: usize) -> Self {
        let period = period.max(1);
        let denom = decimal_period(period).checked_add(Decimal::ONE);
        let alpha = denom.and_then(|d| Decimal::TWO.checked_div(d));
        let one_minus_alpha = alpha.and_then(|a| Decimal::ONE.checked_sub(a));
        Self { period, alpha, one_minus_alpha, seed: Sma::new(period), last: None }
    }

    pub fn push(&mut self, value: Decimal) -> Option<Decimal> {
        let Some(prev) = self.last else {
            self.last = self.seed.push(value);
            return self.last;
        };
        let (Some(a), Some(oma)) = (self.alpha, self.one_minus_alpha) else {
            return self.last;
        };
        if let Some(next) =
            value.checked_mul(a).and_then(|v| prev.checked_mul(oma).and_then(|p| v.checked_add(p)))
        {
            self.last = Some(next);
        }
        self.last
    }

    #[must_use]
    pub fn value(&self) -> Option<Decimal> {
        self.last
    }

    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.last.is_some()
    }

    #[must_use]
    pub fn period(&self) -> usize {
        self.period
    }
}

/// Wilder Relative Strength Index (0..=100).
#[derive(Debug, Clone)]
pub struct Rsi {
    period: usize,
    prev: Option<Decimal>,
    gains: Decimal,
    losses: Decimal,
    seed_count: usize,
    avg_gain: Option<Decimal>,
    avg_loss: Option<Decimal>,
    last: Option<Decimal>,
}

impl Rsi {
    #[must_use]
    pub fn new(period: usize) -> Self {
        Self {
            period: period.max(1),
            prev: None,
            gains: Decimal::ZERO,
            losses: Decimal::ZERO,
            seed_count: 0,
            avg_gain: None,
            avg_loss: None,
            last: None,
        }
    }

    pub fn push(&mut self, value: Decimal) -> Option<Decimal> {
        let Some(prev) = self.prev else {
            self.prev = Some(value);
            return None;
        };
        self.prev = Some(value);
        let delta = value.checked_sub(prev)?;
        let (gain, loss) = if delta >= Decimal::ZERO {
            (delta, Decimal::ZERO)
        } else {
            (Decimal::ZERO, Decimal::ZERO.checked_sub(delta)?)
        };

        let p = decimal_period(self.period);
        if let (Some(ag), Some(al)) = (self.avg_gain, self.avg_loss) {
            let p_minus_1 = p.checked_sub(Decimal::ONE)?;
            let next_avg_gain = ag.checked_mul(p_minus_1)?.checked_add(gain)?.checked_div(p)?;
            let next_avg_loss = al.checked_mul(p_minus_1)?.checked_add(loss)?.checked_div(p)?;
            self.avg_gain = Some(next_avg_gain);
            self.avg_loss = Some(next_avg_loss);
            self.last = Self::compute(next_avg_gain, next_avg_loss);
            return self.last;
        }

        self.gains = self.gains.checked_add(gain)?;
        self.losses = self.losses.checked_add(loss)?;
        self.seed_count = self.seed_count.saturating_add(1);
        if self.seed_count == self.period {
            let ag = self.gains.checked_div(p)?;
            let al = self.losses.checked_div(p)?;
            self.avg_gain = Some(ag);
            self.avg_loss = Some(al);
            self.last = Self::compute(ag, al);
        }
        self.last
    }

    fn compute(avg_gain: Decimal, avg_loss: Decimal) -> Option<Decimal> {
        if avg_loss.is_zero() {
            return Some(if avg_gain.is_zero() { FIFTY } else { HUNDRED });
        }
        let rs = avg_gain.checked_div(avg_loss)?;
        let denom = Decimal::ONE.checked_add(rs)?;
        HUNDRED.checked_sub(HUNDRED.checked_div(denom)?)
    }

    #[must_use]
    pub fn value(&self) -> Option<Decimal> {
        self.last
    }

    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.last.is_some()
    }

    #[must_use]
    pub fn period(&self) -> usize {
        self.period
    }
}

/// Wilder Average True Range.
#[derive(Debug, Clone)]
pub struct Atr {
    period: usize,
    prev_close: Option<Decimal>,
    seed_sum: Decimal,
    seed_count: usize,
    last: Option<Decimal>,
}

impl Atr {
    #[must_use]
    pub fn new(period: usize) -> Self {
        Self {
            period: period.max(1),
            prev_close: None,
            seed_sum: Decimal::ZERO,
            seed_count: 0,
            last: None,
        }
    }

    pub fn push_hlc(&mut self, high: Decimal, low: Decimal, close: Decimal) -> Option<Decimal> {
        let hl = high.checked_sub(low)?.abs();
        let tr = match self.prev_close {
            Some(pc) => {
                let hc = high.checked_sub(pc)?.abs();
                let lc = low.checked_sub(pc)?.abs();
                hl.max(hc).max(lc)
            }
            None => hl,
        };
        self.prev_close = Some(close);

        let p = decimal_period(self.period);
        if let Some(prev_atr) = self.last {
            let p_minus_1 = p.checked_sub(Decimal::ONE)?;
            let next = prev_atr.checked_mul(p_minus_1)?.checked_add(tr)?.checked_div(p)?;
            self.last = Some(next);
            return self.last;
        }

        self.seed_sum = self.seed_sum.checked_add(tr)?;
        self.seed_count = self.seed_count.saturating_add(1);
        if self.seed_count == self.period {
            self.last = self.seed_sum.checked_div(p);
        }
        self.last
    }

    pub fn push_candle(&mut self, candle: &Candle) -> Option<Decimal> {
        self.push_hlc(candle.high, candle.low, candle.close)
    }

    #[must_use]
    pub fn value(&self) -> Option<Decimal> {
        self.last
    }

    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.last.is_some()
    }

    #[must_use]
    pub fn period(&self) -> usize {
        self.period
    }
}

/// Upper, mid, lower bands and standard deviation emitted by [`Bollinger`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BollingerBands {
    pub mid: Decimal,
    pub upper: Decimal,
    pub lower: Decimal,
    pub std_dev: Decimal,
}

fn rolling_mean_std(window: &VecDeque<Decimal>) -> Option<(Decimal, Decimal)> {
    let len = decimal_period(window.len());
    let mean = checked_sum(window.iter().copied())?.checked_div(len)?;
    let mut var_sum = Decimal::ZERO;
    for &x in window {
        let diff = x.checked_sub(mean)?;
        var_sum = var_sum.checked_add(diff.checked_mul(diff)?)?;
    }
    let variance = var_sum.checked_div(len)?;
    let std_dev = sqrt_decimal(variance)?;
    Some((mean, std_dev))
}

/// Rolling Bollinger Bands (`mid +/- num_std * std_dev`).
#[derive(Debug, Clone)]
pub struct Bollinger {
    period: usize,
    num_std: Decimal,
    window: VecDeque<Decimal>,
    last: Option<BollingerBands>,
}

impl Bollinger {
    #[must_use]
    pub fn new(period: usize, num_std: Decimal) -> Self {
        let period = period.max(1);
        Self { period, num_std, window: VecDeque::with_capacity(period), last: None }
    }

    pub fn push(&mut self, value: Decimal) -> Option<BollingerBands> {
        if self.window.len() == self.period {
            self.window.pop_front();
        }
        self.window.push_back(value);
        if self.window.len() == self.period {
            self.last = rolling_mean_std(&self.window).and_then(|(mid, std_dev)| {
                let offset = self.num_std.checked_mul(std_dev)?;
                Some(BollingerBands {
                    mid,
                    upper: mid.checked_add(offset)?,
                    lower: mid.checked_sub(offset)?,
                    std_dev,
                })
            });
        }
        self.last
    }

    #[must_use]
    pub fn value(&self) -> Option<BollingerBands> {
        self.last
    }

    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.last.is_some()
    }

    #[must_use]
    pub fn period(&self) -> usize {
        self.period
    }
}

/// High, low and midpoint emitted by [`Donchian`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DonchianChannel {
    pub high: Decimal,
    pub low: Decimal,
    pub mid: Decimal,
}

/// Rolling Donchian Channel over the last `period` high/low pairs.
#[derive(Debug, Clone)]
pub struct Donchian {
    period: usize,
    window: VecDeque<(Decimal, Decimal)>,
    last: Option<DonchianChannel>,
}

impl Donchian {
    #[must_use]
    pub fn new(period: usize) -> Self {
        let period = period.max(1);
        Self { period, window: VecDeque::with_capacity(period), last: None }
    }

    pub fn push_hl(&mut self, high: Decimal, low: Decimal) -> Option<DonchianChannel> {
        if self.window.len() == self.period {
            self.window.pop_front();
        }
        self.window.push_back((high, low));
        if self.window.len() == self.period {
            let mut max_h = high;
            let mut min_l = low;
            for &(h, l) in &self.window {
                if h > max_h {
                    max_h = h;
                }
                if l < min_l {
                    min_l = l;
                }
            }
            let mid = max_h.checked_add(min_l).and_then(|s| s.checked_div(Decimal::TWO));
            self.last = mid.map(|m| DonchianChannel { high: max_h, low: min_l, mid: m });
        }
        self.last
    }

    pub fn push_candle(&mut self, candle: &Candle) -> Option<DonchianChannel> {
        self.push_hl(candle.high, candle.low)
    }

    #[must_use]
    pub fn value(&self) -> Option<DonchianChannel> {
        self.last
    }

    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.last.is_some()
    }

    #[must_use]
    pub fn period(&self) -> usize {
        self.period
    }
}

/// Rolling Z-score `(value - mean) / std_dev` over a window of `period` observations.
#[derive(Debug, Clone)]
pub struct RollingZScore {
    period: usize,
    window: VecDeque<Decimal>,
    mean: Option<Decimal>,
    std_dev: Option<Decimal>,
    z_score: Option<Decimal>,
}

impl RollingZScore {
    #[must_use]
    pub fn new(period: usize) -> Self {
        let period = period.max(1);
        Self {
            period,
            window: VecDeque::with_capacity(period),
            mean: None,
            std_dev: None,
            z_score: None,
        }
    }

    pub fn push(&mut self, value: Decimal) -> Option<Decimal> {
        if self.window.len() == self.period {
            self.window.pop_front();
        }
        self.window.push_back(value);
        if self.window.len() == self.period {
            let (mean, std_dev) = rolling_mean_std(&self.window)?;
            self.mean = Some(mean);
            self.std_dev = Some(std_dev);
            self.z_score = if std_dev.is_zero() {
                Some(Decimal::ZERO)
            } else {
                value.checked_sub(mean)?.checked_div(std_dev)
            };
        }
        self.z_score
    }

    #[must_use]
    pub fn mean(&self) -> Option<Decimal> {
        self.mean
    }

    #[must_use]
    pub fn std_dev(&self) -> Option<Decimal> {
        self.std_dev
    }

    #[must_use]
    pub fn z_score(&self) -> Option<Decimal> {
        self.z_score
    }

    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.z_score.is_some()
    }

    #[must_use]
    pub fn period(&self) -> usize {
        self.period
    }
}

/// Aggregates ticks or shorter candles into higher-timeframe [`Candle`] bars.
/// Emits a closed [`Candle`] whenever time advances into a newer bucket.
#[derive(Debug, Clone)]
pub struct CandleResampler {
    interval: CandleInterval,
    active: Option<Candle>,
}

impl CandleResampler {
    #[must_use]
    pub fn new(interval: CandleInterval) -> Self {
        Self { interval, active: None }
    }

    pub fn push_tick(&mut self, ts_ms: u64, price: Decimal, volume: Decimal) -> Option<Candle> {
        let bucket = self.interval.open_of(ts_ms);
        let Some(cur) = self.active.as_mut() else {
            self.active = Some(Candle {
                open_ms: bucket,
                open: price,
                high: price,
                low: price,
                close: price,
                volume,
            });
            return None;
        };
        if bucket < cur.open_ms {
            return None;
        }
        if bucket == cur.open_ms {
            if price > cur.high {
                cur.high = price;
            }
            if price < cur.low {
                cur.low = price;
            }
            cur.close = price;
            cur.volume = cur.volume.saturating_add(volume);
            return None;
        }
        let closed = *cur;
        *cur =
            Candle { open_ms: bucket, open: price, high: price, low: price, close: price, volume };
        Some(closed)
    }

    pub fn push_candle(&mut self, candle: &Candle) -> Option<Candle> {
        let bucket = self.interval.open_of(candle.open_ms);
        let Some(cur) = self.active.as_mut() else {
            self.active = Some(Candle { open_ms: bucket, ..*candle });
            return None;
        };
        if bucket < cur.open_ms {
            return None;
        }
        if bucket == cur.open_ms {
            if candle.high > cur.high {
                cur.high = candle.high;
            }
            if candle.low < cur.low {
                cur.low = candle.low;
            }
            cur.close = candle.close;
            cur.volume = cur.volume.saturating_add(candle.volume);
            return None;
        }
        let closed = *cur;
        *cur = Candle { open_ms: bucket, ..*candle };
        Some(closed)
    }

    #[must_use]
    pub fn current(&self) -> Option<&Candle> {
        self.active.as_ref()
    }

    #[must_use]
    pub fn interval(&self) -> CandleInterval {
        self.interval
    }
}

#[cfg(test)]
#[path = "indicators_tests.rs"]
mod tests;
