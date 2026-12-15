//! The plugin wrapper on a small fake built-in whose settings say what it asks for on a tick.

use bb_strategy_sdk::testing::{Market, SimHost, d, placed};
use bb_strategy_sdk::{
    CandleInterval, ControlReply, NewOrder, OrderType, Persist, SettingSpec, Side,
};

use super::*;

#[derive(Debug)]
struct Fake {
    symbol: String,
    on_tick: String,
    warmed: usize,
    acks: usize,
    ticks: usize,
    seeded: u64,
}

#[derive(Debug, Clone)]
struct FakeReport(usize);

impl StrategyReport for FakeReport {
    fn headline(&self) -> String {
        format!("{} ticks", self.0)
    }

    fn fields(&self) -> Vec<ReportField> {
        Vec::new()
    }
}

const NEED: HistoryNeed = HistoryNeed { interval: CandleInterval::M1, want: 5, need: 5 };

fn order(symbol: &str) -> Intent {
    Intent::on(
        BULLET,
        ExchangeIntent::Place(NewOrder {
            symbol: symbol.into(),
            side: Side::Buy,
            order_type: OrderType::PostOnly,
            price: d("99"),
            quantity: d("1"),
            client_id: Some("1".into()),
            reduce_only: false,
            protect: None,
        }),
    )
}

impl StrategyAdapter for Fake {
    type Report = FakeReport;

    fn start(&mut self, _view: &View<'_>) -> Result<Vec<Intent>, StrategyError> {
        if self.on_tick == "refuse_start" {
            return Ok(vec![Intent::Shutdown("cannot".into())]);
        }
        Ok(vec![order(&self.symbol)])
    }

