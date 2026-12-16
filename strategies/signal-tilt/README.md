# signal-tilt

A trend filter that only trades when outside signals agree with it. The trend is a fast and a slow
EMA on hourly candles; the signals are `fear_greed`, `news_tone` and `ai_score`. When a signal is
missing, stale or points the other way, it stands aside.

## Markets

Any Bullet perp market: the instance's market. Map each signal name to a source in the bot's config
(the sources in this repository: `signals/fear-greed`, `signals/news-tone`, `signals/ai-score`).

## Settings

| Setting | Default | What it does |
|---|---|---|
| `fast_period` / `slow_period` | `20` / `50` | EMAs on hourly bars |
| `use_fear_greed` | `true` | Read `fear_greed` (0 to 100; stale after 2 h) |
| `fear_greed_bull_above` / `fear_greed_bear_below` | `55` / `45` | Its bullish and bearish bands |
| `use_news_tone` | `true` | Read `news_tone` (about -10 to 10; stale after 30 min) |
| `news_tone_threshold` | `1` | Bullish at or above, bearish at or below minus this |
| `use_ai_score` | `true` | Read `ai_score` (-1 to 1; stale after 2 h) |
| `ai_score_threshold` | `0.2` | Bullish at or above, bearish at or below minus this |
| `min_agree` | `2` | Signals that must agree with the trend |
| `trade_usd` | `50` | Dollars per entry |
| `max_position_usd` | `50` | The most the position may be worth |
| `stop_loss_pct` | `3` | Close at this % against the entry |
| `allow_short` | `false` | Short a downtrend the signals agree with |
| `cooldown_hours` | `6` | Hours after an exit before another entry |
| `slippage_bps` | `10` | How far past the touch an IOC may fill |
| `max_spread_bps` | `20` | No entry while the spread is wider |

## Entry and exit

- **Votes:** each enabled signal votes bullish, bearish or neutral by its band.
- **Entry:** flat, the fast EMA above the slow one (below, with `allow_short`), every enabled signal
  fresh, none against the trend, and at least `min_agree` with it.
- **Exit:** the whole position, reduce-only, when the trend reverses, a signal votes against the
  position, or the price is `stop_loss_pct` past the entry. A stale signal blocks new entries but does
  not close a position on its own.

## Risk controls

- One position, at most `max_position_usd`; a marketable IOC capped at 200 bps from the mid.
- Fixed stop, `cooldown_hours` after every exit; no entry on a wide book, a venue halt or the bot's
  path stop. Closes are retried, wider each time; an alert after 5 attempts.

## Not a promise

There is no P&L backtest behind these defaults: they are sized to keep losses small while you watch
it on paper, not tuned for profit. Bullet's fees are zero, but the spread and slippage are real.
