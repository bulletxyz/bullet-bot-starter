# simple-funding

Bullet-only funding carry: shorts the markets paying the most funding and longs those paying the
least, dollar-neutral at entry, in small legs. The details and the risks are in `AGENTS.md`.

## Markets

Every market in the instance's `exchanges.bullet.markets` (narrow it with `only` / `exclude`). Use a
dedicated account: every position in those markets is treated as its own.

## Settings

| Setting | Default | What it does |
|---|---|---|
| `notional_per_symbol` | `50` | Dollars per leg |
| `top_k` | `2` | Legs per side |
| `max_positions` | `4` | Open markets at most (200 USD gross by default) |
| `max_net_pct` | `0.15` | Long and short books within this share of gross |
| `max_oi_pct` | `0.05` | A leg at most this share of open interest |
| `max_leverage` | `1` | Gross over equity |
| `signal_window_hours` | `24` | Settled funding averaged |
| `expected_hold_hours` | `72` | Hold assumed against the round trip's cost |
| `slippage_bps` | `10` | How far past the touch an IOC may fill |
| `min_depth_usd` | `5000` | Thinner books are not entered |
| `daily_loss_usd` | `20` | Equity drop in a UTC day that flattens and halts |
| `stale_secs` | `30` | No entry on an older mark or book |
| `adopt_existing_positions` | `false` | Manage positions it did not open |
| `exclude` / `only` | none | Markets never traded / the only ones traded |

## Entry and exit

- **Entry:** short/long pairs, the second leg sized to what the first filled, when the funding spread
  beats the round trip over the assumed hold.
- **Exit:** a leg whose signal fades or flips; everything on the daily loss stop or the margin guard.

## Risk controls

- Leg, gross, leverage, net-imbalance and open-interest caps; daily loss stop; margin flatten at 0.8.
- As a plugin nothing is kept across a restart: the daily loss baseline starts again at each start,
  and a restart over open positions is refused unless `adopt_existing_positions` is on.
- Dollar-neutral is not price-neutral: the legs are different assets.

## Not a promise

There is no P&L backtest behind these defaults: they are sized to keep losses small while you watch
it on paper, not tuned for profit. Bullet's fees are zero, but the spread and slippage are real.
