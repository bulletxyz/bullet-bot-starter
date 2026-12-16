# signal-tilt

A trend filter (hourly fast/slow EMA) on any Bullet perp market that only trades when the outside
signals it reads agree: `fear_greed`, `news_tone` and `ai_score` (the owner maps each name to a
source, e.g. `signals/fear-greed`). A missing or stale signal, or one voting the other way, keeps it
out. Read README.md for the votes, the rules and the defaults.

## Money-safety files

Changes to these files need a failing test first:
- `src/settings.rs`: validation and defaults.
- `src/votes.rs`: how a signal votes and when the gate opens.
- `src/strategy.rs`: entries, the stop, the exits, the cooldown and the close retries (orders
  through `bb_strategy_support::leg`).
