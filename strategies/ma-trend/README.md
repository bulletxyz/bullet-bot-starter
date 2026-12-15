# ma-trend

Trend follower on hourly candles: it enters on a fresh crossover of a fast and a slow moving average,
and exits on the opposite cross or an ATR trailing stop. One position at a time, capped in dollars.

## Markets

Any Bullet perp market: the instance's market (the first in `exchanges.bullet.markets`). It warms up
on past hourly candles at start; without them it builds its bars from the live mid.

## Settings

| Setting | Default | What it does |
|---|---|---|
| `average` | `ema` | `ema` or `sma` |
| `fast_period` | `20` | Fast average, hourly bars |
| `slow_period` | `50` | Slow average, hourly bars |
| `atr_period` | `14` | ATR length, hourly bars |
| `atr_stop_mult` | `2.5` | Trailing stop distance, in ATRs behind the best close since entry |
| `trade_usd` | `50` | Dollars per entry |
| `max_position_usd` | `50` | The most the position may be worth |
| `allow_short` | `false` | Short a cross down too |
| `cooldown_hours` | `6` | Hours after an exit before another entry |
| `slippage_bps` | `10` | How far past the touch an IOC may fill |
| `max_spread_bps` | `20` | No entry while the spread is wider |

## Entry and exit

- **Entry:** flat, and the fast average crosses the slow one at an hourly close (up: buy; down: sell
  only with `allow_short`). A cross in the warm-up candles is not a signal; a cross not taken (busy,
  wide spread) waits until the next close.
- **Exit:** the whole position, reduce-only, when the mid reaches the ATR trailing stop (it only
  ratchets in the position's favour) or the averages cross back.

## Risk controls

- One position, at most `max_position_usd`; a marketable IOC capped at 200 bps from the mid.
- ATR trailing stop from the first moment the position is seen.
- `cooldown_hours` after every exit; no entry on a wide book, a venue halt or the bot's path stop.
- A close is retried, wider each time, until flat; an alert after 5 attempts.

## Not a promise

There is no P&L backtest behind these defaults: they are sized to keep losses small while you watch
it on paper, not tuned for profit. Bullet's fees are zero, but the spread and slippage are real.
