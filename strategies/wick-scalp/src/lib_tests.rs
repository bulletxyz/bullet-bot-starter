//! Money-safety and behavior tests for `wick-scalp` on the SDK's simulated host.

use bb_strategy_sdk::testing::{Market, SimHost, book, d, fill_of, on_bullet, placed};
use bb_strategy_sdk::{
    Alert, Candle, Event, Intent, OrderType, Side, StrategyAdapter, StrategyReport, Warmup,
};

use super::*;

const START: u64 = 1_800_000_000_000;
const SYM: &str = "SOL-USD";

fn warm_candles(count: usize, close: &str) -> Vec<Candle> {
    (0..count)
        .map(|i| Candle {
            open_ms: START.saturating_sub(
                u64::try_from(count.saturating_sub(i)).unwrap_or(0).saturating_mul(300_000),
            ),
            open: d(close),
            high: d(close),
            low: d(close),
            close: d(close),
            volume: d("10"),
        })
        .collect()
}

fn host_with(settings: WickScalpSettings, bid: &str, ask: &str) -> SimHost<WickScalp> {
    let mut market = Market::new(SYM, bid, ask, START);
    market.main_mut().unwrap().facts.step_size = Some(d("0.01"));
    market.main_mut().unwrap().facts.tick_size = Some(d("0.01"));
    SimHost::new(WickScalp::new(settings).unwrap(), market)
}

#[test]
fn settings_validation_guards_bounds() {
    assert!(WickScalpSettings::default().validate().is_ok());
    assert!(WickScalpSettings { ma_period: 2, ..Default::default() }.validate().is_err());
    assert!(WickScalpSettings { wick_pct: d("0"), ..Default::default() }.validate().is_err());
    assert!(WickScalpSettings { stop_loss_pct: d("0"), ..Default::default() }.validate().is_err());
    assert!(WickScalpSettings { interval: "2m".into(), ..Default::default() }.validate().is_err());
}

#[test]
fn fades_downward_wick_and_exits_on_mean_reversion_with_cooldown() {
    let settings = WickScalpSettings {
        ma_period: 5,
        wick_pct: d("1"),
        trade_usd: d("100"),
        take_profit_pct: d("2"),
        stop_loss_pct: d("1"),
        max_hold_mins: 30,
        cooldown_mins: 5,
        ..Default::default()
    };
    let mut sim = host_with(settings, "99.95", "100.05");
    sim.strategy.warm_up(Warmup::Loaded {
        candles: warm_candles(5, "100"),
        source: "test".into(),
        now_ms: START,
    });
    // At SMA 100, mid 100 -> no trade.
    let start = sim.start().unwrap();
    assert!(placed(&start).is_empty());
    assert!(
        start
            .iter()
            .any(|i| matches!(i, Intent::Notify(Alert::Resolve { key }) if key == ALERT_CLOSE))
    );

    // Sharp downward wick to 98.5 (-1.5% <= -1%) -> buys $100 IOC (1.01 SOL).
    sim.market.set_book(Some(book("98.45", "98.55", "100")));
    let sent = sim.send(&on_bullet(SYM, MarketEvent::Book));
    let orders = placed(&sent);
    assert_eq!(orders.len(), 1);
    assert_eq!(orders[0].side, Side::Buy);
    assert_eq!(orders[0].order_type, OrderType::Market);
    assert!(!orders[0].reduce_only);
    assert_eq!(orders[0].quantity, d("1.01"));

    // Fill entry at 98.5.
    sim.send(&fill_of(orders[0]));
    sim.market.main_mut().unwrap().avg_entry = Some(d("98.5"));

    // Reverts to SMA (100.0) -> reduce-only sell exit!
    sim.market.set_book(Some(book("99.95", "100.05", "100")));
    let exit = sim.send(&on_bullet(SYM, MarketEvent::Book));
    let exit_orders = placed(&exit);
    assert_eq!(exit_orders.len(), 1);
    assert_eq!(exit_orders[0].side, Side::Sell);
    assert!(exit_orders[0].reduce_only);
    assert_eq!(exit_orders[0].quantity, d("1.01"));
    assert_eq!(sim.strategy.report().headline(), "Exiting SOL-USD scalp (mean revert)");

    // Fill exit -> flat; inside 5-min cooldown must NOT re-enter even on another wick.
    sim.send(&fill_of(exit_orders[0]));
    sim.market.main_mut().unwrap().avg_entry = None;
    sim.market.now_ms = START + 2 * MS_PER_MIN;
    sim.market.set_book(Some(book("98.45", "98.55", "100")));
    assert!(placed(&sim.send(&on_bullet(SYM, MarketEvent::Book))).is_empty());

    // After 5-min cooldown expires -> enters again!
    sim.market.now_ms = START + 6 * MS_PER_MIN;
    assert_eq!(placed(&sim.send(&Event::Tick)).len(), 1);
}

