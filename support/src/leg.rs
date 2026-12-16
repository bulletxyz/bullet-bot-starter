//! One market a taker plugin trades with marketable IOCs ([`crate::taker`]): at most one IOC of its
//! own in flight, an entry sized in dollars (never past a dollar cap, never when the book's spread
//! is wider than allowed), and a reduce-only close of the whole position retried, wider each time,
//! until the market reads flat. Pure: the strategy owns the decision, the leg the orders.

use bb_strategy_sdk::{
    BULLET, Decimal, Event, ExchangeIntent, Intent, MarketEvent, MarketView, OrderStatus, Side,
};

use crate::ClientIdIssuer;
use crate::taker::{self, mid, size_for_usd, spread_bps};

/// How long an IOC blocks the next one when no fill, end or failed outcome comes back for it.
pub const SETTLE_MS: u64 = 15_000;

/// The IOC in flight.
#[derive(Debug, Clone, PartialEq, Eq)]
struct InFlight {
    client_id: String,
    sent_ms: u64,
}

/// Why an entry was not sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// An IOC of the leg is still in flight.
    Busy,
    /// No live two-sided book.
    NoBook,
    /// The spread is wider than the strategy allows.
    WideSpread,
    /// The cap is already used, or what is left is under one lot.
    AtCap,
}

impl Skip {
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Busy => "an order is in flight",
            Self::NoBook => "no two-sided book",
            Self::WideSpread => "the spread is too wide",
            Self::AtCap => "at its position cap",
        }
    }
}

/// One market traded with IOCs. See the module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leg {
    symbol: String,
    in_flight: Option<InFlight>,
    close_attempts: u32,
}

impl Leg {
    #[must_use]
    pub fn new(symbol: &str) -> Self {
        Self { symbol: symbol.into(), in_flight: None, close_attempts: 0 }
    }

    #[must_use]
    pub fn symbol(&self) -> &str {
        &self.symbol
    }

    /// Reduce-only closes sent since the market last read flat.
    #[must_use]
    pub const fn close_attempts(&self) -> u32 {
        self.close_attempts
    }

    /// Whether an IOC is in flight at `now_ms` (one older than [`SETTLE_MS`] is let go).
    pub fn busy(&mut self, now_ms: u64) -> bool {
        if self.in_flight.as_ref().is_some_and(|f| now_ms >= f.sent_ms.saturating_add(SETTLE_MS)) {
            self.in_flight = None;
        }
        self.in_flight.is_some()
    }

    /// A buy or sell of `usd` (at the mid) in `market`, trimmed so the position stays within
    /// `cap_usd`; refused while busy, without a book, or with a spread over `max_spread_bps`.
    ///
    /// # Errors
    /// Why nothing was sent.
    #[expect(clippy::too_many_arguments, reason = "each is one input of the order")]
    pub fn enter(
        &mut self,
        market: &MarketView,
        side: Side,
        usd: Decimal,
        cap_usd: Decimal,
        slippage_bps: Decimal,
        max_spread_bps: Decimal,
        ids: &mut ClientIdIssuer,
        now_ms: u64,
    ) -> Result<Intent, Skip> {
        if self.busy(now_ms) {
            return Err(Skip::Busy);
        }
        let (Some(book), Some(mid)) = (market.book(), mid(market)) else {
            return Err(Skip::NoBook);
        };
        if spread_bps(book).is_none_or(|s| s > max_spread_bps) {
            return Err(Skip::WideSpread);
        }
        let held_usd = market.position.abs().checked_mul(mid).ok_or(Skip::AtCap)?;
        let room = cap_usd.checked_sub(held_usd).ok_or(Skip::AtCap)?.min(usd);
        let quantity = size_for_usd(room, mid, market.facts.step_size).ok_or(Skip::AtCap)?;
        let client_id = ids.issue();
        let order = taker::ioc(market, side, quantity, slippage_bps, 0, false, client_id.clone())
            .ok_or(Skip::NoBook)?;
        self.in_flight = Some(InFlight { client_id, sent_ms: now_ms });
        Ok(Intent::on(BULLET, ExchangeIntent::Place(order)))
    }

    /// A reduce-only IOC closing the whole position of `market`, wider on each attempt; `None`
    /// when flat (the attempts start again) or while an IOC is in flight.
    pub fn close(
        &mut self,
        market: &MarketView,
        slippage_bps: Decimal,
        ids: &mut ClientIdIssuer,
        now_ms: u64,
    ) -> Option<Intent> {
        if market.position.is_zero() {
            self.close_attempts = 0;
            return None;
        }
        if self.busy(now_ms) {
            return None;
        }
        let client_id = ids.issue();
        let order = taker::close(market, slippage_bps, self.close_attempts, client_id.clone())?;
        self.close_attempts = self.close_attempts.saturating_add(1);
        self.in_flight = Some(InFlight { client_id, sent_ms: now_ms });
        Some(Intent::on(BULLET, ExchangeIntent::Place(order)))
    }

    /// What `event` says of the IOC in flight: a fill, its end, or a refused place frees the leg.
    pub fn observe(&mut self, event: &Event) {
        let Some(flight) = &self.in_flight else { return };
        let ours = |id: Option<&str>| id == Some(flight.client_id.as_str());
        let done = match event {
            Event::Market { exchange, symbol, event }
                if exchange == BULLET && *symbol == self.symbol =>
            {
                match event {
                    MarketEvent::Fill(trade) => ours(trade.client_id.as_deref()),
                    MarketEvent::Order(order) => {
                        matches!(
                            order.status,
                            OrderStatus::Filled | OrderStatus::Cancelled | OrderStatus::Rejected
                        ) && ours(order.client_id.as_deref())
                    }
                    _ => false,
                }
            }
            Event::Outcome {
                intent: Intent::On { intent: ExchangeIntent::Place(order), .. },
                result,
            } => !result.success && ours(order.client_id.as_deref()),
            _ => false,
        };
        if done {
            self.in_flight = None;
        }
    }
}

/// The side that opens a long (`true`) or a short.
#[must_use]
pub fn opening_side(long: bool) -> Side {
    if long { Side::Buy } else { Side::Sell }
}

#[cfg(test)]
#[path = "leg_tests.rs"]
mod tests;
