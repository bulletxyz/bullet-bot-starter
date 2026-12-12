//! Execution state machines shared by strategies: single-order lifecycle tracking, two-sided
//! quoting, trailing stops, and TWAP slicing.

use bb_strategy_sdk::{
    BULLET, CancelOrder, ExchangeIntent, Intent, MarketFacts, NewOrder, Order, OrderBook,
    OrderResult, OrderStatus, OrderType, Side,
};
use rust_decimal::Decimal;

use crate::{ClientIdIssuer, floor_to_step, round_to_tick};

/// Grace period (ms) before a pending order omitted from a venue `open_orders` snapshot is
/// assumed gone. Protects against venue list eventual-consistency lag (`LIST_LAG_MS`).
pub const DEFAULT_LIST_LAG_MS: u64 = 30_000;

const BPS: Decimal = Decimal::from_parts(10_000, 0, 0, false, 0);

/// Lifecycle state of an [`OrderSlot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderSlotState {
    Idle,
    PendingPlace,
    Resting,
    PendingCancel,
}

/// Manages one resting order slot across `place`, `Outcome`, `Unknown`, `Order`, `cancel`, and
/// `open_orders` reconciliation.
#[derive(Debug, Clone)]
pub struct OrderSlot {
    symbol: String,
    side: Side,
    state: OrderSlotState,
    client_id: Option<String>,
    order_id: Option<String>,
    price: Decimal,
    qty: Decimal,
    filled_qty: Decimal,
    sent_at_ms: u64,
}

impl OrderSlot {
    #[must_use]
    pub fn new(symbol: impl Into<String>, side: Side) -> Self {
        Self {
            symbol: symbol.into(),
            side,
            state: OrderSlotState::Idle,
            client_id: None,
            order_id: None,
            price: Decimal::ZERO,
            qty: Decimal::ZERO,
            filled_qty: Decimal::ZERO,
            sent_at_ms: 0,
        }
    }

    #[must_use]
    pub fn symbol(&self) -> &str {
        &self.symbol
    }

    #[must_use]
    pub fn side(&self) -> Side {
        self.side
    }

    #[must_use]
    pub fn state(&self) -> OrderSlotState {
        self.state
    }

    #[must_use]
    pub fn is_idle(&self) -> bool {
        self.state == OrderSlotState::Idle
    }

    #[must_use]
    pub fn is_active(&self) -> bool {
        self.state != OrderSlotState::Idle
    }

    #[must_use]
    pub fn resting_price(&self) -> Option<Decimal> {
        matches!(self.state, OrderSlotState::Resting | OrderSlotState::PendingCancel)
            .then_some(self.price)
    }

    #[must_use]
    pub fn active_price(&self) -> Option<Decimal> {
        self.is_active().then_some(self.price)
    }

    #[must_use]
    pub fn remaining_qty(&self) -> Decimal {
        self.qty.saturating_sub(self.filled_qty).max(Decimal::ZERO)
    }

    #[must_use]
    pub fn client_id(&self) -> Option<&str> {
        self.client_id.as_deref()
    }

    #[must_use]
    pub fn order_id(&self) -> Option<&str> {
        self.order_id.as_deref()
    }

    fn reset(&mut self) {
        self.state = OrderSlotState::Idle;
        self.client_id = None;
        self.order_id = None;
        self.price = Decimal::ZERO;
        self.qty = Decimal::ZERO;
        self.filled_qty = Decimal::ZERO;
        self.sent_at_ms = 0;
    }

    fn matches_ids(&self, order_id: Option<&str>, client_id: Option<&str>) -> bool {
        if let (Some(mine), Some(theirs)) = (self.client_id.as_deref(), client_id)
            && !mine.is_empty()
            && mine == theirs
        {
            return true;
        }
        if let (Some(mine), Some(theirs)) = (self.order_id.as_deref(), order_id)
            && !mine.is_empty()
            && mine == theirs
        {
            return true;
        }
        false
    }

