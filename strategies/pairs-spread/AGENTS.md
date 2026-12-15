# pairs-spread

Dollar-neutral pairs trade on two Bullet perp markets (default BTC-USD / ETH-USD) on hourly bars:
a rolling OLS hedge ratio of log prices, the log spread's z-score, entry / exit / stop z, a max hold
time and a cooldown. Both markets must be in the instance's `exchanges.bullet.markets`. Read
README.md for the rules and defaults.

Dollar-neutral is not price-neutral: the two legs are different assets, and the spread can keep
widening past the stop z (the stop closes both legs at whatever it costs).

## Money-safety files

Changes to these files need a failing test first:
- `src/settings.rs`: validation and defaults.
- `src/model.rs`: the hedge ratio and the z-score.
- `src/strategy.rs`: entries in pairs, the one-leg and imbalance repair, the exits, the cooldown,
  the close retries (orders through `bb_strategy_support::leg`).
