//! Money-safety and behavior tests for `dip-buy-dca` on the SDK's simulated host.

use bb_strategy_sdk::testing::{Market, SimHost, book, d, fill_of, on_bullet, outcome, placed};
use bb_strategy_sdk::{
    Candle, Event, Intent, Order, OrderStatus, OrderType, Side, StrategyAdapter, StrategyReport,
    Warmup,
};

use super::*;

const START: u64 = 1_800_000_000_000;
const SYM: &str = "BTC-USD";

fn host_with(settings: DipBuyDcaSettings, bid: &str, ask: &str) -> SimHost<DipBuyDca> {
    let mut market = Market::new(SYM, bid, ask, START);
    market.main_mut().unwrap().facts.step_size = Some(d("0.001"));
    market.main_mut().unwrap().facts.tick_size = Some(d("0.1"));
    SimHost::new(DipBuyDca::new(settings).unwrap(), market)
}

fn book_event() -> Event {
    on_bullet(SYM, MarketEvent::Book)
}

#[test]
fn settings_validation_rejects_unsafe_or_inert_configurations() {
    assert!(DipBuyDcaSettings::default().validate().is_ok());
    assert!(
        DipBuyDcaSettings { dip_pct: d("0"), interval_hours: 0, ..Default::default() }
            .validate()
            .is_err()
    );
    assert!(
        DipBuyDcaSettings { buy_usd: d("300"), max_usd: d("200"), ..Default::default() }
            .validate()
            .is_err()
    );
    assert!(DipBuyDcaSettings { stop_loss_pct: d("95"), ..Default::default() }.validate().is_err());
    assert!(DipBuyDcaSettings { slippage_bps: d("250"), ..Default::default() }.validate().is_err());
}

#[test]
fn warms_up_rolling_high_and_buys_dip_with_cooldown_and_max_usd_cap() {
    let settings = DipBuyDcaSettings {
        dip_pct: d("3"),
        interval_hours: 0,
        buy_usd: d("100"),
        max_usd: d("150"),
        take_profit_pct: d("0"),
        stop_loss_pct: d("0"),
        cooldown_mins: 60,
        ..Default::default()
    };
    let mut sim = host_with(settings, "99.9", "100.1");
    sim.strategy.warm_up(Warmup::Loaded {
        candles: vec![Candle {
            open_ms: START - MS_PER_HOUR,
            open: d("100"),
            high: d("105"),
            low: d("99"),
            close: d("100"),
            volume: d("10"),
        }],
        source: "test".into(),
        now_ms: START,
    });
    // Mid is 100 vs warmed high 105 -> drawdown is 4.76% >= 3% -> immediate dip buy on start!
    let sent = sim.start().unwrap();
    let orders = placed(&sent);
    assert_eq!(orders.len(), 1);
    assert_eq!(orders[0].side, Side::Buy);
    assert_eq!(orders[0].order_type, OrderType::Market);
    assert!(!orders[0].reduce_only);
    assert_eq!(orders[0].quantity, d("1")); // $100 / $100 = 1.000

    // While entry is in flight, another book tick must NOT double-buy.
    assert!(sim.send(&book_event()).is_empty());

    // Fill the first buy ($100 notional; SimHost moves position to 1.000 automatically).
    let fill = fill_of(orders[0]);
    sim.send(&fill);
    sim.market.main_mut().unwrap().avg_entry = Some(d("100"));

    // 30 mins later (inside 60 min cooldown): still in dip, must NOT buy.
    sim.market.now_ms = START + 30 * MS_PER_MIN;
    assert!(sim.send(&Event::Tick).is_empty());

    // 61 mins later (past cooldown): remaining room is $150 - $100 = $50 -> trimmed to 0.500!
    sim.market.now_ms = START + 61 * MS_PER_MIN;
    let sent2 = sim.send(&Event::Tick);
    let orders2 = placed(&sent2);
    assert_eq!(orders2.len(), 1);
    assert_eq!(orders2[0].quantity, d("0.5"));

    // Fill the second buy ($150 notional == max_usd; SimHost moves position to 1.500).
    let fill2 = fill_of(orders2[0]);
    sim.send(&fill2);

    // Another hour later: at max_usd cap, must NOT buy any more.
    sim.market.now_ms += 65 * MS_PER_MIN;
    assert!(sim.send(&Event::Tick).is_empty());
}