    /// Record a new order submission and return the [`ExchangeIntent::Place`] to emit.
    pub fn place(
        &mut self,
        now_ms: u64,
        client_id: String,
        price: Decimal,
        qty: Decimal,
        order_type: OrderType,
        reduce_only: bool,
    ) -> ExchangeIntent {
        self.state = OrderSlotState::PendingPlace;
        self.client_id = Some(client_id.clone());
        self.order_id = None;
        self.price = price;
        self.qty = qty;
        self.filled_qty = Decimal::ZERO;
        self.sent_at_ms = now_ms;
        ExchangeIntent::Place(NewOrder {
            symbol: self.symbol.clone(),
            side: self.side,
            order_type,
            price,
            quantity: qty,
            client_id: Some(client_id),
            reduce_only,
            protect: None,
        })
    }

    /// Transition to `PendingCancel` and emit [`ExchangeIntent::Cancel`] if an order is active.
    pub fn cancel(&mut self, now_ms: u64) -> Option<ExchangeIntent> {
        if matches!(self.state, OrderSlotState::Idle | OrderSlotState::PendingCancel) {
            return None;
        }
        if self.order_id.is_none() && self.client_id.is_none() {
            return None;
        }
        self.state = OrderSlotState::PendingCancel;
        self.sent_at_ms = now_ms;
        Some(ExchangeIntent::Cancel(CancelOrder {
            symbol: self.symbol.clone(),
            order_id: self.order_id.clone().unwrap_or_default(),
            client_id: self.client_id.clone(),
        }))
    }

    /// Update slot state from an [`Event::Outcome`](bb_strategy_sdk::Event::Outcome). Returns `true`
    /// if the outcome matched this slot.
    pub fn on_outcome(&mut self, intent: &Intent, result: &OrderResult) -> bool {
        let Intent::On { intent: ex, .. } = intent else {
            return false;
        };
        match ex {
            ExchangeIntent::Place(new_ord) => {
                if !self.matches_ids(result.order_id.as_deref(), new_ord.client_id.as_deref()) {
                    return false;
                }
                if result.success {
                    if let Some(oid) = &result.order_id {
                        self.order_id = Some(oid.clone());
                    }
                    if self.state == OrderSlotState::PendingPlace {
                        self.state = OrderSlotState::Resting;
                    }
                } else {
                    self.reset();
                }
                true
            }
            ExchangeIntent::Cancel(cxl) => {
                let cid = cxl.client_id.as_deref().or(result.client_id.as_deref());
                let oid = (!cxl.order_id.is_empty())
                    .then_some(cxl.order_id.as_str())
                    .or(result.order_id.as_deref());
                if !self.matches_ids(oid, cid) {
                    return false;
                }
                if result.success {
                    self.reset();
                } else if self.state == OrderSlotState::PendingCancel {
                    self.state = if self.order_id.is_some() {
                        OrderSlotState::Resting
                    } else {
                        OrderSlotState::PendingPlace
                    };
                }
                true
            }
            _ => false,
        }
    }

    /// Hold the slot when [`Event::Unknown`](bb_strategy_sdk::Event::Unknown) fires.
    pub fn on_unknown(&mut self, intent: &Intent) -> bool {
        let Intent::On { intent: ex, .. } = intent else {
            return false;
        };
        match ex {
            ExchangeIntent::Place(new_ord) => self.matches_ids(None, new_ord.client_id.as_deref()),
            ExchangeIntent::Cancel(cxl) => {
                let oid = (!cxl.order_id.is_empty()).then_some(cxl.order_id.as_str());
                self.matches_ids(oid, cxl.client_id.as_deref())
            }
            _ => false,
        }
    }

    /// Update slot state from a venue [`Order`] status update. Returns `true` if matched.
    pub fn on_order(&mut self, order: &Order) -> bool {
        if order.symbol != self.symbol
            || !self.matches_ids(Some(order.id.as_str()), order.client_id.as_deref())
        {
            return false;
        }
        self.order_id = Some(order.id.clone());
        self.filled_qty = order.filled_quantity;
        match order.status {
            OrderStatus::Filled | OrderStatus::Cancelled | OrderStatus::Rejected => self.reset(),
            OrderStatus::Open | OrderStatus::PartiallyFilled => {
                if self.state == OrderSlotState::PendingPlace {
                    self.state = OrderSlotState::Resting;
                }
            }
        }
        true
    }

