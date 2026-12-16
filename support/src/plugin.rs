//! A built-in strategy run as a plugin (a `bb:strategy` component): [`Plugin`] wraps it so it keeps
//! the plugin rules without a change to how the bot runs it natively.
//!
//! - **The market is the instance's.** A plugin is never handed the instance's `symbol` setting: it
//!   trades the Bullet markets its view shows, the instance's market first. The wrapped strategy is
//!   built once from the settings with a placeholder market ([`PROBE_SYMBOL`]) to check them at
//!   `init`, and again at `start` with the markets the view shows; the past candles loaded in
//!   between are handed to the rebuilt one.
//! - **Only what the world carries.** `Persist` and `Reply` are dropped (an acked `Persist` is
//!   answered `Persisted(Ok)` at once: nothing is kept across a restart), `SetLimits` is dropped,
//!   `ClosePosition` becomes a `Flatten` of that market, and `StandDown` holds the strategy's own
//!   stop (its report says why) without the bot's hold. `Shutdown`, which faults a plugin, cancels
//!   its orders, flattens every market it holds a position in and stops: nothing more is sent.
//! - **Settings a plugin doesn't declare.** The bot fills every declared setting with its default,
//!   so a setting whose presence switches something on (a fixed range, a fee floor) is left out of
//!   the plugin's descriptor ([`PluginBuild::HIDDEN`]); the built-in derives it as when omitted.

use bb_strategy_sdk::{
    BULLET, Describe, Descriptor, Event, ExchangeIntent, FromSettings, HistoryNeed, Intent,
    MarketHistoryNeed, PaperInputs, ReportField, SettingKind, StrategyAdapter, StrategyError,
    StrategyReport, View, Warmup,
};
use serde_json::{Map, Value};

/// The market a build trades before any view shows the instance's: only to check the settings.
pub const PROBE_SYMBOL: &str = "BTC-USD";

/// How many times an acked `Persist` may be answered within one call: a strategy that persists
/// on every answer can't loop for ever.
const MAX_ACK_ROUNDS: u8 = 4;

/// A built-in that runs as a plugin.
pub trait PluginBuild: StrategyAdapter + Describe + Sized {
    /// Setting paths (and the tables under them) the plugin does not declare: the host's (the
    /// market) and those whose default would switch an option on.
    const HIDDEN: &'static [&'static str] = &["exchange", "symbol"];

    /// Built from the owner's settings (the plugin's own table, defaults filled in) and the Bullet
    /// markets the instance trades, its own first. At `init` the markets are `[PROBE_SYMBOL]`.
    ///
    /// # Errors
    /// Settings it can't run with.
    fn build(settings: Map<String, Value>, markets: &[String]) -> Result<Self, StrategyError>;

    /// Seed its client ids from the bot's clock: a component has none, so a built-in that seeds
    /// them in `new` from the wall clock would start at the same id on every run.
    fn seed_client_ids(&mut self, _now_ms: u64) {}

    /// The plugin's descriptor: the built-in's, without [`Self::HIDDEN`].
    fn plugin_descriptor() -> Descriptor {
        let mut descriptor = Self::describe();
        descriptor.settings.retain(|s| !hidden(Self::HIDDEN, &s.path));
        descriptor
    }
}

/// Whether `path` is one of `list` or under one of them.
#[must_use]
pub fn hidden(list: &[&str], path: &str) -> bool {
    list.iter()
        .any(|h| path == *h || path.strip_prefix(h).is_some_and(|rest| rest.starts_with('.')))
}

/// `settings` with `symbol` set to the first of `markets`, as JSON text: how a single-market
/// built-in is built on the instance's market.
///
/// # Errors
/// No market.
pub fn on_first_market(
    mut settings: Map<String, Value>,
    markets: &[String],
) -> Result<String, StrategyError> {
    let market = markets
        .first()
        .ok_or_else(|| StrategyError("the instance trades no Bullet market".into()))?;
    settings.insert("symbol".into(), Value::String(market.clone()));
    Ok(Value::Object(settings).to_string())
}

