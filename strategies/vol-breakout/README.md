# vol-breakout

Breakout follower: buys when the price clears the high of its recent channel, with a tight fixed
stop, a trailing stop and a take-profit.

## Markets

Any Bullet perp market: the instance's market. It warms up its channel on past candles of `interval`.

## Settings

| Setting | Default | What it does |
|---|---|---|
| `interval` | `15m` | Bar length of the channel |
| `lookback_bars` | `20` | Closed bars in the channel |
| `breakout_buffer_bps` | `10` | How far past the channel the mid must go |
| `trade_usd` | `50` | Dollars per trade |
| `stop_loss_pct` | `1` | Fixed stop from the entry |
| `trailing_stop_pct` | `1.5` | Trailing stop from the best price since entry (0: off) |
| `take_profit_pct` | `4` | Take-profit from the entry (0: off) |
| `cooldown_mins` | `60` | Minutes after an exit before another entry |
| `allow_short` | `false` | Short a breakdown below the channel |
| `slippage_bps` | `10` | How far past the touch an IOC may fill |
| `max_spread_bps` | `20` | No entry while the spread is wider |

## Entry and exit

- **Entry:** flat and the mid at least `breakout_buffer_bps` above the channel high (below the low,
  with `allow_short`): `trade_usd` with a marketable IOC.
- **Exit:** the whole position, reduce-only, at the take-profit, the fixed stop or the trailing stop.

## Risk controls

- One position of `trade_usd`; fixed and trailing stops; `cooldown_mins` (at least 1) after an exit.
- No entry on a wide book, a venue halt or the bot's path stop; closes retry wider; alert after 5.

0.2.0: buffer 5 to 10 bps, cooldown 30 to 60 minutes (0 no longer allowed), slippage 15 to 10 bps,
and the `max_spread_bps` guard.

## Not a promise

There is no P&L backtest behind these defaults: they are sized to keep losses small while you watch
it on paper, not tuned for profit. Bullet's fees are zero, but the spread and slippage are real.
