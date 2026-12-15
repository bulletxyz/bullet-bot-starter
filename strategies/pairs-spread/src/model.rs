//! The spread: a rolling window of hourly log prices of the two markets, the OLS hedge ratio
//! `beta` of `ln a` on `ln b`, the spread `ln a - beta ln b`, and its z-score. Pure, fixed point.

use std::collections::VecDeque;

use bb_strategy_sdk::Decimal;
use bb_strategy_support::sqrt_decimal;
use rust_decimal::MathematicalOps;

/// The window's fit: what a live pair of prices is scored against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fit {
    pub beta: Decimal,
    pub mean: Decimal,
    pub std_dev: Decimal,
}

impl Fit {
    /// The z-score of prices `a` and `b`; `None` for a price that is not positive or a flat window.
    #[must_use]
    pub fn z(&self, a: Decimal, b: Decimal) -> Option<Decimal> {
        if self.std_dev <= Decimal::ZERO {
            return None;
        }
        let spread = spread(a.checked_ln()?, b.checked_ln()?, self.beta)?;
        spread.checked_sub(self.mean)?.checked_div(self.std_dev)
    }
}

fn spread(la: Decimal, lb: Decimal, beta: Decimal) -> Option<Decimal> {
    la.checked_sub(beta.checked_mul(lb)?)
}

/// The last `len` hourly closes of both markets, as logs.
#[derive(Debug, Clone)]
pub struct Window {
    len: usize,
    logs: VecDeque<(Decimal, Decimal)>,
}

impl Window {
    #[must_use]
    pub fn new(len: usize) -> Self {
        Self { len: len.max(2), logs: VecDeque::new() }
    }

    #[must_use]
    pub fn bars(&self) -> usize {
        self.logs.len()
    }

    #[must_use]
    pub fn is_full(&self) -> bool {
        self.logs.len() >= self.len
    }

    /// One bar's closes; a price that is not positive is skipped.
    pub fn push(&mut self, a: Decimal, b: Decimal) {
        let (Some(la), Some(lb)) = (a.checked_ln(), b.checked_ln()) else { return };
        self.logs.push_back((la, lb));
        while self.logs.len() > self.len {
            self.logs.pop_front();
        }
    }

    /// The fit over a full window; `None` before, or when `b` did not move.
    #[must_use]
    pub fn fit(&self) -> Option<Fit> {
        if !self.is_full() {
            return None;
        }
        let n = Decimal::from(u64::try_from(self.logs.len()).ok()?);
        let mut sum_a = Decimal::ZERO;
        let mut sum_b = Decimal::ZERO;
        for (la, lb) in &self.logs {
            sum_a = sum_a.checked_add(*la)?;
            sum_b = sum_b.checked_add(*lb)?;
        }
        let (mean_a, mean_b) = (sum_a.checked_div(n)?, sum_b.checked_div(n)?);
        let mut cov = Decimal::ZERO;
        let mut var_b = Decimal::ZERO;
        for (la, lb) in &self.logs {
            let (da, db) = (la.checked_sub(mean_a)?, lb.checked_sub(mean_b)?);
            cov = cov.checked_add(da.checked_mul(db)?)?;
            var_b = var_b.checked_add(db.checked_mul(db)?)?;
        }
        if var_b <= Decimal::ZERO {
            return None;
        }
        let beta = cov.checked_div(var_b)?;
        let mut spreads = Vec::with_capacity(self.logs.len());
        for (la, lb) in &self.logs {
            spreads.push(spread(*la, *lb, beta)?);
        }
        let mut total = Decimal::ZERO;
        for s in &spreads {
            total = total.checked_add(*s)?;
        }
        let mean = total.checked_div(n)?;
        let mut var = Decimal::ZERO;
        for s in &spreads {
            let d = s.checked_sub(mean)?;
            var = var.checked_add(d.checked_mul(d)?)?;
        }
        let std_dev = sqrt_decimal(var.checked_div(n)?)?;
        Some(Fit { beta, mean, std_dev })
    }
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
