# ma-trend

Moving-average crossover trend follower on any Bullet perp market, on hourly candles: enters on a
fresh fast/slow cross, exits on the opposite cross or an ATR trailing stop. One position at a time,
capped in dollars, with a cooldown after each exit. Read README.md for the rules and defaults.

## Money-safety files

Changes to these files need a failing test first:
- `src/settings.rs`: settings validation and defaults.
- `src/strategy.rs`: the cross, the ATR stop, the dollar cap, the cooldown and the close retries
  (orders through `bb_strategy_support::leg`).
