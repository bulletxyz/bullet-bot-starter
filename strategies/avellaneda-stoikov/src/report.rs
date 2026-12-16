//! [`AvellanedaStoikovReport`]: what the strategy shows of itself inside the host's snapshot: its
//! tracked quotes and the volatility estimate behind them. Position, P&L and fills are the host's.
//! Its JSON is the whole struct; its fields (what a plugin host reads, each text at most
//! `MAX_FIELD_TEXT`) summarise the ladder instead of listing it.

use bb_strategy_sdk::{ErasedSerialize, ReportField, Side, StrategyReport};
use rust_decimal::Decimal;
use serde::Serialize;

use crate::strategy::slots::QuoteSlot;

/// One quote the strategy tracks as resting.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct QuoteReport {
    #[schemars(with = "String")]
    pub side: Side,
    pub level: usize,
    pub price: Decimal,
    pub size: Decimal,
    pub client_id: Option<String>,
    pub order_id: Option<String>,
    /// The bot clock (ms) when the venue acknowledged it.
    pub placed_at_ms: Option<u64>,
}

impl From<&QuoteSlot> for QuoteReport {
    fn from(s: &QuoteSlot) -> Self {
        Self {
            side: s.side,
            level: s.level,
            price: s.price,
            size: s.size,
            client_id: s.client_id.clone(),
            order_id: s.order_id.clone(),
            placed_at_ms: s.placed_at_ms,
        }
    }
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct AvellanedaStoikovReport {
    pub slots: Vec<QuoteReport>,
    /// The volatility estimate (stddev of log returns); none until enough samples.
    pub sigma: Option<f64>,
    pub vol_samples: usize,
}

impl AvellanedaStoikovReport {
    fn side(&self, side: Side) -> impl Iterator<Item = &QuoteReport> {
        self.slots.iter().filter(move |s| s.side == side)
    }
}

impl StrategyReport for AvellanedaStoikovReport {
    /// The ladder as counts, the inner prices and the size resting per side: a list of quotes
    /// as JSON text outgrows a field.
    fn fields(&self) -> Vec<ReportField> {
        let count = |side| Decimal::from(self.side(side).count());
        let size = |side| self.side(side).map(|s| s.size).sum::<Decimal>().normalize();
        let mut fields = vec![
            ReportField::number("bids", count(Side::Buy)),
            ReportField::number("asks", count(Side::Sell)),
            ReportField::number("bid_size", size(Side::Buy)),
            ReportField::number("ask_size", size(Side::Sell)),
        ];
        let best_bid = self.side(Side::Buy).map(|s| s.price).max();
        let best_ask = self.side(Side::Sell).map(|s| s.price).min();
        fields.extend(best_bid.map(|p| ReportField::number("best_bid", p.normalize())));
        fields.extend(best_ask.map(|p| ReportField::number("best_ask", p.normalize())));
        fields.extend(
            self.sigma
                .and_then(Decimal::from_f64_retain)
                .map(|s| ReportField::number("sigma", s.round_dp(8).normalize())),
        );
        fields.push(ReportField::number("vol_samples", Decimal::from(self.vol_samples)));
        fields
    }

    fn typed(&self) -> Option<&dyn ErasedSerialize> {
        Some(self)
    }

    fn headline(&self) -> String {
        match self.sigma {
            None => format!("warming up: {} price samples so far", self.vol_samples),
            Some(_) => format!("{} quotes resting", self.slots.len()),
        }
    }

    fn schema(&self) -> schemars::Schema {
        schemars::schema_for!(AvellanedaStoikovReport)
    }
}

#[cfg(test)]
#[path = "report_tests.rs"]
pub(crate) mod tests;