#[test]
fn scheduled_dca_fires_on_interval_hours_without_dip() {
    let settings = DipBuyDcaSettings {
        dip_pct: d("0"),
        interval_hours: 4,
        buy_usd: d("50"),
        max_usd: d("200"),
        take_profit_pct: d("0"),
        stop_loss_pct: d("0"),
        ..Default::default()
    };
    let mut sim = host_with(settings, "99.9", "100.1");
    // Start resolves any stale close alert and waits one full interval_hours before buying.
    let start = sim.start().unwrap();
    assert!(placed(&start).is_empty());
    assert!(
        start
            .iter()
            .any(|i| matches!(i, Intent::Notify(Alert::Resolve { key }) if key == ALERT_CLOSE))
    );

    sim.market.now_ms = START + 3 * MS_PER_HOUR;
    assert!(sim.send(&Event::Tick).is_empty());

    sim.market.now_ms = START + 4 * MS_PER_HOUR;
    let sent = sim.send(&Event::Tick);
    let orders = placed(&sent);
    assert_eq!(orders.len(), 1);
    assert_eq!(orders[0].side, Side::Buy);
    assert_eq!(orders[0].quantity, d("0.5"));
}

#[test]
fn take_profit_and_stop_loss_emit_reduce_only_ioc_closes_and_retry_until_flat() {
    let settings = DipBuyDcaSettings {
        dip_pct: d("2"),
        interval_hours: 0,
        buy_usd: d("100"),
        max_usd: d("200"),
        take_profit_pct: d("5"),
        stop_loss_pct: d("4"),
        ..Default::default()
    };
    let mut sim = host_with(settings, "99.9", "100.1");
    sim.market.main_mut().unwrap().position = d("1");
    sim.market.main_mut().unwrap().avg_entry = Some(d("100"));
    assert!(placed(&sim.start().unwrap()).is_empty());

    // Price rises to 105.0 (+5% TP) -> emits reduce-only Sell IOC.
    sim.market.set_book(Some(book("104.9", "105.1", "10")));
    let sent = sim.send(&book_event());
    let orders = placed(&sent);
    assert_eq!(orders.len(), 1);
    assert_eq!(orders[0].side, Side::Sell);
    assert!(orders[0].reduce_only);
    assert_eq!(orders[0].quantity, d("1"));
    assert_eq!(sim.strategy.report().headline(), "Closing BTC-USD (take profit)");

    // Tick while still open retries close; after CLOSE_ALERT_AFTER attempts emits Notify.
    let mut alerted = false;
    for _ in 0..CLOSE_ALERT_AFTER {
        let retry = sim.send(&Event::Tick);
        assert_eq!(placed(&retry).len(), 1);
        if retry
            .iter()
            .any(|i| matches!(i, Intent::Notify(Alert::Raise { key, .. }) if key == ALERT_CLOSE))
        {
            alerted = true;
        }
    }
    assert!(alerted, "must alert owner after {CLOSE_ALERT_AFTER} failed close attempts");

    // Once flat, closing clears and peak resets to current mid.
    sim.market.main_mut().unwrap().position = d("0");
    sim.market.main_mut().unwrap().avg_entry = None;
    let after_flat = sim.send(&Event::Tick);
    assert!(after_flat.is_empty());
    assert_eq!(sim.strategy.report().closes, 1);
    assert_eq!(sim.strategy.recent_high(), Some(d("105")));

    // Stop-loss check: entry at 100, price drops to 95.5 (-4.5% <= -4% SL) -> reduce-only close.
    sim.market.main_mut().unwrap().position = d("1");
    sim.market.main_mut().unwrap().avg_entry = Some(d("100"));
    sim.market.set_book(Some(book("95.4", "95.6", "10")));
    let sl = sim.send(&book_event());
    let sl_orders = placed(&sl);
    assert_eq!(sl_orders.len(), 1);
    assert_eq!(sl_orders[0].side, Side::Sell);
    assert!(sl_orders[0].reduce_only);
    assert_eq!(sim.strategy.report().headline(), "Closing BTC-USD (stop loss)");
}

