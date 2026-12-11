# wick-scalp

Zero-fee taker wick / mean-reversion scalp on any Bullet perp market: fades sharp moves away from
a short moving average with a single-position cap, tight take-profit / stop-loss, and a max-hold
time stop.

## Money-safety files

Changes to these files need a failing test first:
- `src/lib.rs`: settings validation, single-position/cooldown guards, IOC slippage cap
  (`bb_strategy_support::ioc::capped_ioc_price`), and reduce-only TP/SL/time-stop close retries.
