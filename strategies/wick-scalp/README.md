# wick-scalp

Mean-reversion scalp: buys a sharp drop below a short moving average and sells on the way back, with
a tight take-profit, stop-loss and time stop.

## Markets

Any Bullet perp market: the instance's market. It warms up its average on past candles of `interval`.

## Settings

| Setting | Default | What it does |
|---|---|---|
| `interval` | `5m` | Bar length of the average |
| `ma_period` | `20` | Bars in the average |
| `wick_pct` | `1` | Buy when the mid is this % below the average |
| `trade_usd` | `50` | Dollars per trade |
| `take_profit_pct` | `0.6` | Take-profit from the entry |
| `stop_loss_pct` | `0.6` | Stop-loss from the entry |
| `max_hold_mins` | `30` | Time stop (0: off) |
| `cooldown_mins` | `30` | Minutes after an exit before another entry |
| `allow_short` | `false` | Short a spike above the average |
| `slippage_bps` | `10` | How far past the touch an IOC may fill |
| `max_spread_bps` | `20` | No entry while the spread is wider |

## Entry and exit

- **Entry:** flat and the mid `wick_pct` below the average (above, with `allow_short`).
- **Exit:** the whole position, reduce-only, back at the average, at the take-profit, the stop-loss,
  or after `max_hold_mins`.

## Risk controls

- One position of `trade_usd`; stop-loss and time stop always on; `cooldown_mins` (at least 1).
- No entry on a wide book, a venue halt or the bot's path stop; closes retry wider; alert after 5.

0.2.0: wick 0.8 to 1%, take-profit 0.5 to 0.6%, stop 0.4 to 0.6%, cooldown 5 to 30 minutes (0 no
longer allowed), slippage 15 to 10 bps, and the `max_spread_bps` guard.

## Not a promise

There is no P&L backtest behind these defaults: they are sized to keep losses small while you watch
it on paper, not tuned for profit. Bullet's fees are zero, but the spread and slippage are real.