    fn on_event(&mut self, event: &Event, _view: &View<'_>) -> Vec<Intent> {
        match event {
            Event::Persisted { result: Ok(()), .. } => {
                self.acks = self.acks.saturating_add(1);
                vec![order(&self.symbol)]
            }
            Event::Tick => {
                self.ticks = self.ticks.saturating_add(1);
                let ack = |id| Persist { key: "k".into(), payload: Value::Null, ack: id };
                match self.on_tick.as_str() {
                    "stand_down" => vec![Intent::StandDown("hard stop".into())],
                    "shutdown" => vec![Intent::Shutdown("fatal".into()), order(&self.symbol)],
                    "persist" => vec![
                        Intent::Persist(ack(None)),
                        Intent::Persist(ack(Some(7))),
                        Intent::Reply { id: 1, reply: ControlReply::Refused("no".into()) },
                    ],
                    "close" => vec![Intent::ClosePosition {
                        id: 1,
                        exchange: BULLET.into(),
                        symbol: self.symbol.clone(),
                    }],
                    "targets" => {
                        vec![Intent::Targets(Vec::<bb_strategy_sdk::targets::Target>::new())]
                    }
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    fn stop(&mut self, _view: &View<'_>) -> Vec<Intent> {
        Vec::new()
    }

    fn report(&self) -> FakeReport {
        FakeReport(self.ticks)
    }

    fn market_histories(&self) -> Vec<MarketHistoryNeed> {
        vec![MarketHistoryNeed::primary(NEED)]
    }

    fn warm_up_market(&mut self, _symbol: Option<&str>, _need: HistoryNeed, _warmup: Warmup) {
        self.warmed = self.warmed.saturating_add(1);
    }
}

impl Describe for Fake {
    const NAME: &'static str = "fake";
    const VERSION: &'static str = "1.0.0";

    fn describe() -> Descriptor {
        let any = bb_strategy_sdk::Range::new(Decimal::ZERO, Decimal::from(10));
        Descriptor {
            settings: vec![
                SettingSpec::decimal("symbol", Decimal::ZERO, any, "market"),
                SettingSpec::decimal("size", Decimal::ONE, any, "size"),
                SettingSpec::decimal("fees.maker_bps", Decimal::ZERO, any, "fee"),
                SettingSpec::decimal("feesx", Decimal::ZERO, any, "not a table under fees"),
            ],
            ..Descriptor::default()
        }
    }
}

impl PluginBuild for Fake {
    const HIDDEN: &'static [&'static str] = &["symbol", "fees"];

    fn build(settings: Map<String, Value>, markets: &[String]) -> Result<Self, StrategyError> {
        let on_tick = settings.get("on_tick").and_then(Value::as_str).unwrap_or("").to_string();
        if on_tick == "bad" {
            return Err(StrategyError("bad settings".into()));
        }
        let symbol = markets.first().cloned().unwrap_or_default();
        Ok(Self { symbol, on_tick, warmed: 0, acks: 0, ticks: 0, seeded: 0 })
    }

    fn seed_client_ids(&mut self, now_ms: u64) {
        self.seeded = now_ms;
    }
}

use bb_strategy_sdk::Decimal;

fn sim(on_tick: &str) -> SimHost<Plugin<Fake>> {
    let settings = serde_json::json!({ "on_tick": on_tick }).to_string();
    let plugin = Plugin::<Fake>::from_settings(&settings).unwrap();
    SimHost::new(plugin, Market::new("ETH-USD", "99", "101", 1_800_000_000_000))
}

#[test]
fn the_descriptor_leaves_out_the_hosts_and_the_switching_settings() {
    let paths: Vec<String> =
        Plugin::<Fake>::describe().settings.into_iter().map(|s| s.path).collect();
    assert_eq!(paths, ["size", "feesx"]);
    assert_eq!(<Plugin<Fake> as Describe>::NAME, "fake");
    assert!(hidden(&["fees"], "fees.maker_bps") && !hidden(&["fees"], "feesx"));
}

#[test]
fn settings_are_checked_at_init_on_the_probe_market() {
    assert!(Plugin::<Fake>::from_settings(r#"{"on_tick":"bad"}"#).is_err());
    assert!(Plugin::<Fake>::from_settings("[1]").is_err());
    let plugin = Plugin::<Fake>::from_settings("").unwrap();
    assert_eq!(plugin.inner().symbol, PROBE_SYMBOL);
}

#[test]
fn the_start_rebuilds_on_the_instances_market_and_keeps_the_warm_up() {
    let mut sim = sim("");
    let warmup = Warmup::Unavailable("test".into());
    sim.strategy.warm_up_market(None, NEED, warmup);
    let sent = sim.start().unwrap();
    assert_eq!(placed(&sent)[0].symbol, "ETH-USD");
    assert_eq!(sim.strategy.inner().symbol, "ETH-USD");
    assert_eq!(sim.strategy.inner().warmed, 1, "the loaded candles reach the rebuilt strategy");
    assert_eq!(sim.strategy.inner().seeded, 1_800_000_000_000, "ids seeded from the bot's clock");
}

#[test]
fn a_shutdown_at_start_refuses_the_start() {
    assert!(sim("refuse_start").start().is_err());
}

#[test]
fn a_stand_down_holds_the_strategys_own_stop_and_says_why() {
    let mut sim = sim("stand_down");
    sim.start().unwrap();
    assert!(sim.send(&Event::Tick).is_empty());
    assert_eq!(sim.strategy.held(), Some("hard stop"));
    assert_eq!(sim.strategy.report().headline(), "Stopped: hard stop");
    sim.send(&Event::Tick);
    assert_eq!(sim.strategy.inner().ticks, 2, "events still reach it");
}

#[test]
fn a_shutdown_cancels_flattens_and_stops_everything() {
    let mut sim = sim("shutdown");
    sim.start().unwrap();
    sim.market.main_mut().unwrap().position = d("2");
    let sent = sim.send(&Event::Tick);
    assert_eq!(
        sent,
        vec![
            Intent::on(BULLET, ExchangeIntent::CancelAll(None)),
            Intent::on(BULLET, ExchangeIntent::Flatten(vec!["ETH-USD".into()])),
        ],
        "nothing after the shutdown goes out"
    );
    assert!(sim.send(&Event::Tick).is_empty());
    assert_eq!(sim.strategy.inner().ticks, 1);
    assert_eq!(sim.stop(), vec![Intent::on(BULLET, ExchangeIntent::CancelAll(None))]);
}

#[test]
fn hedged_targets_are_a_shutdown() {
    let mut sim = sim("targets");
    sim.start().unwrap();
    let sent = sim.send(&Event::Tick);
    assert_eq!(sent, vec![Intent::on(BULLET, ExchangeIntent::CancelAll(None))]);
    assert!(sim.strategy.held().is_some());
}

#[test]
fn an_acked_persist_is_answered_at_once_and_the_rest_dropped() {
    let mut sim = sim("persist");
    sim.start().unwrap();
    let sent = sim.send(&Event::Tick);
    assert_eq!(sim.strategy.inner().acks, 1);
    assert_eq!(placed(&sent).len(), 1, "what the strategy did on the ack goes out");
    assert!(!sent.iter().any(|i| matches!(i, Intent::Persist(_) | Intent::Reply { .. })));
}

#[test]
fn a_close_position_is_a_flatten() {
    let mut sim = sim("close");
    sim.start().unwrap();
    let sent = sim.send(&Event::Tick);
    assert_eq!(sent, vec![Intent::on(BULLET, ExchangeIntent::Flatten(vec!["ETH-USD".into()]))]);
}

#[test]
fn the_stop_always_cancels() {
    let mut sim = sim("");
    sim.start().unwrap();
    assert_eq!(sim.stop(), vec![Intent::on(BULLET, ExchangeIntent::CancelAll(None))]);
}

#[test]
fn first_market_settings_name_the_instances_market() {
    let text = on_first_market(Map::new(), &["SOL-USD".into()]).unwrap();
    assert_eq!(text, r#"{"symbol":"SOL-USD"}"#);
    assert!(on_first_market(Map::new(), &[]).is_err());
}
