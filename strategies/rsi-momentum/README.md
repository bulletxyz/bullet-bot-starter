# rsi-momentum

RSI momentum on one market: goes long when the RSI crosses up through a threshold (short on the way
down, if allowed), and exits on the exit band or a stop-loss. Directional, unhedged. The details are
in `AGENTS.md`.

## Markets

Any Bullet perp market: the instance's market. Its candles come from the venue's mark price; it warms
up on past candles of `interval`.

## Settings (as a plugin)

| Setting | Default | What it does |
|---|---|---|
| `interval` | `15m` | Candle length |
| `rsi_period` | `14` | RSI lookback (Wilder) |
| `long_above` | `60` | Long when the RSI crosses above this |
| `short_below` | `40` | Short (with `allow_short`) when it crosses below this |
| `exit_band` | `50` | A long exits below it, a short above it |
| `allow_short` | `false` | Take shorts too |
| `notional_usd` | `50` | Dollars per entry |
| `stop_loss_pct` | `0.02` | Stop at this fraction against the entry (2%) |
| `cooldown_candles` | `2` | Closed candles after an exit before an entry |
| `slippage_bps` | `10` | How far past the touch an IOC may fill |
| `stale_secs` | `30` | No entry on a mark older than this |

A plugin declares no `max_position` (it enters only when flat, `notional_usd` at the mark, so that is
its cap) and no `daily_loss_usd` (the bot's limits are the plugin's loss stop).

## Entry and exit

- **Entry:** flat (the venue too), a fresh mark, a sane two-sided book, and an RSI cross; none during
  the cooldown.
- **Exit:** reduce-only when the RSI crosses the exit band, or the stop-loss is hit (the venue holds the
  stop while the bot is down).

## Risk controls

- One position of `notional_usd`; stop-loss always on; cooldown after an exit; stale-mark guard.

## Not a promise

There is no P&L backtest behind these defaults: they are sized to keep losses small while you watch
it on paper, not tuned for profit. Bullet's fees are zero, but the spread and slippage are real.