    /// Reconcile against a fresh venue `open_orders` list, freeing the slot only after `lag_ms`
    /// has elapsed since the last request was sent.
    pub fn reconcile(&mut self, now_ms: u64, open_orders: &[Order], lag_ms: u64) {
        if self.is_idle() {
            return;
        }
        if let Some(found) = open_orders.iter().find(|o| {
            o.symbol == self.symbol && self.matches_ids(Some(o.id.as_str()), o.client_id.as_deref())
        }) {
            self.order_id = Some(found.id.clone());
            self.filled_qty = found.filled_quantity;
            if self.state == OrderSlotState::PendingPlace {
                self.state = OrderSlotState::Resting;
            }
            return;
        }
        if now_ms >= self.sent_at_ms.saturating_add(lag_ms) {
            self.reset();
        }
    }

    /// Whether the resting order differs enough from `(target_price, target_qty)` to cancel and
    /// replace. Returns `false` while idle or awaiting an in-flight outcome/cancel.
    #[must_use]
    pub fn needs_reprice(
        &self,
        target_price: Decimal,
        target_qty: Decimal,
        reprice_bps: Decimal,
        tick: Decimal,
    ) -> bool {
        if self.state != OrderSlotState::Resting {
            return false;
        }
        if self.qty != target_qty {
            return true;
        }
        let Some(diff) = self.price.checked_sub(target_price).map(|d| d.abs()) else {
            return true;
        };
        let bps_band = self
            .price
            .checked_mul(reprice_bps)
            .and_then(|v| v.checked_div(BPS))
            .unwrap_or(Decimal::ZERO);
        let threshold = bps_band.max(tick.max(Decimal::ZERO));
        if threshold.is_zero() { diff > Decimal::ZERO } else { diff >= threshold }
    }
}

/// Two-sided maker quote manager wrapping a bid and ask [`OrderSlot`].
#[derive(Debug, Clone)]
pub struct QuotePair {
    pub bid: OrderSlot,
    pub ask: OrderSlot,
}

impl QuotePair {
    #[must_use]
    pub fn new(symbol: impl Into<String>) -> Self {
        let sym = symbol.into();
        Self { bid: OrderSlot::new(sym.clone(), Side::Buy), ask: OrderSlot::new(sym, Side::Sell) }
    }

    /// Reconcile desired bid/ask `(price, qty)` quotes with the book, market facts, and current
    /// slot states. Returns intents ready for [`Intent::on(BULLET, ...)`](Intent::on).
    pub fn sync_quotes(
        &mut self,
        now_ms: u64,
        book: Option<&OrderBook>,
        facts: &MarketFacts,
        bid_target: Option<(Decimal, Decimal)>,
        ask_target: Option<(Decimal, Decimal)>,
        reprice_bps: Decimal,
        issuer: &mut ClientIdIssuer,
    ) -> Vec<ExchangeIntent> {
        let tick = facts.tick_size.unwrap_or(Decimal::ZERO);
        let step = facts.step_size.unwrap_or(Decimal::ZERO);
        let mut intents = Vec::new();

        for (slot, side, target) in
            [(&mut self.bid, Side::Buy, bid_target), (&mut self.ask, Side::Sell, ask_target)]
        {
            let clean = target.and_then(|(raw_p, raw_q)| {
                let p = round_to_tick(raw_p, tick, side);
                let q = if step > Decimal::ZERO { floor_to_step(raw_q, step) } else { raw_q };
                let crossed = book.is_some_and(|b| b.would_cross(side, p));
                (p > Decimal::ZERO && q > Decimal::ZERO && !crossed).then_some((p, q))
            });
            match clean {
                None => {
                    if let Some(cxl) = slot.cancel(now_ms) {
                        intents.push(cxl);
                    }
                }
                Some((price, qty)) => {
                    if slot.is_idle() {
                        intents.push(slot.place(
                            now_ms,
                            issuer.issue(),
                            price,
                            qty,
                            OrderType::PostOnly,
                            false,
                        ));
                    } else if slot.needs_reprice(price, qty, reprice_bps, tick)
                        && let Some(cxl) = slot.cancel(now_ms)
                    {
                        intents.push(cxl);
                    }
                }
            }
        }
        intents
    }

