# pairs-spread

Dollar-neutral pairs trade on two Bullet markets. On hourly bars it fits a rolling hedge ratio of the
log prices, scores the log spread as a z-score, sells the rich leg and buys the cheap one when it
stretches, and closes both when it comes back, runs too far, or is held too long.

## Markets

`market_a` and `market_b`, default `BTC-USD` and `ETH-USD`. Add **both** to the instance's
`exchanges.bullet.markets`; with one missing it trades nothing and its report says which to add. It
warms up on past hourly candles of both, matched by hour.

## Settings

| Setting | Default | What it does |
|---|---|---|
| `market_a` | `BTC-USD` | First market (`a` in `ln a - beta ln b`) |
| `market_b` | `ETH-USD` | Second market |
| `lookback_hours` | `168` | Hourly bars in the hedge ratio and the z-score window |
| `entry_z` | `2` | Enter at this z-score, either side |
| `exit_z` | `0.5` | Exit when the z-score is back within this |
| `stop_z` | `3.5` | Stop out at this z-score on the side entered |
| `max_hold_hours` | `48` | Close both legs after this long |
| `leg_usd` | `50` | Dollars in each leg (one long, one short) |
| `cooldown_hours` | `12` | Hours after an exit before another entry |
| `slippage_bps` | `10` | How far past the touch an IOC may fill |
| `max_spread_bps` | `20` | No entry while either spread is wider |

## Entry and exit

- **Model:** `beta` is the OLS slope of `ln a` on `ln b` over the window; the spread is
  `ln a - beta ln b`; `z` is the live spread's distance from the window's mean in standard deviations.
- **Entry:** flat, `z >= entry_z` sells `a` and buys `b`; `z <= -entry_z` buys `a` and sells `b`,
  `leg_usd` each. Never past `stop_z`.
- **Exit:** both legs, reduce-only, when `|z|` is back within `exit_z` (or past zero), when it reaches
  `stop_z` on the side entered, or after `max_hold_hours`.

## Risk controls

- Dollar-neutral at entry, `leg_usd` a leg; it never adds to a pair.
- **Leg repair:** one leg filled alone, two legs on the same side, or legs more than 25% of
  `leg_usd` apart: both are closed.
- Stop z, max hold and `cooldown_hours`; no entry on a wide book, a venue halt or the bot's path stop.
- Closes are retried, wider each time, until flat; an alert after 5 attempts.
- Dollar-neutral is not price-neutral: the legs are different assets, and the stop closes at whatever
  the spread costs then.

## Not a promise

There is no P&L backtest behind these defaults: they are sized to keep losses small while you watch
it on paper, not tuned for profit. Bullet's fees are zero, but the spread and slippage are real.