#[test]
fn failed_entry_outcome_clears_in_flight_guard_and_halt_blocks_entries() {
    let settings = DipBuyDcaSettings {
        dip_pct: d("2"),
        interval_hours: 0,
        buy_usd: d("50"),
        max_usd: d("200"),
        ..Default::default()
    };
    let mut sim = host_with(settings, "99.9", "100.1");
    sim.strategy.warm_up(Warmup::Loaded {
        candles: vec![Candle {
            open_ms: START - MS_PER_HOUR,
            open: d("105"),
            high: d("105"),
            low: d("100"),
            close: d("100"),
            volume: d("1"),
        }],
        source: "test".into(),
        now_ms: START,
    });
    let sent = sim.start().unwrap();
    let place_intent = sent.iter().find(|i| matches!(i, Intent::On { .. })).unwrap().clone();
    assert_eq!(placed(&sent).len(), 1);

    // Failed outcome clears pending_entry so next tick can retry.
    sim.send(&outcome(&place_intent, Err("rejected")));
    sim.market.now_ms = START + 1_000;
    let retry = sim.send(&Event::Tick);
    assert_eq!(placed(&retry).len(), 1);

    // Cancelled IOC order clears pending_entry; path_stop blocks new entries.
    let cid = placed(&retry)[0].client_id.clone();
    sim.send(&on_bullet(
        SYM,
        MarketEvent::Order(Order {
            id: "o1".into(),
            client_id: cid,
            symbol: SYM.into(),
            side: Side::Buy,
            order_type: OrderType::Market,
            price: d("100.3"),
            quantity: d("0.5"),
            filled_quantity: d("0"),
            status: OrderStatus::Cancelled,
        }),
    ));
    sim.market.exchange_mut(BULLET).unwrap().path_stop = Some("daily loss".into());
    assert!(sim.send(&Event::Tick).is_empty());
}

#[test]
fn profile_exposes_paper_loss_stop_and_btc_preset_sizing() {
    let profile = DipBuyDca::profile().expect("dip-buy-dca has a profile");
    assert!(profile.supports_paper);
    assert!(profile.has_loss_stop);
    assert_eq!(profile.presets.len(), 1);
    let preset = &profile.presets[0];
    assert_eq!(preset.id, "btc-dip-dca");
    assert_eq!(preset.symbol, Some("BTC-USD"));
    let sized = (preset.settings)(d("200"), None).unwrap();
    assert_eq!(sized.get("buy_usd").map(String::as_str), Some("50"));
    assert_eq!(sized.get("max_usd").map(String::as_str), Some("200"));
    assert!(ValidateConfig::validate(&DipBuyDcaSettings::default()).is_ok());
    assert!(
        ValidateConfig::validate(&DipBuyDcaSettings { symbol: "  ".into(), ..Default::default() })
            .is_err()
    );
}