    pub fn on_outcome(&mut self, intent: &Intent, result: &OrderResult) -> bool {
        self.bid.on_outcome(intent, result) || self.ask.on_outcome(intent, result)
    }

    pub fn on_unknown(&mut self, intent: &Intent) -> bool {
        self.bid.on_unknown(intent) || self.ask.on_unknown(intent)
    }

    pub fn on_order(&mut self, order: &Order) -> bool {
        self.bid.on_order(order) || self.ask.on_order(order)
    }

    pub fn reconcile(&mut self, now_ms: u64, open_orders: &[Order], lag_ms: u64) {
        self.bid.reconcile(now_ms, open_orders, lag_ms);
        self.ask.reconcile(now_ms, open_orders, lag_ms);
    }

    /// Emit cancels for any active bid or ask quote.
    pub fn cancel_all(&mut self, now_ms: u64) -> Vec<ExchangeIntent> {
        let mut out = Vec::new();
        if let Some(c) = self.bid.cancel(now_ms) {
            out.push(c);
        }
        if let Some(c) = self.ask.cancel(now_ms) {
            out.push(c);
        }
        out
    }

    /// Wrap [`Self::sync_quotes`] directly into [`Intent`]s on [`BULLET`].
    pub fn sync_bullet_quotes(
        &mut self,
        now_ms: u64,
        book: Option<&OrderBook>,
        facts: &MarketFacts,
        bid_target: Option<(Decimal, Decimal)>,
        ask_target: Option<(Decimal, Decimal)>,
        reprice_bps: Decimal,
        issuer: &mut ClientIdIssuer,
    ) -> Vec<Intent> {
        self.sync_quotes(now_ms, book, facts, bid_target, ask_target, reprice_bps, issuer)
            .into_iter()
            .map(|intent| Intent::on(BULLET, intent))
            .collect()
    }
}

/// Trailing stop-loss state machine for a long (`Side::Buy`) or short (`Side::Sell`) position.
#[derive(Debug, Clone)]
pub struct TrailingStop {
    side: Side,
    extreme_price: Decimal,
    trail: Decimal,
    is_fraction: bool,
    triggered: bool,
}

impl TrailingStop {
    /// Track a percentage trailing stop (`trail_fraction` in `(0, 1)`, e.g. `0.02` for 2%).
    #[must_use]
    pub fn from_fraction(
        side: Side,
        entry_price: Decimal,
        trail_fraction: Decimal,
    ) -> Option<Self> {
        if entry_price <= Decimal::ZERO
            || trail_fraction <= Decimal::ZERO
            || trail_fraction >= Decimal::ONE
        {
            return None;
        }
        Some(Self {
            side,
            extreme_price: entry_price,
            trail: trail_fraction,
            is_fraction: true,
            triggered: false,
        })
    }

    /// Track a fixed quote-price distance trailing stop (`trail_distance > 0`, e.g. `2 * ATR`).
    #[must_use]
    pub fn from_distance(
        side: Side,
        entry_price: Decimal,
        trail_distance: Decimal,
    ) -> Option<Self> {
        if entry_price <= Decimal::ZERO || trail_distance <= Decimal::ZERO {
            return None;
        }
        Some(Self {
            side,
            extreme_price: entry_price,
            trail: trail_distance,
            is_fraction: false,
            triggered: false,
        })
    }

