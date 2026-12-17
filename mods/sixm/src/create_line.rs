//! How many copies of other games' people we have asked the game to make and
//! that it may still be making.
//!
//! The game makes the people every script asks for in one line, a few a
//! second. A copy we stopped waiting for is still in that line: counted for
//! only a few seconds, as before, more copies were asked for behind it, and a
//! player's new body waited behind all of them ("I hear them, I see their dot,
//! no body"). So a copy now counts until it is found, or for
//! [`COUNTS_FOR`] at most, and no new copy is asked for while [`LINE`] wait.
//! Players' bodies are never held here: they go first.
//!
//! Some requests never finish (when the game is out of room, a request can
//! stop for good). So a line that has finished nothing for [`STUCK_AFTER`]
//! lets one more through every [`TRICKLE_EVERY`], never past [`MOST`].
//!
//! From Kane's research for SixMP, "Why a new character sometimes takes 40
//! seconds to appear" (sixmp.online, docs/research/entity-create-queue,
//! CC BY 4.0). No code of theirs is used.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Copies that may wait at once.
pub(crate) const LINE: usize = 6;
/// Never more than this, letting one through a stuck line included.
pub(crate) const MOST: usize = 12;
/// How long a copy we asked for counts at most, found or not.
pub(crate) const COUNTS_FOR: Duration = Duration::from_secs(60);
/// A full line that finished nothing for this long is stuck.
pub(crate) const STUCK_AFTER: Duration = Duration::from_secs(30);
/// How often a stuck line lets one more through.
pub(crate) const TRICKLE_EVERY: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Turn {
    /// There is room: ask.
    Ask,
    /// The line is stuck: ask this one anyway.
    Trickle,
    /// Wait.
    Hold,
}

#[derive(Default)]
pub(crate) struct Line {
    /// When each copy still counted was asked for, oldest first.
    asked: Vec<Instant>,
    /// When a copy was last found.
    found: Option<Instant>,
    /// When one was last let through a stuck line.
    trickled: Option<Instant>,
    /// Counters for the log.
    pub(crate) n: Counts,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Counts {
    pub(crate) asked: u32,
    pub(crate) found: u32,
    pub(crate) held: u32,
    pub(crate) trickled: u32,
    pub(crate) expired: u32,
}

impl Line {
    /// Copies still counted.
    pub(crate) fn waiting(&mut self, now: Instant) -> usize {
        let before = self.asked.len();
        self.asked.retain(|&t| now.saturating_duration_since(t) < COUNTS_FOR);
        self.n.expired = self.n.expired.saturating_add((before - self.asked.len()) as u32);
        self.asked.len()
    }

    /// Whether a copy may be asked for now. `game`: how many requests the
    /// game itself says wait, when it can be read; ours are among them.
    pub(crate) fn turn(&mut self, now: Instant, game: Option<u32>) -> Turn {
        let ours = self.waiting(now);
        let busy = ours.max(game.map_or(0, |g| g as usize));
        if busy < LINE {
            return Turn::Ask;
        }
        // Stuck: nothing found for a while, counted from the oldest request
        // still waiting when nothing was ever found.
        let since = self.found.into_iter().chain(self.asked.first().copied()).max();
        let stuck = ours < MOST
            && since.is_none_or(|t| now.saturating_duration_since(t) >= STUCK_AFTER)
            && self.trickled.is_none_or(|t| now.saturating_duration_since(t) >= TRICKLE_EVERY);
        if stuck {
            Turn::Trickle
        } else {
            self.n.held = self.n.held.saturating_add(1);
            Turn::Hold
        }
    }

    /// A copy was asked for (`trickle`: through a stuck line).
    pub(crate) fn asked(&mut self, now: Instant, trickle: bool) {
        self.asked.push(now);
        self.n.asked = self.n.asked.saturating_add(1);
        if trickle {
            self.trickled = Some(now);
            self.n.trickled = self.n.trickled.saturating_add(1);
        }
    }

    /// A copy we asked for was found (or the game made it and we couldn't
    /// tell it apart): one less waits.
    pub(crate) fn found(&mut self, now: Instant, submitted: Instant) {
        // Copies can finish out of order. Removing the oldest would let
        // every later success extend the lifetime of an abandoned request.
        let Some(i) = self.asked.iter().position(|&at| at == submitted) else { return };
        self.asked.remove(i);
        self.found = Some(now);
        self.n.found = self.n.found.saturating_add(1);
    }
}

static LINE_NOW: Mutex<Option<Line>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Line) -> R) -> R {
    let mut l = LINE_NOW.lock().unwrap_or_else(|e| e.into_inner());
    f(l.get_or_insert_with(Line::default))
}

/// [`Line::turn`] for the copies of this game. The game's own count is only
/// logged for now ([`report`]): what its counters hold isn't proven yet.
pub(crate) fn turn() -> Turn {
    with(|l| l.turn(Instant::now(), None))
}
pub(crate) fn asked(trickle: bool) -> Instant {
    with(|l| {
        let submitted = Instant::now();
        l.asked(submitted, trickle);
        submitted
    })
}
pub(crate) fn found(submitted: Instant) {
    with(|l| l.found(Instant::now(), submitted));
}
/// How often [`report`] says something.
const REPORT_EVERY: Duration = Duration::from_secs(10);
static REPORTED: Mutex<Option<Instant>> = Mutex::new(None);