#[test]
fn entry_and_exit_client_ids_are_decimal_u64() {
    let settings = DipBuyDcaSettings {
        dip_pct: d("3"),
        interval_hours: 0,
        buy_usd: d("100"),
        max_usd: d("200"),
        take_profit_pct: d("4"),
        stop_loss_pct: d("0"),
        cooldown_mins: 60,
        ..Default::default()
    };
    let mut sim = host_with(settings, "99.9", "100.1");
    sim.strategy.warm_up(Warmup::Loaded {
        candles: vec![Candle {
            open_ms: START - MS_PER_HOUR,
            open: d("100"),
            high: d("105"),
            low: d("99"),
            close: d("100"),
            volume: d("10"),
        }],
        source: "test".into(),
        now_ms: START,
    });
    let sent = sim.start().unwrap();
    let entries = placed(&sent);
    assert_eq!(entries.len(), 1);
    let entry_cid = entries[0].client_id.as_deref().expect("entry client_id");
    assert!(entry_cid.parse::<u64>().is_ok(), "non-u64 entry client_id: {entry_cid}");
    assert!(bb_strategy_support::is_own(entry_cid));

    sim.send(&fill_of(entries[0]));
    sim.market.main_mut().unwrap().avg_entry = Some(d("100"));
    sim.market.set_book(Some(book("104.9", "105.1", "10")));
    let exit_sent = sim.send(&book_event());
    let exits = placed(&exit_sent);
    assert_eq!(exits.len(), 1);
    let exit_cid = exits[0].client_id.as_deref().expect("exit client_id");
    assert!(exit_cid.parse::<u64>().is_ok(), "non-u64 exit client_id: {exit_cid}");
    assert!(bb_strategy_support::is_own(exit_cid));
    assert_ne!(entry_cid, exit_cid);
}

#[test]
fn with_restored_timing_preserves_dip_cooldown_and_dca_schedule() {
    let settings = DipBuyDcaSettings {
        dip_pct: d("3"),
        interval_hours: 4,
        buy_usd: d("50"),
        max_usd: d("200"),
        take_profit_pct: d("0"),
        stop_loss_pct: d("0"),
        cooldown_mins: 60,
        ..Default::default()
    };
    let mut market = Market::new(SYM, "99.9", "100.1", START);
    market.main_mut().unwrap().facts.step_size = Some(d("0.001"));
    market.main_mut().unwrap().facts.tick_size = Some(d("0.1"));
    let strategy = DipBuyDca::new(settings)
        .unwrap()
        .with_restored_timing(Some(START - 10 * MS_PER_MIN), Some(START - MS_PER_HOUR));
    let mut sim = SimHost::new(strategy, market);
    sim.strategy.warm_up(Warmup::Loaded {
        candles: vec![Candle {
            open_ms: START - MS_PER_HOUR,
            open: d("100"),
            high: d("105"),
            low: d("99"),
            close: d("100"),
            volume: d("10"),
        }],
        source: "test".into(),
        now_ms: START,
    });
    // Only 10 mins since last dip buy (< 60m cooldown) and 1h since last DCA (< 4h) -> no buy!
    assert!(placed(&sim.start().unwrap()).is_empty());

    // After 50 more mins (total 60 mins since last_dip_buy_ms), dip buy fires again.
    sim.market.now_ms = START + 50 * MS_PER_MIN;
    let after_cooldown = sim.send(&book_event());
    assert_eq!(placed(&after_cooldown).len(), 1);
}