#[test]
fn exits_on_stop_loss_and_time_stop() {
    let settings = WickScalpSettings {
        ma_period: 5,
        wick_pct: d("1"),
        trade_usd: d("100"),
        take_profit_pct: d("2"),
        stop_loss_pct: d("1"),
        max_hold_mins: 15,
        cooldown_mins: 1,
        ..Default::default()
    };
    let mut sim = host_with(settings, "98.95", "99.05");
    sim.strategy.warm_up(Warmup::Loaded {
        candles: warm_candles(5, "100"),
        source: "test".into(),
        now_ms: START,
    });
    sim.market.main_mut().unwrap().position = d("1");
    sim.market.main_mut().unwrap().avg_entry = Some(d("99"));
    assert!(placed(&sim.start().unwrap()).is_empty());

    // Stop loss at -1.2% below 99 -> exits reduce-only.
    sim.market.set_book(Some(book("97.75", "97.85", "100")));
    let sl = sim.send(&on_bullet(SYM, MarketEvent::Book));
    assert_eq!(placed(&sl).len(), 1);
    assert!(placed(&sl)[0].reduce_only);
    assert_eq!(sim.strategy.report().headline(), "Exiting SOL-USD scalp (stop loss)");

    // Close and open a fresh position to verify max_hold_mins time stop.
    sim.send(&fill_of(placed(&sl)[0]));
    sim.market.main_mut().unwrap().position = d("1");
    sim.market.main_mut().unwrap().avg_entry = Some(d("99"));
    sim.market.set_book(Some(book("99.15", "99.25", "100")));
    sim.send(&Event::Tick); // records opened_ms
    sim.market.now_ms = START + 16 * MS_PER_MIN;
    let ts = sim.send(&Event::Tick);
    assert_eq!(placed(&ts).len(), 1);
    assert!(placed(&ts)[0].reduce_only);
    assert_eq!(sim.strategy.report().headline(), "Exiting SOL-USD scalp (time stop)");
    let ts_cid = placed(&ts)[0].client_id.as_deref().expect("exit client_id");
    assert!(ts_cid.parse::<u64>().is_ok(), "non-u64 exit client_id: {ts_cid}");
}

#[test]
fn entry_client_id_is_decimal_u64() {
    let mut sim = host_with(
        WickScalpSettings {
            ma_period: 5,
            wick_pct: d("1"),
            trade_usd: d("100"),
            stop_loss_pct: d("1"),
            ..Default::default()
        },
        "99.95",
        "100.05",
    );
    sim.strategy.warm_up(Warmup::Loaded {
        candles: warm_candles(5, "100"),
        source: "test".into(),
        now_ms: START,
    });
    sim.start().unwrap();
    sim.market.set_book(Some(book("98.45", "98.55", "100")));
    let sent = sim.send(&on_bullet(SYM, MarketEvent::Book));
    let orders = placed(&sent);
    assert_eq!(orders.len(), 1);
    let cid = orders[0].client_id.as_deref().expect("entry client_id");
    assert!(cid.parse::<u64>().is_ok(), "non-u64 entry client_id: {cid}");
    assert!(bb_strategy_support::is_own(cid));
}

#[test]
fn defaults_are_conservative_for_a_taker_paying_the_spread() {
    let s = WickScalpSettings::default();
    assert_eq!(
        (s.wick_pct, s.cooldown_mins, s.slippage_bps, s.max_spread_bps),
        (d("1"), 30, d("10"), d("20"))
    );
    assert!(s.take_profit_pct >= s.stop_loss_pct, "a win at least the size of a loss");
    assert!(WickScalpSettings { max_spread_bps: d("0"), ..Default::default() }.validate().is_err());
    assert!(WickScalpSettings { cooldown_mins: 0, ..Default::default() }.validate().is_err());
}

#[test]
fn a_wide_spread_blocks_the_scalp_entry() {
    let settings = WickScalpSettings {
        ma_period: 5,
        wick_pct: d("1"),
        trade_usd: d("100"),
        ..Default::default()
    };
    let mut sim = host_with(settings, "99.95", "100.05");
    sim.strategy.warm_up(Warmup::Loaded {
        candles: warm_candles(5, "100"),
        source: "test".into(),
        now_ms: START,
    });
    sim.start().unwrap();
    // Mid 98.5 is a wick, but the book is 1% wide.
    sim.market.set_book(Some(book("98", "99", "100")));
    assert!(placed(&sim.send(&on_bullet(SYM, MarketEvent::Book))).is_empty());
    sim.market.set_book(Some(book("98.45", "98.55", "100")));
    assert_eq!(placed(&sim.send(&on_bullet(SYM, MarketEvent::Book))).len(), 1);
}
