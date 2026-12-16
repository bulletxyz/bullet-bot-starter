//! Money-safety and behavior tests for `vol-breakout` on the SDK's simulated host.

use bb_strategy_sdk::testing::{Market, SimHost, book, d, fill_of, on_bullet, placed};
use bb_strategy_sdk::{
    Alert, Candle, Event, Intent, OrderType, Side, StrategyAdapter, StrategyReport, Warmup,
};

use super::*;

const START: u64 = 1_800_000_000_000;
const SYM: &str = "ETH-USD";

fn channel_candles(count: usize, high: &str, low: &str) -> Vec<Candle> {
    (0..count)
        .map(|i| Candle {
            open_ms: START.saturating_sub(
                u64::try_from(count.saturating_sub(i)).unwrap_or(0).saturating_mul(900_000),
            ),
            open: d(low),
            high: d(high),
            low: d(low),
            close: d(low),
            volume: d("10"),
        })
        .collect()
}

fn host_with(settings: VolBreakoutSettings, bid: &str, ask: &str) -> SimHost<VolBreakout> {
    let mut market = Market::new(SYM, bid, ask, START);
    market.main_mut().unwrap().facts.step_size = Some(d("0.01"));
    market.main_mut().unwrap().facts.tick_size = Some(d("0.01"));
    SimHost::new(VolBreakout::new(settings).unwrap(), market)
}

#[test]
fn settings_validation_enforces_bounds() {
    assert!(VolBreakoutSettings::default().validate().is_ok());
    assert!(VolBreakoutSettings { lookback_bars: 3, ..Default::default() }.validate().is_err());
    assert!(
        VolBreakoutSettings { stop_loss_pct: d("0"), ..Default::default() }.validate().is_err()
    );
    assert!(
        VolBreakoutSettings { interval: "3m".into(), ..Default::default() }.validate().is_err()
    );
}

#[test]
fn enters_on_channel_breakout_and_trails_out_with_profit() {
    let settings = VolBreakoutSettings {
        lookback_bars: 5,
        breakout_buffer_bps: d("10"), // 0.1% above 100 -> 100.10
        trade_usd: d("100"),
        stop_loss_pct: d("1"),
        trailing_stop_pct: d("1.5"),
        take_profit_pct: d("0"),
        cooldown_mins: 10,
        ..Default::default()
    };
    let mut sim = host_with(settings, "99.95", "100.05");
    sim.strategy.warm_up(Warmup::Loaded {
        candles: channel_candles(5, "100", "95"),
        source: "test".into(),
        now_ms: START,
    });
    // Mid 100.00 is below 100.10 trigger -> no entry.
    let start = sim.start().unwrap();
    assert!(placed(&start).is_empty());
    assert!(
        start
            .iter()
            .any(|i| matches!(i, Intent::Notify(Alert::Resolve { key }) if key == ALERT_CLOSE))
    );

    // Price breaks out to 100.20 >= 100.10 -> buys $100 IOC (0.99 ETH).
    sim.market.set_book(Some(book("100.15", "100.25", "50")));
    let sent = sim.send(&on_bullet(SYM, MarketEvent::Book));
    let orders = placed(&sent);
    assert_eq!(orders.len(), 1);
    assert_eq!(orders[0].side, Side::Buy);
    assert_eq!(orders[0].order_type, OrderType::Market);
    assert!(!orders[0].reduce_only);
    assert_eq!(orders[0].quantity, d("0.99"));

    sim.send(&fill_of(orders[0]));
    sim.market.main_mut().unwrap().avg_entry = Some(d("100.2"));

    // Price rallies to 104.0 -> updates peak_favorable to 104.0, stays in trade.
    sim.market.set_book(Some(book("103.95", "104.05", "50")));
    assert!(placed(&sim.send(&on_bullet(SYM, MarketEvent::Book))).is_empty());
    assert_eq!(sim.strategy.report().peak_favorable, Some(d("104")));

    // Pullback to 102.3 (-1.63% off 104.0 peak >= 1.5% trailing stop) -> reduce-only sell!
    sim.market.set_book(Some(book("102.25", "102.35", "50")));
    let exit = sim.send(&on_bullet(SYM, MarketEvent::Book));
    let exit_orders = placed(&exit);
    assert_eq!(exit_orders.len(), 1);
    assert_eq!(exit_orders[0].side, Side::Sell);
    assert!(exit_orders[0].reduce_only);
    assert_eq!(exit_orders[0].quantity, d("0.99"));
    assert_eq!(sim.strategy.report().headline(), "Exiting ETH-USD breakout (trailing stop)");

    // Fill exit -> inside cooldown must NOT re-enter even though still above 100.10!
    sim.send(&fill_of(exit_orders[0]));
    sim.market.main_mut().unwrap().avg_entry = None;
    sim.market.now_ms = START + 5 * MS_PER_MIN;
    assert!(placed(&sim.send(&Event::Tick)).is_empty());
}

