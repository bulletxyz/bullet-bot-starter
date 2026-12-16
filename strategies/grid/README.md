# grid

Futures grid on one market: resting buys below the price and sells above it across a range set from
the market's volatility; each fill is re-armed one level over. A hard stop past the range flattens
and stops it. The details are in `AGENTS.md`.

## Markets

Any Bullet perp market: the instance's market. It reads 31 daily and 15 hourly past candles to set
its range and step; without them it refuses to start.

## Settings (as a plugin)

| Setting | Default | What it does |
|---|---|---|
| `amount_usd` | `100` | Dollars across its levels |
| `direction` | `neutral` | `neutral`, `long` or `short` |
| `range` | `normal` | `tight` (7 d), `normal` (30 d) or `wide` (90 d) volatility lookback |
| `order_type` | `post_only` | `limit`, `post_only` or `market` |
| `stop_beyond` | `0.5` | Hard stop this share of the range's width past each edge |
| `trend_filter.fast_secs` / `slow_secs` | `300` / `3600` | The trend filter's averages |
| `trend_filter.pause_divergence_bps` | `50` | Pause the opening orders past this divergence |

The range, the levels, the order size and the cap are derived (a plugin declares none of them).

## Entry and exit

- **Entry:** buys rest below the mid and sells above it, equal size per level, up to 50 levels.
- **Exit:** each fill is answered one level over (a buy filled re-arms a sell above it).
- **Stop:** past the hard stop it cancels, flattens and stops; the trend filter holds the opening
  orders while the market trends through the range.

## Risk controls

- Orders sized so the worst case fits `amount_usd`; levels at least one lot; hard stop past the range.
- As a plugin nothing is kept across a restart: it lays a fresh grid from the venue's state.

## Not a promise

There is no P&L backtest behind these defaults: they are sized to keep losses small while you watch
it on paper, not tuned for profit. Bullet's fees are zero, but the spread and slippage are real.