#[test]
fn save_state_and_load_state_round_trips_timing_and_ignores_invalid_bytes() {
    let settings = DipBuyDcaSettings {
        dip_pct: d("3"),
        interval_hours: 2,
        buy_usd: d("50"),
        max_usd: d("200"),
        take_profit_pct: d("0"),
        stop_loss_pct: d("0"),
        cooldown_mins: 60,
        ..Default::default()
    };
    let mut first = host_with(settings.clone(), "99.9", "100.1");
    first.strategy.warm_up(Warmup::Loaded {
        candles: vec![Candle {
            open_ms: START - MS_PER_HOUR,
            open: d("100"),
            high: d("105"),
            low: d("99"),
            close: d("100"),
            volume: d("10"),
        }],
        source: "test".into(),
        now_ms: START,
    });
    let sent = first.start().unwrap();
    let entries = placed(&sent);
    assert_eq!(entries.len(), 1);
    first.send(&fill_of(entries[0]));
    let saved = first.strategy.save_state().expect("state bytes");

    let mut rebuilt = host_with(settings, "99.9", "100.1");
    rebuilt.strategy.load_state(b"{not-json");
    rebuilt.strategy.load_state(br#"{"version":999,"last_dip_buy_ms":1}"#);
    assert_eq!(rebuilt.strategy.buys, 0);

    rebuilt.strategy.load_state(&saved);
    rebuilt.market.now_ms = START + 15 * MS_PER_MIN;
    rebuilt.strategy.warm_up(Warmup::Loaded {
        candles: vec![Candle {
            open_ms: START - MS_PER_HOUR,
            open: d("100"),
            high: d("105"),
            low: d("99"),
            close: d("100"),
            volume: d("10"),
        }],
        source: "test".into(),
        now_ms: START + 15 * MS_PER_MIN,
    });
    assert!(placed(&rebuilt.start().unwrap()).is_empty());
    assert_eq!(rebuilt.strategy.buys, 1);
    assert_eq!(rebuilt.strategy.started_ms, START);
}

#[test]
fn defaults_are_conservative_for_a_taker_paying_the_spread() {
    let s = DipBuyDcaSettings::default();
    assert_eq!((s.cooldown_mins, s.slippage_bps, MAX_SPREAD_BPS), (240, d("10"), d("20")));
    assert!(s.stop_loss_pct > Decimal::ZERO && s.max_usd <= d("200"));
}

#[test]
fn a_wide_spread_blocks_dip_buys_and_dca() {
    let settings = DipBuyDcaSettings { dip_pct: d("3"), interval_hours: 0, ..Default::default() };
    let mut sim = host_with(settings, "99", "101");
    sim.strategy.warm_up(Warmup::Loaded {
        candles: vec![Candle {
            open_ms: START - MS_PER_HOUR,
            open: d("100"),
            high: d("105"),
            low: d("99"),
            close: d("100"),
            volume: d("10"),
        }],
        source: "test".into(),
        now_ms: START,
    });
    // A 4.8% dip, but a 2% wide book.
    assert!(placed(&sim.start().unwrap()).is_empty());
    assert!(sim.strategy.report().headline().contains("spread 200 bps"));
    sim.market.set_book(Some(book("99.95", "100.05", "10")));
    assert_eq!(placed(&sim.send(&book_event())).len(), 1);
    assert_eq!(sim.strategy.report().waiting, None);
}

/// $25 of a $45 000 coin is 0.00055: below a 0.001 lot it can't be bought, and the report says
/// so rather than watching in silence.
#[test]
fn a_buy_below_one_lot_is_not_sent_and_the_report_says_why() {
    let settings = DipBuyDcaSettings { dip_pct: d("3"), interval_hours: 0, ..Default::default() };
    let mut sim = host_with(settings, "45000", "45001");
    sim.strategy.warm_up(Warmup::Loaded {
        candles: vec![Candle {
            open_ms: START - MS_PER_HOUR,
            open: d("47000"),
            high: d("48000"),
            low: d("46900"),
            close: d("47000"),
            volume: d("10"),
        }],
        source: "test".into(),
        now_ms: START,
    });
    assert!(placed(&sim.start().unwrap()).is_empty());
    let report = sim.strategy.report();
    let waiting = report.waiting.clone().expect("a reason");
    assert!(waiting.contains("dip buy due") && waiting.contains("below one lot"), "{waiting}");
    assert!(report.headline().contains("below one lot"));
    let field = report.fields().into_iter().find(|f| f.name == "waiting").expect("waiting field");
    assert!(
        matches!(field.value, bb_strategy_sdk::FieldValue::Text(t) if t.len() <= MAX_FIELD_TEXT)
    );
}

#[test]
fn the_plugin_declares_no_symbol_the_bot_never_passes() {
    let paths: Vec<String> = DipBuyDca::describe().settings.into_iter().map(|s| s.path).collect();
    assert!(!paths.iter().any(|p| p == "symbol"), "{paths:?}");
}
