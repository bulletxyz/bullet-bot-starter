# vol-breakout

Zero-fee taker tight-stop volatility breakout on any Bullet perp market: enters when price breaks
above the rolling `lookback_bars` high (or below the low when `allow_short = true`) and exits via
tight fixed stop-loss, trailing stop, or take-profit reduce-only IOCs.

## Money-safety files

Changes to these files need a failing test first:
- `src/lib.rs`: settings validation, single-position/cooldown guards, IOC slippage cap
  (`bb_strategy_support::ioc::capped_ioc_price`), and reduce-only SL/trailing/TP close retries.
