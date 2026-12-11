# dip-buy-dca

Zero-fee taker strategy on any Bullet perp market (crypto, Gold, Oil, equities RWAs): buys dips
below the rolling lookback high and/or runs scheduled DCA buys, capped at `max_usd`, with optional
take-profit and stop-loss reduce-only exits.

## Money-safety files

Changes to these files need a failing test first:
- `src/lib.rs`: settings validation, `max_usd` position cap, cooldown/DCA scheduling, IOC slippage
  cap (`bb_strategy_support::ioc::capped_ioc_price`), and reduce-only TP/SL close retries.
