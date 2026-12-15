# dip-buy-dca

Long-only accumulation: buys a dollar slice when the price dips below its recent high and/or on a
schedule, up to a budget, and sells everything at a take-profit or a stop-loss.

## Markets

Any Bullet perp market (crypto, gold, oil, equities): the instance's market. It warms up its rolling
high on past hourly candles.

## Settings

| Setting | Default | What it does |
|---|---|---|
| `dip_pct` | `2.5` | Buy when the mid is this % below the rolling high (0: schedule only) |
| `interval_hours` | `24` | Scheduled buy every this many hours (0: dips only) |
| `buy_usd` | `25` | Dollars per buy |
| `max_usd` | `200` | The most the position may be worth |
| `take_profit_pct` | `5` | Sell all at this % above the average entry (0: off) |
| `stop_loss_pct` | `4` | Sell all at this % below the average entry (0: off) |
| `lookback_hours` | `24` | Hours in the rolling high |
| `cooldown_mins` | `240` | Minutes between dip buys |
| `slippage_bps` | `10` | How far past the touch an IOC may fill |

## Entry and exit

- **Entry:** a dip buy when the mid is `dip_pct` below the rolling high and the cooldown has passed;
  a scheduled buy every `interval_hours`. Each is `buy_usd`, trimmed to what `max_usd` leaves.
- **Exit:** the whole position, reduce-only, at `take_profit_pct` or `stop_loss_pct` from the average
  entry. After an exit the rolling high resets, so the same dip is not bought again.

## Risk controls

- Long only, never past `max_usd` (checked after rounding); stop-loss on by default.
- One buy in flight at a time; `cooldown_mins` between dip buys; no buy while the spread is over 20 bps
  (fixed), on a venue halt or the bot's path stop. Closes retry, wider each time; alert after 5.
- The last dip and scheduled buy times are saved state (`save_state`/`load_state`), natively and as a
  plugin, so a restart or rebuild keeps the cooldown and the DCA schedule.

0.3.0: cooldown 60 to 240 minutes, slippage 15 to 10 bps, a fixed 20 bps spread guard, and no `symbol`
setting declared (a plugin trades the instance's market).

## Not a promise

There is no P&L backtest behind these defaults: they are sized to keep losses small while you watch
it on paper, not tuned for profit. Bullet's fees are zero, but the spread and slippage are real.