/// The settings the bot hands a plugin the owner set nothing for: every declared setting that is
/// not required, at its dotted path, with its default as the bot writes it (a decimal as text, an
/// int as a number, a flag as a bool, a choice as its name). For a plugin's tests.
#[must_use]
pub fn default_settings(descriptor: &Descriptor) -> Map<String, Value> {
    let mut table = Map::new();
    for spec in descriptor.settings.iter().filter(|s| !s.required) {
        let d = spec.default;
        let value = match &spec.kind {
            SettingKind::Decimal => Value::String(d.normalize().to_string()),
            SettingKind::Int => Value::from(i64::try_from(d.trunc().mantissa()).unwrap_or(0)),
            SettingKind::Flag => Value::Bool(!d.is_zero()),
            SettingKind::Choice(choices) => {
                let i = usize::try_from(d.trunc().mantissa()).unwrap_or(0);
                Value::String(choices.get(i).cloned().unwrap_or_default())
            }
            SettingKind::Text(text) => Value::String(text.clone()),
            SettingKind::Words(words) => {
                Value::Array(words.iter().cloned().map(Value::String).collect())
            }
        };
        let mut at = &mut table;
        let mut parts = spec.path.split('.').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                at.entry(part.to_string()).or_insert(value);
                break;
            }
            let next = at.entry(part.to_string()).or_insert_with(|| Value::Object(Map::new()));
            let Value::Object(next) = next else { break };
            at = next;
        }
    }
    table
}

/// A built-in `S` as a plugin. See the module.
pub struct Plugin<S> {
    settings: Map<String, Value>,
    inner: S,
    /// The past candles loaded before `start`, for the strategy rebuilt there.
    warmups: Vec<(Option<String>, HistoryNeed, Warmup)>,
    /// Why the strategy stood down or shut down, for the report.
    held: Option<String>,
    /// Shut down: nothing more goes to the strategy.
    halted: bool,
}

impl<S: std::fmt::Debug> std::fmt::Debug for Plugin<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Plugin")
            .field("inner", &self.inner)
            .field("held", &self.held)
            .field("halted", &self.halted)
            .finish_non_exhaustive()
    }
}

impl<S> Plugin<S> {
    /// The wrapped strategy.
    pub const fn inner(&self) -> &S {
        &self.inner
    }

    /// Why it stood down or shut down, if it did.
    pub fn held(&self) -> Option<&str> {
        self.held.as_deref()
    }
}

impl<S: PluginBuild> Plugin<S> {
    /// The intents of one call as the world carries them (see the module).
    fn carry(&mut self, intents: Vec<Intent>, view: &View<'_>, depth: u8) -> Vec<Intent> {
        let mut out = Vec::with_capacity(intents.len());
        for intent in intents {
            if self.halted {
                break;
            }
            match intent {
                Intent::Persist(p) => {
                    if let Some(id) = p.ack.filter(|_| depth < MAX_ACK_ROUNDS) {
                        let done = Event::Persisted { id, result: Ok(()) };
                        let more = self.inner.on_event(&done, view);
                        out.extend(self.carry(more, view, depth.saturating_add(1)));
                    }
                }
                Intent::Reply { .. } | Intent::SetLimits(_) => {}
                Intent::ClosePosition { exchange, symbol, .. } => {
                    out.push(Intent::on(&exchange, ExchangeIntent::Flatten(vec![symbol])));
                }
                Intent::StandDown(why) => self.held = Some(why),
                Intent::Shutdown(why) => {
                    out.extend(halt(view));
                    self.held = Some(why);
                    self.halted = true;
                }
                Intent::Targets(_) => {
                    out.extend(halt(view));
                    self.held = Some("asked for hedged targets, which a plugin can't".into());
                    self.halted = true;
                }
                other => out.push(other),
            }
        }
        out
    }
}

/// A plugin's stop: cancel its orders, flatten what it holds on Bullet.
fn halt(view: &View<'_>) -> Vec<Intent> {
    let mut out = vec![Intent::on(BULLET, ExchangeIntent::CancelAll(None))];
    let held: Vec<String> = view
        .exchange(BULLET)
        .map(|e| {
            e.markets.iter().filter(|m| !m.position.is_zero()).map(|m| m.symbol.clone()).collect()
        })
        .unwrap_or_default();
    if !held.is_empty() {
        out.push(Intent::on(BULLET, ExchangeIntent::Flatten(held)));
    }
    out
}

fn markets(view: &View<'_>) -> Vec<String> {
    view.exchange(BULLET)
        .map(|e| e.markets.iter().map(|m| m.symbol.clone()).collect())
        .unwrap_or_default()
}