#[test]
fn fixed_stop_loss_exits_failed_breakout() {
    let settings = VolBreakoutSettings {
        lookback_bars: 5,
        breakout_buffer_bps: d("0"),
        trade_usd: d("100"),
        stop_loss_pct: d("1"),
        trailing_stop_pct: d("0"),
        take_profit_pct: d("5"),
        ..Default::default()
    };
    let mut sim = host_with(settings, "99.95", "100.05");
    sim.strategy.warm_up(Warmup::Loaded {
        candles: channel_candles(5, "100", "95"),
        source: "test".into(),
        now_ms: START,
    });
    sim.market.main_mut().unwrap().position = d("1");
    sim.market.main_mut().unwrap().avg_entry = Some(d("100"));
    assert!(placed(&sim.start().unwrap()).is_empty());

    // Fails back down to 98.8 (-1.2% <= -1% SL) -> reduce-only stop-loss exit.
    sim.market.set_book(Some(book("98.75", "98.85", "50")));
    let sl = sim.send(&on_bullet(SYM, MarketEvent::Book));
    assert_eq!(placed(&sl).len(), 1);
    assert!(placed(&sl)[0].reduce_only);
    assert_eq!(sim.strategy.report().headline(), "Exiting ETH-USD breakout (stop loss)");
    let sl_cid = placed(&sl)[0].client_id.as_deref().expect("exit client_id");
    assert!(sl_cid.parse::<u64>().is_ok(), "non-u64 exit client_id: {sl_cid}");
}

#[test]
fn entry_client_id_is_decimal_u64() {
    let mut sim = host_with(
        VolBreakoutSettings {
            lookback_bars: 5,
            breakout_buffer_bps: d("10"),
            trade_usd: d("100"),
            stop_loss_pct: d("1"),
            ..Default::default()
        },
        "99.95",
        "100.05",
    );
    sim.strategy.warm_up(Warmup::Loaded {
        candles: channel_candles(5, "100", "95"),
        source: "test".into(),
        now_ms: START,
    });
    sim.start().unwrap();
    sim.market.set_book(Some(book("100.15", "100.25", "50")));
    let sent = sim.send(&on_bullet(SYM, MarketEvent::Book));
    let orders = placed(&sent);
    assert_eq!(orders.len(), 1);
    let cid = orders[0].client_id.as_deref().expect("entry client_id");
    assert!(cid.parse::<u64>().is_ok(), "non-u64 entry client_id: {cid}");
    assert!(bb_strategy_support::is_own(cid));
}

#[test]
fn defaults_are_conservative_for_a_taker_paying_the_spread() {
    let s = VolBreakoutSettings::default();
    assert_eq!(
        (s.breakout_buffer_bps, s.cooldown_mins, s.slippage_bps, s.max_spread_bps),
        (d("10"), 60, d("10"), d("20"))
    );
    assert!(
        VolBreakoutSettings { max_spread_bps: d("0"), ..Default::default() }.validate().is_err()
    );
    assert!(VolBreakoutSettings { cooldown_mins: 0, ..Default::default() }.validate().is_err());
}

#[test]
fn a_wide_spread_blocks_the_breakout_entry() {
    let settings =
        VolBreakoutSettings { lookback_bars: 5, trade_usd: d("100"), ..Default::default() };
    let mut sim = host_with(settings, "99.95", "100.05");
    sim.strategy.warm_up(Warmup::Loaded {
        candles: channel_candles(5, "100", "95"),
        source: "test".into(),
        now_ms: START,
    });
    sim.start().unwrap();
    // Mid 100.5 clears the channel, but the book is 1% wide.
    sim.market.set_book(Some(book("100", "101", "50")));
    assert!(placed(&sim.send(&on_bullet(SYM, MarketEvent::Book))).is_empty());
    sim.market.set_book(Some(book("100.45", "100.55", "50")));
    assert_eq!(placed(&sim.send(&on_bullet(SYM, MarketEvent::Book))).len(), 1);
}
