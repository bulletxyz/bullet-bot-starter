use super::*;
use crate::history::candles::{Candle, CandleInterval, HistoryNeed, Warmup};

/// What the warmer was handed (its own static: the echo test shares `SEEN`).
static WARMED: Mutex<Vec<Warmup>> = Mutex::new(Vec::new());

/// Asks for 15m bars and keeps the warm-up it is handed.
#[derive(Debug)]
struct Warmer;

impl FromSettings for Warmer {
    fn from_settings(_settings: &str) -> Result<Self, StrategyError> {
        Ok(Warmer)
    }
}

impl Describe for Warmer {
    const NAME: &'static str = "warmer";
    const VERSION: &'static str = "0.1.0";

    fn describe() -> crate::strategy::describe::Descriptor {
        Echo::describe()
    }
}

impl StrategyAdapter for Warmer {
    type Report = EchoReport;

    fn start(&mut self, _view: &View<'_>) -> Result<Vec<Intent>, StrategyError> {
        Ok(Vec::new())
    }

    fn on_event(&mut self, _event: &Event, _view: &View<'_>) -> Vec<Intent> {
        Vec::new()
    }

    fn stop(&mut self, _view: &View<'_>) -> Vec<Intent> {
        Vec::new()
    }

    fn report(&self) -> EchoReport {
        EchoReport { ticks: 0 }
    }

    fn history(&self) -> Option<HistoryNeed> {
        Some(HistoryNeed { interval: CandleInterval::M15, want: 50, need: 20 })
    }

    fn warm_up(&mut self, warmup: Warmup) {
        WARMED.lock().unwrap().push(warmup);
    }
}

use crate::history::candles::MarketHistoryNeed;

/// The need crosses as the strategy said it, and each warm-up comes back as the host sent it; bars
/// the host could not have sent arrive as none, said plainly.
#[test]
fn the_history_need_and_the_warm_up_cross_the_wire() {
    assert!(histories().is_empty(), "nothing asks before init");
    let primary_req =
        wire::history::history_request_to_wire(MarketHistoryNeed::primary(HistoryNeed {
            interval: CandleInterval::M15,
            want: 50,
            need: 20,
        }));
    warm_up_for(
        primary_req.clone(),
        wire::history::warmup_to_wire(&Warmup::Unavailable("early".into())),
    );
    init::<Warmer>("{}").unwrap();
    let reqs = histories();
    assert_eq!(reqs.len(), 1);
    let need = &reqs[0];
    assert!(need.symbol.is_none());
    assert!(matches!(need.interval, w::CandleInterval::M15));
    assert_eq!((need.want, need.need), (50, 20));

    let bar = Candle {
        open_ms: 1_794_397_500_000,
        open: d("75.5"),
        high: d("76.25"),
        low: d("-0.000001"),
        close: d("75.75"),
        volume: d("12.5"),
    };
    let loaded =
        Warmup::Loaded { candles: vec![bar], source: "Binance".into(), now_ms: 1_794_398_400_123 };
    let none = Warmup::Unavailable("no source of past prices is set up".into());
    warm_up_for(primary_req.clone(), wire::history::warmup_to_wire(&loaded));
    warm_up_for(primary_req.clone(), wire::history::warmup_to_wire(&none));
    let mut bad = wire::history::warmup_to_wire(&loaded);
    if let w::PastCandles::Loaded(l) = &mut bad {
        l.candles[0].close.scale = 29;
    }
    warm_up_for(primary_req, bad);
    let warmed = WARMED.lock().unwrap().clone();
    assert_eq!(warmed[..2], [loaded, none], "the early one is dropped");
    assert!(
        matches!(&warmed[2], Warmup::Unavailable(why) if why.contains("did not decode")),
        "{:?}",
        warmed[2]
    );
}

static MULTI_LOG: Mutex<Vec<(Option<String>, CandleInterval, usize)>> = Mutex::new(Vec::new());

#[derive(Debug)]
struct MultiAndStateful {
    saved: Vec<u8>,
}

impl FromSettings for MultiAndStateful {
    fn from_settings(_settings: &str) -> Result<Self, StrategyError> {
        Ok(Self { saved: vec![1, 2, 3] })
    }
}

impl Describe for MultiAndStateful {
    const NAME: &'static str = "multi";
    const VERSION: &'static str = "0.1.0";

    fn describe() -> crate::strategy::describe::Descriptor {
        Echo::describe()
    }
}

impl StrategyAdapter for MultiAndStateful {
    type Report = EchoReport;

    fn start(&mut self, _view: &View<'_>) -> Result<Vec<Intent>, StrategyError> {
        Ok(Vec::new())
    }

    fn on_event(&mut self, _event: &Event, _view: &View<'_>) -> Vec<Intent> {
        Vec::new()
    }

    fn stop(&mut self, _view: &View<'_>) -> Vec<Intent> {
        Vec::new()
    }

    fn report(&self) -> EchoReport {
        EchoReport { ticks: 0 }
    }

    fn market_histories(&self) -> Vec<MarketHistoryNeed> {
        vec![
            MarketHistoryNeed::primary(HistoryNeed {
                interval: CandleInterval::M5,
                want: 30,
                need: 10,
            }),
            MarketHistoryNeed::for_symbol(
                "ETH-USD",
                HistoryNeed { interval: CandleInterval::H1, want: 24, need: 12 },
            ),
        ]
    }

    fn warm_up_market(&mut self, symbol: Option<&str>, need: HistoryNeed, warmup: Warmup) {
        let count = match warmup {
            Warmup::Loaded { candles, .. } => candles.len(),
            Warmup::Unavailable(_) => 0,
        };
        MULTI_LOG.lock().unwrap().push((symbol.map(str::to_string), need.interval, count));
    }

    fn save_state(&self) -> Option<Vec<u8>> {
        Some(self.saved.clone())
    }

    fn load_state(&mut self, bytes: &[u8]) {
        self.saved = bytes.to_vec();
    }
}

#[test]
fn multi_symbol_histories_and_saved_state_round_trip() {
    init::<MultiAndStateful>("{}").unwrap();
    let multi_reqs = histories();
    assert_eq!(multi_reqs.len(), 2);
    assert_eq!(multi_reqs[0].symbol, None);
    assert_eq!(multi_reqs[1].symbol.as_deref(), Some("ETH-USD"));
    for r in multi_reqs {
        warm_up_for(r, wire::history::warmup_to_wire(&Warmup::Unavailable("test".into())));
    }
    assert_eq!(
        MULTI_LOG.lock().unwrap().as_slice(),
        [(None, CandleInterval::M5, 0), (Some("ETH-USD".into()), CandleInterval::H1, 0)]
    );
    assert_eq!(save_state(), Some(vec![1, 2, 3]));
    load_state(b"restored-state");
    assert_eq!(save_state(), Some(b"restored-state".to_vec()));
}