impl<S: PluginBuild> FromSettings for Plugin<S> {
    fn from_settings(settings: &str) -> Result<Self, StrategyError> {
        let settings = if settings.trim().is_empty() {
            Map::new()
        } else {
            match serde_json::from_str(settings) {
                Ok(Value::Object(map)) => map,
                Ok(_) => return Err(StrategyError(format!("{} settings: not a table", S::NAME))),
                Err(e) => return Err(StrategyError(format!("{} settings: {e}", S::NAME))),
            }
        };
        let inner = S::build(settings.clone(), &[PROBE_SYMBOL.to_string()])?;
        Ok(Self { settings, inner, warmups: Vec::new(), held: None, halted: false })
    }
}

impl<S: PluginBuild> Describe for Plugin<S> {
    const NAME: &'static str = S::NAME;
    const VERSION: &'static str = S::VERSION;

    fn describe() -> Descriptor {
        S::plugin_descriptor()
    }
}

impl<S: PluginBuild> StrategyAdapter for Plugin<S> {
    type Report = PluginReport<S::Report>;

    fn start(&mut self, view: &View<'_>) -> Result<Vec<Intent>, StrategyError> {
        let markets = markets(view);
        if markets.is_empty() {
            return Err(StrategyError(format!("{}: the view shows no Bullet market", S::NAME)));
        }
        let mut inner = S::build(self.settings.clone(), &markets)?;
        inner.seed_client_ids(view.now_ms);
        let wanted = inner.market_histories();
        for (symbol, need, warmup) in &self.warmups {
            if wanted.iter().any(|w| w.symbol == *symbol && w.need == *need) {
                inner.warm_up_market(symbol.as_deref(), *need, warmup.clone());
            }
        }
        self.inner = inner;
        let out = self.inner.start(view)?;
        if let Some(why) = out.iter().find_map(|i| match i {
            Intent::Shutdown(why) => Some(why.clone()),
            _ => None,
        }) {
            return Err(StrategyError(why));
        }
        Ok(self.carry(out, view, 0))
    }

    fn on_event(&mut self, event: &Event, view: &View<'_>) -> Vec<Intent> {
        if self.halted {
            return Vec::new();
        }
        let out = self.inner.on_event(event, view);
        self.carry(out, view, 0)
    }

    fn stop(&mut self, view: &View<'_>) -> Vec<Intent> {
        if self.halted {
            return vec![Intent::on(BULLET, ExchangeIntent::CancelAll(None))];
        }
        let out = self.inner.stop(view);
        let mut out = self.carry(out, view, 0);
        let cancels = out
            .iter()
            .any(|i| matches!(i, Intent::On { intent: ExchangeIntent::CancelAll(_), .. }));
        if !cancels {
            out.push(Intent::on(BULLET, ExchangeIntent::CancelAll(None)));
        }
        out
    }

    fn report(&self) -> PluginReport<S::Report> {
        PluginReport { inner: self.inner.report(), held: self.held.clone() }
    }

    fn market_histories(&self) -> Vec<MarketHistoryNeed> {
        self.inner.market_histories()
    }

    fn warm_up_market(&mut self, symbol: Option<&str>, need: HistoryNeed, warmup: Warmup) {
        self.warmups.push((symbol.map(str::to_owned), need, warmup.clone()));
        self.inner.warm_up_market(symbol, need, warmup);
    }
}

/// The wrapped strategy's report, and why it stopped when it did.
#[derive(Debug, Clone)]
pub struct PluginReport<R> {
    pub inner: R,
    pub held: Option<String>,
}

impl<R: StrategyReport> StrategyReport for PluginReport<R> {
    fn headline(&self) -> String {
        match &self.held {
            Some(why) => crate::clip(&format!("Stopped: {why}"), crate::MAX_REPORT_TEXT),
            None => self.inner.headline(),
        }
    }

    fn fields(&self) -> Vec<ReportField> {
        let mut fields = self.inner.fields();
        if let Some(why) = &self.held {
            fields.push(ReportField::text("stopped", crate::clip(why, crate::MAX_REPORT_TEXT)));
        }
        fields
    }

    fn paper_inputs(&self) -> Option<PaperInputs> {
        self.inner.paper_inputs()
    }

    fn briefing_lines(&self) -> Vec<String> {
        self.inner.briefing_lines()
    }
}

#[cfg(test)]
#[path = "plugin_tests.rs"]
mod tests;
