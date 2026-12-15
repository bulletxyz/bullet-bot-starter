//! The signals' votes: each enabled signal says bullish (`1`), bearish (`-1`) or neutral (`0`), or
//! is unknown (no value yet, or stale). The gate opens for a side only when every enabled signal is
//! known, none votes against it, and at least `min_agree` vote for it.

use bb_strategy_sdk::{Decimal, SignalNeed, SignalValue};

use crate::settings::SignalTiltSettings;

pub const FEAR_GREED: &str = "fear_greed";
pub const NEWS_TONE: &str = "news_tone";
pub const AI_SCORE: &str = "ai_score";

/// The signals it declares, and how long each stays fresh: Fear & Greed and the AI score are read
/// hourly, news tone every 15 minutes; two missed reads and it is stale.
#[must_use]
pub fn needs() -> Vec<SignalNeed> {
    vec![
        SignalNeed::new(FEAR_GREED, 7_200),
        SignalNeed::new(NEWS_TONE, 1_800),
        SignalNeed::new(AI_SCORE, 7_200),
    ]
}

/// One signal's say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vote {
    Bull,
    Bear,
    Neutral,
    /// No value yet, or stale.
    Unknown,
}

/// The votes of the enabled signals, by name, in declaration order.
#[must_use]
pub fn votes(s: &SignalTiltSettings, signals: &[SignalValue]) -> Vec<(&'static str, Vote)> {
    let band = |value: Decimal, bull: Decimal, bear: Decimal| {
        if value >= bull {
            Vote::Bull
        } else if value <= bear {
            Vote::Bear
        } else {
            Vote::Neutral
        }
    };
    let neg = |x: Decimal| Decimal::ZERO.checked_sub(x).unwrap_or(Decimal::MIN);
    let rules = [
        (FEAR_GREED, s.use_fear_greed, s.fear_greed_bull_above, s.fear_greed_bear_below),
        (NEWS_TONE, s.use_news_tone, s.news_tone_threshold, neg(s.news_tone_threshold)),
        (AI_SCORE, s.use_ai_score, s.ai_score_threshold, neg(s.ai_score_threshold)),
    ];
    rules
        .into_iter()
        .filter(|(_, on, _, _)| *on)
        .map(|(name, _, bull, bear)| {
            let vote = signals
                .iter()
                .find(|v| v.name == name)
                .filter(|v| !v.stale)
                .map_or(Vote::Unknown, |v| band(v.value, bull, bear));
            (name, vote)
        })
        .collect()
}

/// Whether the votes let a position on `long`'s side open (or stay), and if not, why.
///
/// # Errors
/// Why the gate is shut, in words.
pub fn gate(votes: &[(&'static str, Vote)], long: bool, min_agree: u32) -> Result<(), String> {
    if let Some((name, _)) = votes.iter().find(|(_, v)| *v == Vote::Unknown) {
        return Err(format!("{name} is missing or stale"));
    }
    let (with, against) = if long { (Vote::Bull, Vote::Bear) } else { (Vote::Bear, Vote::Bull) };
    if let Some((name, _)) = votes.iter().find(|(_, v)| *v == against) {
        return Err(format!("{name} disagrees"));
    }
    let agree = votes.iter().filter(|(_, v)| *v == with).count();
    if u32::try_from(agree).unwrap_or(0) < min_agree {
        return Err(format!("{agree} of {min_agree} signals agree"));
    }
    Ok(())
}

/// Whether a signal votes against a position on `long`'s side.
#[must_use]
pub fn against(votes: &[(&'static str, Vote)], long: bool) -> Option<&'static str> {
    let against = if long { Vote::Bear } else { Vote::Bull };
    votes.iter().find(|(_, v)| *v == against).map(|(name, _)| *name)
}