    pub fn update(&mut self, price: Decimal) -> bool {
        if price <= Decimal::ZERO || self.triggered {
            return self.triggered;
        }
        match self.side {
            Side::Buy => {
                if price > self.extreme_price {
                    self.extreme_price = price;
                }
            }
            Side::Sell => {
                if price < self.extreme_price {
                    self.extreme_price = price;
                }
            }
        }
        if let Some(stop) = self.stop_price() {
            let hit = match self.side {
                Side::Buy => price <= stop,
                Side::Sell => price >= stop,
            };
            if hit {
                self.triggered = true;
            }
        }
        self.triggered
    }

    #[must_use]
    pub fn stop_price(&self) -> Option<Decimal> {
        if self.is_fraction {
            let factor = match self.side {
                Side::Buy => Decimal::ONE.checked_sub(self.trail)?,
                Side::Sell => Decimal::ONE.checked_add(self.trail)?,
            };
            self.extreme_price.checked_mul(factor)
        } else {
            match self.side {
                Side::Buy => self.extreme_price.checked_sub(self.trail),
                Side::Sell => self.extreme_price.checked_add(self.trail),
            }
        }
    }

    #[must_use]
    pub fn is_triggered(&self) -> bool {
        self.triggered
    }

    pub fn reset(&mut self, new_entry: Decimal) {
        self.extreme_price = new_entry;
        self.triggered = false;
    }
}

/// Time-Weighted Average Price slice scheduler.
#[derive(Debug, Clone)]
pub struct TwapSchedule {
    total_qty: Decimal,
    slices: u32,
    interval_ms: u64,
    last_slice_ms: Option<u64>,
    slices_due: u32,
    sent_qty: Decimal,
    filled_qty: Decimal,
}

impl TwapSchedule {
    #[must_use]
    pub fn new(total_qty: Decimal, slices: u32, interval_ms: u64) -> Self {
        Self {
            total_qty: total_qty.max(Decimal::ZERO),
            slices: slices.max(1),
            interval_ms,
            last_slice_ms: None,
            slices_due: 0,
            sent_qty: Decimal::ZERO,
            filled_qty: Decimal::ZERO,
        }
    }

    /// Return the slice quantity due at `now_ms`, advancing the schedule if one is due.
    /// Returns [`Decimal::ZERO`] between intervals or once all slices/quantity are consumed.
    pub fn due_qty(&mut self, now_ms: u64, step_size: Decimal) -> Decimal {
        if self.is_complete() || self.slices_due >= self.slices {
            return Decimal::ZERO;
        }
        if let Some(last) = self.last_slice_ms
            && now_ms < last.saturating_add(self.interval_ms)
        {
            return Decimal::ZERO;
        }
        let consumed = self.sent_qty.max(self.filled_qty);
        let remaining = self.total_qty.saturating_sub(consumed).max(Decimal::ZERO);
        if remaining.is_zero() {
            return Decimal::ZERO;
        }
        let slices_left = self.slices.saturating_sub(self.slices_due).max(1);
        let raw = if slices_left == 1 {
            remaining
        } else {
            remaining.checked_div(Decimal::from(slices_left)).unwrap_or(Decimal::ZERO)
        };
        let qty = if step_size > Decimal::ZERO { floor_to_step(raw, step_size) } else { raw };
        if qty.is_zero() {
            return Decimal::ZERO;
        }
        self.last_slice_ms = Some(now_ms);
        self.slices_due = self.slices_due.saturating_add(1);
        self.sent_qty = self.sent_qty.saturating_add(qty);
        qty
    }

    pub fn record_fill(&mut self, qty: Decimal) {
        if qty > Decimal::ZERO {
            self.filled_qty = self.filled_qty.saturating_add(qty);
        }
    }

    #[must_use]
    pub fn remaining(&self) -> Decimal {
        self.total_qty.saturating_sub(self.filled_qty).max(Decimal::ZERO)
    }

    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.filled_qty >= self.total_qty
    }
}

#[cfg(test)]
#[path = "execution_tests.rs"]
mod tests;
