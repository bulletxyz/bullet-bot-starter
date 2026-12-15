//! Helpers the built-in strategies and the plugins share, over the SDK's types: the bot (bb-core
//! re-exports them) and a plugin decide with the same code.
//!
//! - [`client_id`]: the bot's own client ids. A component has no clock, so it seeds from the view's `now_ms`
//!   ([`ClientIdIssuer::own`]); `session_seeded` is seeded from the wall clock natively and from 0 on `wasm32`.
//! - [`ioc`]: the two-sided mid and the IOC price cap, and the close's attempts and slippage cap.
//! - [`close_price`]: what a close is priced off.
//! - [`funding`]: a taker's walk through a book and the trailing median of settled funding.
//! - [`inventory`]: the inventory and realized P&L tracker fills are recorded into.
//! - [`floor_to_step`], [`round_to_tick`], [`sqrt_decimal`]: lot/tick rounding and fixed-point sqrt.
//! - [`indicators`]: pure `Sma`, `Ema`, `Rsi`, `Atr`, `Bollinger`, `Donchian`, `RollingZScore`, `CandleResampler`.
//! - [`execution`]: `OrderSlot`, `QuotePair`, `TrailingStop`, and `TwapSchedule`.
//! - [`plugin`]: a built-in run as a plugin (`Plugin<S>`), within what the `bb:strategy` world carries.
//! - [`leg`]: one market a taker plugin trades with IOCs: one in flight, a dollar cap, closes retried.
//! - [`taker`]: a marketable IOC on a `MarketView` (sized in USD, capped, on tick) for taker plugins.
//! - [`side_word`]: a side as the bot words it; [`clip`]: a report text within the bot's limit.
//! - [`report`]: a typed report's fields within a plugin host's limits ([`flat_fields`],
//!   checked by [`within_host_limits`]).

pub mod client_id;
pub mod close_price;
pub mod execution;
pub mod funding;
pub mod indicators;
pub mod inventory;
pub mod ioc;
pub mod leg;
pub mod plugin;
pub mod report;
pub mod taker;

use bb_strategy_sdk::{Decimal, MAX_FIELD_TEXT, MAX_HEADLINE, OrderBook, Side};

pub use client_id::{ClientIdIssuer, is_own};
pub use close_price::{close_reference, touch};
pub use execution::{
    DEFAULT_LIST_LAG_MS, OrderSlot, OrderSlotState, QuotePair, TrailingStop, TwapSchedule,
};
pub use funding::{trailing_median, walk_slip_bps};
pub use indicators::{
    Atr, Bollinger, BollingerBands, CandleResampler, Donchian, DonchianChannel, Ema, RollingZScore,
    Rsi, Sma,
};
pub use inventory::InventoryTracker;
pub use report::{flat_fields, within_host_limits};

/// The most characters a bot takes in a report's headline or one text field: past it the plugin faults.
pub const MAX_REPORT_TEXT: usize = MAX_FIELD_TEXT;
const _: () = assert!(MAX_HEADLINE == MAX_FIELD_TEXT);

/// `text` cut to at most `max` characters, ending in `…` when cut: a report must never fault for
/// quoting a long refusal.
#[must_use]
pub fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[must_use]
#[expect(
    clippy::arithmetic_side_effects,
    reason = "a size over a positive lot step, far below 7.9e28"
)]
pub fn floor_to_step(qty: Decimal, step: Decimal) -> Decimal {
    if step <= Decimal::ZERO || qty <= Decimal::ZERO {
        return Decimal::ZERO;
    }
    (qty / step).floor() * step
}

/// Round `price` to a passive multiple of `tick`: down for `Side::Buy`, up for `Side::Sell`.
/// Returns `price` unchanged if `tick <= 0` or the rounded product overflows.
#[must_use]
pub fn round_to_tick(price: Decimal, tick: Decimal, side: Side) -> Decimal {
    if tick <= Decimal::ZERO || price <= Decimal::ZERO {
        return price;
    }
    let Some(steps) = price.checked_div(tick) else {
        return price;
    };
    let rounded = match side {
        Side::Buy => steps.floor(),
        Side::Sell => steps.ceil(),
    };
    rounded.checked_mul(tick).unwrap_or(price)
}

/// Fixed-point square root via Newton-Raphson over [`Decimal`].
/// Returns `None` for negative inputs and `Some(Decimal::ZERO)` for zero.
#[must_use]
pub fn sqrt_decimal(x: Decimal) -> Option<Decimal> {
    const HUNDRED: Decimal = Decimal::from_parts(100, 0, 0, false, 0);
    const TEN: Decimal = Decimal::TEN;
    const FIVE: Decimal = Decimal::from_parts(5, 0, 0, false, 0);
    const EPSILON: Decimal = Decimal::from_parts(1, 0, 0, false, 24);

    if x < Decimal::ZERO {
        return None;
    }
    if x.is_zero() {
        return Some(Decimal::ZERO);
    }

    let mut scaled = x;
    let mut scale = Decimal::ONE;
    for _ in 0..32 {
        if scaled < HUNDRED {
            break;
        }
        scaled = scaled.checked_div(HUNDRED)?;
        scale = scale.checked_mul(TEN)?;
    }
    for _ in 0..32 {
        if scaled >= Decimal::ONE {
            break;
        }
        let Some(next_scaled) = scaled.checked_mul(HUNDRED) else {
            break;
        };
        let Some(next_scale) = scale.checked_div(TEN) else {
            break;
        };
        if next_scale.is_zero() {
            break;
        }
        scaled = next_scaled;
        scale = next_scale;
    }

    let mut g = FIVE.checked_mul(scale).filter(|v| !v.is_zero()).unwrap_or(Decimal::ONE);
    for _ in 0..32 {
        let q = x.checked_div(g)?;
        let next = g.checked_add(q)?.checked_div(Decimal::TWO)?;
        if next == g {
            return Some(next);
        }
        if let Some(diff) = next.checked_sub(g)
            && diff.abs() <= EPSILON
        {
            return Some(next);
        }
        g = next;
    }
    Some(g)
}

/// A side as bb-core's `Display` writes it: `buy` or `sell`.
#[must_use]
pub fn side_word(side: Side) -> &'static str {
    match side {
        Side::Buy => "buy",
        Side::Sell => "sell",
    }
}

/// Kept so plugins that import it still build; the SDK's book has it now.
#[deprecated(note = "use the inherent `OrderBook::would_cross`")]
pub trait BookExt {
    fn would_cross(&self, side: Side, price: Decimal) -> bool;
}

#[expect(deprecated, reason = "the deprecated shim's own impl")]
impl BookExt for OrderBook {
    fn would_cross(&self, side: Side, price: Decimal) -> bool {
        OrderBook::would_cross(self, side, price)
    }
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