/// For the log, every [`REPORT_EVERY`]: copies waiting, the game's own count,
/// and what happened since the last line; None between, or while nothing did.
pub(crate) fn report() -> Option<String> {
    let now = Instant::now();
    {
        let mut last = REPORTED.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| now.saturating_duration_since(t) < REPORT_EVERY) {
            return None;
        }
        *last = Some(now);
    }
    let game = crate::pool::people_waiting();
    with(|l| {
        let waiting = l.waiting(now);
        let n = std::mem::take(&mut l.n);
        (waiting > 0 || n != Counts::default()).then(|| {
            format!(
                "ev=create_line waiting={waiting} game={} asked={} found={} held={} trickled={} expired={}",
                game.map_or_else(|| "na".into(), |g| g.to_string()),
                n.asked, n.found, n.held, n.trickled, n.expired
            )
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t0() -> Instant {
        Instant::now()
    }

    #[test]
    fn a_copy_counts_until_found_not_for_five_seconds() {
        let (mut l, t) = (Line::default(), t0());
        for i in 0..LINE {
            assert_eq!(l.turn(t + Duration::from_millis(i as u64 * 200), None), Turn::Ask);
            l.asked(t + Duration::from_millis(i as u64 * 200), false);
        }
        // Long after the old five seconds, still full.
        assert_eq!(l.turn(t + Duration::from_secs(10), None), Turn::Hold);
        l.found(t + Duration::from_secs(11), t);
        assert_eq!(l.turn(t + Duration::from_secs(11), None), Turn::Ask);
    }

    #[test]
    fn a_later_completion_does_not_extend_an_abandoned_request() {
        let (mut l, t) = (Line::default(), t0());
        l.asked(t, false);
        let next = t + Duration::from_secs(29);
        l.asked(next, false);
        l.found(next + Duration::from_secs(1), next);
        assert_eq!(l.waiting(t + Duration::from_secs(59)), 1);
        assert_eq!(l.waiting(t + COUNTS_FOR), 0);
        assert_eq!(l.n.expired, 1);
    }

    #[test]
    fn a_late_receipt_does_not_release_a_different_request() {
        let (mut l, t) = (Line::default(), t0());
        l.asked(t, false);
        let next = t + COUNTS_FOR;
        assert_eq!(l.waiting(next), 0);
        l.asked(next, false);
        l.found(next + Duration::from_secs(1), t);
        assert_eq!(l.waiting(next + Duration::from_secs(2)), 1);
        assert_eq!(l.n.found, 0);
    }

    #[test]
    fn the_games_own_count_holds_copies_too() {
        let (mut l, t) = (Line::default(), t0());
        l.asked(t, false);
        l.found(t, t);
        assert_eq!(l.turn(t, Some(LINE as u32 - 1)), Turn::Ask);
        assert_eq!(l.turn(t, Some(LINE as u32)), Turn::Hold, "the game's line is long: players first");
    }

    #[test]
    fn a_stuck_line_lets_one_through_every_two_seconds_and_never_past_the_most() {
        let (mut l, t) = (Line::default(), t0());
        for _ in 0..LINE {
            l.asked(t, false);
        }
        assert_eq!(l.turn(t + Duration::from_secs(29), None), Turn::Hold);
        let mut at = t + STUCK_AFTER;
        assert_eq!(l.turn(at, None), Turn::Trickle);
        l.asked(at, true);
        assert_eq!(l.turn(at + Duration::from_secs(1), None), Turn::Hold, "two seconds apart");
        for _ in LINE + 1..MOST {
            at += TRICKLE_EVERY;
            assert_eq!(l.turn(at, None), Turn::Trickle);
            l.asked(at, true);
        }
        at += TRICKLE_EVERY;
        assert_eq!(l.turn(at, None), Turn::Hold, "never past {MOST}");
        // Something is found: the line isn't stuck any more.
        l.found(at, t);
        assert_eq!(l.turn(at + TRICKLE_EVERY, None), Turn::Hold);
    }

    #[test]
    fn a_copy_that_never_comes_stops_counting_after_a_minute() {
        let (mut l, t) = (Line::default(), t0());
        for _ in 0..LINE {
            l.asked(t, false);
        }
        l.found(t + Duration::from_secs(1), t);
        assert_eq!(l.waiting(t + Duration::from_secs(59)), LINE - 1);
        assert_eq!(l.waiting(t + COUNTS_FOR), 0);
        assert_eq!(l.n.expired, (LINE - 1) as u32);
        assert_eq!(l.turn(t + COUNTS_FOR, None), Turn::Ask);
    }

    #[test]
    fn a_game_line_full_of_others_requests_is_stuck_after_thirty_seconds_without_a_find() {
        let (mut l, t) = (Line::default(), t0());
        l.asked(t, false);
        l.found(t, t);
        assert_eq!(l.turn(t + Duration::from_secs(10), Some(20)), Turn::Hold);
        assert_eq!(l.turn(t + STUCK_AFTER, Some(20)), Turn::Trickle);
    }
}
