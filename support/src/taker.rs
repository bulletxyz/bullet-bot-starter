//! A marketable IOC on one market, for taker plugins: sized from dollars down to the lot, priced at
//! the touch crossed by a slippage allowance that widens with each retry, never past
//! [`MAX_IOC_BPS_FROM_MID`] of the two-sided mid, and on the market's tick. Pure.

use bb_strategy_sdk::{
    Decimal, MarketView, NewOrder, OrderBook, OrderType, RoundingStrategy, Side,
};

use crate::ioc::{MAX_IOC_BPS_FROM_MID, capped_ioc_price, two_sided_mid};

/// The most a retry multiplies the slippage allowance by.
pub const MAX_RETRY_WIDEN: u32 = 10;

/// `usd` worth at `price`, floored to `step` (to 6 decimals without one); `None` when that is nothing.
#[must_use]
pub fn size_for_usd(usd: Decimal, price: Decimal, step: Option<Decimal>) -> Option<Decimal> {
    if usd <= Decimal::ZERO || price <= Decimal::ZERO {
        return None;
    }
    let raw = usd.checked_div(price)?;
    let qty = match step.filter(|s| *s > Decimal::ZERO) {
        Some(step) => raw.checked_div(step)?.floor().checked_mul(step)?,
        None => raw.round_dp_with_strategy(6, RoundingStrategy::ToZero),
    };
    let qty = qty.normalize();
    (qty > Decimal::ZERO).then_some(qty)
}

/// `raw` on the tick, still marketable: a buy rounds up, a sell down. `None` when not positive.
#[must_use]
pub fn round_price(raw: Decimal, side: Side, tick: Option<Decimal>) -> Option<Decimal> {
    let price = match tick.filter(|t| *t > Decimal::ZERO) {
        Some(t) => {
            let steps = raw.checked_div(t)?;
            let steps = if side == Side::Buy { steps.ceil() } else { steps.floor() };
            steps.checked_mul(t)?
        }
        None => raw,
    };
    (price > Decimal::ZERO).then_some(price.normalize())
}

/// A marketable IOC for `quantity` on `side` in `market`: the touch crossed by `slippage_bps`
/// times `attempt + 1` (at most [`MAX_RETRY_WIDEN`]), capped. `None` without a live two-sided book.
#[must_use]
pub fn ioc(
    market: &MarketView,
    side: Side,
    quantity: Decimal,
    slippage_bps: Decimal,
    attempt: u32,
    reduce_only: bool,
    client_id: String,
) -> Option<NewOrder> {
    if quantity <= Decimal::ZERO {
        return None;
    }
    let book = market.book()?;
    let mid = two_sided_mid(book)?;
    let touch = match side {
        Side::Buy => book.best_ask()?.price,
        Side::Sell => book.best_bid()?.price,
    };
    let widen = Decimal::from(attempt.saturating_add(1).min(MAX_RETRY_WIDEN));
    let slip = slippage_bps.checked_mul(widen)?.min(MAX_IOC_BPS_FROM_MID);
    let raw = capped_ioc_price(side, touch, mid, slip, MAX_IOC_BPS_FROM_MID)?;
    let price = round_price(raw, side, market.facts.tick_size)?;
    Some(NewOrder {
        symbol: market.symbol.clone(),
        side,
        order_type: OrderType::Market,
        price,
        quantity,
        client_id: Some(client_id),
        reduce_only,
        protect: None,
    })
}

/// A reduce-only IOC closing the whole of `market.position`; `None` when flat.
#[must_use]
pub fn close(
    market: &MarketView,
    slippage_bps: Decimal,
    attempt: u32,
    client_id: String,
) -> Option<NewOrder> {
    let side = match market.position.cmp(&Decimal::ZERO) {
        std::cmp::Ordering::Greater => Side::Sell,
        std::cmp::Ordering::Less => Side::Buy,
        std::cmp::Ordering::Equal => return None,
    };
    ioc(market, side, market.position.abs(), slippage_bps, attempt, true, client_id)
}

/// The live two-sided mid of `market`'s book.
#[must_use]
pub fn mid(market: &MarketView) -> Option<Decimal> {
    market.book().and_then(two_sided_mid)
}

/// `book`'s spread in bps of its mid.
#[must_use]
pub fn spread_bps(book: &OrderBook) -> Option<Decimal> {
    let mid = two_sided_mid(book)?;
    let spread = book.best_ask()?.price.checked_sub(book.best_bid()?.price)?;
    spread.checked_mul(Decimal::from(10_000))?.checked_div(mid)
}

#[cfg(test)]
#[path = "taker_tests.rs"]
mod tests;
