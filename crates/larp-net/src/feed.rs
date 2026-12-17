//! How often each player is sent each thing near them.
//!
//! Everyone in a crowd is near everyone: sent all of it, a player's download
//! grows with the crowd and the server's upload with its square (40 players
//! together: 7.4 Mbit/s each, 300 in all, most of it body poses; 2026-12-12). So
//! each player has a feed: the nearest things come as often as they are sent,
//! the rest less often, and body poses only of the nearest [`POSE_THIRD`].
//!
//! The games need no word of this: they play states back on the sender's
//! clock and move between poses over the time between them. (Their report's
//! `lost` is gaps in the count, so it also counts what was left out here.)
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How often the things near a player are put in order again.
pub const RANK_EVERY: Duration = Duration::from_millis(250);

/// The nearest this many players' poses come each time (~22 a second) ...
pub const POSE_FULL: usize = 4;
/// ... up to this many every other time, up to this many every third, and
/// the others' not at all: the game's own walking animation does for them.
pub const POSE_HALF: usize = 10;
pub const POSE_THIRD: usize = 20;
/// And by distance (m), whatever the order.
pub const POSE_NEAR: f32 = 40.0;
pub const POSE_MIDDLE: f32 = 60.0;
pub const POSE_FAR: f32 = 150.0;
/// The same for the bodies of people who are nobody's player. Players come
/// first: every other player near puts them one further back.
const PED_POSE: [usize; 3] = [2, 6, 12];

/// States (places, speeds) of things within this (m) come each time ...
pub const STATE_NEAR: f32 = 60.0;
/// ... within this ten times a second, and beyond ~7 times.
pub const STATE_MIDDLE: f32 = 150.0;
/// Past this many players (and other things) even the near ones' come ten
/// times a second.
const STATE_FULL: [usize; 2] = [20, 40];
/// With no more than this many kept cars near (a player's, a race's: not
/// part of a game's street life), theirs come each time out to
/// [`STATE_MIDDLE`] and ten times a second beyond. Thinning is for crowds;
/// a race's cars are fast and mostly 60 m and more ahead or behind, where
/// ten states a second left a copy carried on past each one it had (a car
/// at 50 m/s moves 5 m between them), and a race is at most 16 cars.
const STATE_FEW: usize = 16;

/// Poses come ~45 ms apart and states 50: a little under twice and three
/// times that, so one that came early is not put off another turn.
const EACH: Duration = Duration::ZERO;
const POSE_OTHER: Duration = Duration::from_millis(70);
const POSE_EVERY_THIRD: Duration = Duration::from_millis(115);
const STATE_OTHER: Duration = Duration::from_millis(85);
const STATE_EVERY_THIRD: Duration = Duration::from_millis(135);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Thing {
    Player(u32),
    Object(u32),
}

struct Slot {
    /// How far apart its poses may come; `None`: none do.
    pose: Option<Duration>,
    state: Duration,
    pose_sent: Option<Instant>,
    state_sent: Option<Instant>,
    /// States left out since the last that went.
    state_left: u8,
}

/// One player's feed.
#[derive(Default)]
pub struct Feed {
    slots: HashMap<Thing, Slot>,
    ranked: Option<Instant>,
}

/// Whether one may go now; notes it if so.
fn due(sent: &mut Option<Instant>, apart: Duration, now: Instant) -> bool {
    let due = sent.is_none_or(|t| now.saturating_duration_since(t) >= apart);
    if due {
        *sent = Some(now);
    }
    due
}

/// How far apart the poses of the `rank`th nearest, `d` m off, may come.
fn pose_apart(rank: usize, d: f32, [full, half, third]: [usize; 3]) -> Option<Duration> {
    if rank < full && d <= POSE_NEAR {
        Some(EACH)
    } else if rank < half && d <= POSE_MIDDLE {
        Some(POSE_OTHER)
    } else if rank < third && d <= POSE_FAR {
        Some(POSE_EVERY_THIRD)
    } else {
        None
    }
}

fn state_apart(rank: usize, d: f32, full: usize) -> Duration {
    if d > STATE_MIDDLE {
        STATE_EVERY_THIRD
    } else if d > STATE_NEAR || rank >= full {
        STATE_OTHER
    } else {
        EACH
    }
}

/// The same for a kept car where there are few (see [`STATE_FEW`]).
fn few_apart(d: f32) -> Duration {
    if d > STATE_MIDDLE { STATE_OTHER } else { EACH }
}

/// How many states in a row are left out at most where they come `apart`:
/// every other, or two of three. A game sends twenty a second on average
/// but on its own frames (at 30 a second 67 and 33 ms apart in turn), and
/// the network bunches them: by the time alone, two that came 80 ms apart
/// were both left out for a third, and a far car's came as seldom as five
/// times a second.
fn left_out(apart: Duration) -> u8 {
    if apart >= STATE_EVERY_THIRD { 2 } else if apart >= STATE_OTHER { 1 } else { 0 }
}

impl Feed {
    pub fn stale(&self, now: Instant) -> bool {
        self.ranked.is_none_or(|t| now.saturating_duration_since(t) >= RANK_EVERY)
    }

    /// Puts what is near in order: players and objects, each with its
    /// distance (m); of an object also whether it has a body to pose, and
    /// whether it is kept (a player's car or a script's, not part of a
    /// game's street life). Kept ones come first: forty parked cars and
    /// passers-by nearer than the car one is racing do not put it back.
    pub fn rank(&mut self, now: Instant, players: Vec<(u32, f32)>, objects: Vec<(u32, f32, bool, bool)>) {
        self.rank_with_priority(now, players, objects, |_| false);
    }

    /// Reserve the first available NPC pose slots for close interactions.
    /// The caller identifies the participants by object id.
    pub(crate) fn rank_with_priority(&mut self, now: Instant, players: Vec<(u32, f32)>,
        objects: Vec<(u32, f32, bool, bool)>, priority: impl Fn(u32) -> bool) {
        self.rank_with_margin(now, players, objects, 0.375, priority);
    }

    fn rank_with_margin(&mut self, now: Instant, mut players: Vec<(u32, f32)>, mut objects: Vec<(u32, f32, bool, bool)>,
        margin: f32, priority: impl Fn(u32) -> bool) {
        self.ranked = Some(now);
        let mut old = std::mem::take(&mut self.slots);
        players.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        objects.sort_by(|a, b| b.3.cmp(&a.3).then(a.1.total_cmp(&b.1)).then(a.0.cmp(&b.0)));
        // Resolve only close contests for the two faster pose rates. Never
        // cross a distance ceiling, the existing posed set, or a state cutoff.
        // The unmodified distances still govern all rates and range checks.
        for (start, end, limit, rate) in [
            (0, POSE_HALF, POSE_NEAR, EACH),
            (POSE_FULL, POSE_THIRD, POSE_MIDDLE, POSE_OTHER),
        ] {
            let end = players.len().min(end).min(STATE_FULL[0]);
            if margin <= 0. || start >= end { continue; }
            let group = &mut players[start..end];
            let count = group.partition_point(|&(_, d)| d <= limit);
            // The first pass may permute the first ten, all within 40 m
            // when moved, so the second (60 m) partition remains valid.
            let score = |&(id, d): &(u32, f32)| {
                let kept = old.get(&Thing::Player(id)).and_then(|s| s.pose).is_some_and(|gap| gap <= rate);
                if kept { d - margin } else { d }
            };
            group[..count].sort_by(|a, b| score(a).total_cmp(&score(b))
                .then(a.1.total_cmp(&b.1)).then(a.0.cmp(&b.0)));
        }
        let few = objects.iter().filter(|o| o.3).count() <= STATE_FEW;
        // One whose poses come keeps them until it is a few places past the
        // end: two about as far off would take turns, and flicker.
        let posed = |slot: Option<&Slot>, rank: usize, d: f32, places: [usize; 3]| {
            let [full, half, third] = places;
            let kept = slot.is_some_and(|s| s.pose.is_some());
            pose_apart(rank, d, [full, half, if kept { third + 4 } else { third }])
        };
        let mut put = |thing: Thing, old: Option<Slot>, pose, state| {
            let (pose_sent, state_sent, state_left) = old.map_or((None, None, 0), |s| (s.pose_sent, s.state_sent, s.state_left));
            self.slots.insert(thing, Slot { pose, state, pose_sent, state_sent, state_left });
        };
        let crowd = players.iter().filter(|(_, d)| *d <= POSE_MIDDLE).count();
        for (rank, (id, d)) in players.into_iter().enumerate() {
            let was = old.remove(&Thing::Player(id));
            let pose = posed(was.as_ref(), rank, d, [POSE_FULL, POSE_HALF, POSE_THIRD]);
            put(Thing::Player(id), was, pose, state_apart(rank, d, STATE_FULL[0]));
        }
        // Keep the state order intact. Split the remaining pose ranks into
        // two ranges, nearest first within each, at the real viewer distance.
        let mut bodies = crowd / 2;
        let mut first = bodies;
        let end = first + objects.iter().filter(|&&(id, d, body, _)| body && d <= POSE_FAR && priority(id))
            .take(PED_POSE[2].saturating_sub(first)).count();
        let mut rest = end;
        for (rank, (id, d, body, kept)) in objects.into_iter().enumerate() {
            let was = old.remove(&Thing::Object(id));
            let pose = if body {
                let next = if first < end && d <= POSE_FAR && priority(id) { &mut first } else { &mut rest };
                *next += 1;
                // Crossing the cutoff solely because another pose took our
                // place must not buy an extra slot through the flicker guard.
                let prior = was.as_ref().filter(|_| bodies >= PED_POSE[2]);
                bodies += 1;
                posed(prior, *next - 1, d, PED_POSE)
            } else {
                None
            };
            let state = if kept && few { few_apart(d) } else { state_apart(rank, d, STATE_FULL[1]) };
            put(Thing::Object(id), was, pose, state);
        }
    }

    /// Whether a body pose of `thing`, `d` m off (`None`: not known yet),
    /// goes to this player now. `beat`: a still player's, which come seldom
    /// already ([`crate::idle`]): it goes at any rate, or two such thinnings
    /// would leave gaps too long for the games.
    pub fn pose(&mut self, thing: Thing, d: Option<f32>, now: Instant, beat: bool) -> bool {
        if d.is_some_and(|d| d > POSE_FAR) {
            return false;
        }
        // Not in order yet: seldom, until it is.
        let slot = self.slots.entry(thing).or_insert(Slot {
            pose: Some(POSE_EVERY_THIRD), state: EACH, pose_sent: None, state_sent: None, state_left: 0,
        });
        slot.pose.is_some_and(|apart| due(&mut slot.pose_sent, if beat { EACH } else { apart }, now))
    }

    /// Whether a state of `thing` goes to this player now. `changed`: more
    /// than its place and speed did (it fired, got into a car, was hurt).
    pub fn state(&mut self, thing: Thing, changed: bool, now: Instant) -> bool {
        let Some(slot) = self.slots.get_mut(&thing) else { return true };
        // By the time since the last, or by turns where they come faster.
        let goes = changed || slot.state_left >= left_out(slot.state) || due(&mut slot.state_sent, slot.state, now);
        if goes {
            slot.state_sent = Some(now);
            slot.state_left = 0;
        } else {
            slot.state_left += 1;
        }
        goes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // One observer and 127 peers. The inner 119 are densely spaced, with four
    // probes each around the slow-state and relevance boundaries. Distances
    // are exact in f32. Compare memberships, not gaps between packet sends.
    fn crowd(baseline: bool) -> ([[u32; 2]; 7], usize) {
        use crate::server::RELEVANT;
        let start = Instant::now();
        let mut seed = 446_u32;
        let mut previous = [[false; 7]; 128];
        let mut edges = [[0u32; 2]; 7];
        let mut feed = Feed::default();
        let mut budget = 0;
        for step in 0..200 {
            let now = start + RANK_EVERY * step;
            let mut near = Vec::new();
            for id in 1..128 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let centre = match id {
                    1..=119 => 8. + id as f32 / 8.,
                    120..=123 => STATE_MIDDLE,
                    _ => RELEVANT,
                };
                let d = centre + ((seed >> 27) as f32 - 16.) / 32.;
                if d <= RELEVANT { near.push((id, d)); }
            }
            if baseline {
                feed.rank_with_margin(now, near, Vec::new(), 0., |_| false);
            } else {
                feed.rank(now, near, Vec::new());
            }
            for id in 1..128 {
                let slot = feed.slots.get(&Thing::Player(id));
                let rate = slot.and_then(|s| s.pose);
                let full = rate == Some(EACH);
                let half = rate == Some(POSE_OTHER);
                let third = rate == Some(POSE_EVERY_THIRD);
                let slow = slot.is_some_and(|s| s.state == STATE_EVERY_THIRD);
                let bands = [full, half, third, slow, slot.is_some(), full || half, rate.is_some()];
                budget += 6 * full as usize + 3 * half as usize + 2 * third as usize;
                let before = std::mem::replace(&mut previous[id as usize], bands);
                if step == 0 { continue; }
                for (index, (was, is)) in before.into_iter().zip(bands).enumerate() {
                    if was != is { edges[index][was as usize] += 1; }
                }
            }
        }
        (edges, budget)
    }

    #[test]
    fn net_sim_crowd_boundaries() {
        let before = crowd(true);
        let after = crowd(false);
        println!("full half third slow relevant first_two any; sixths: {before:?} -> {after:?}");
        assert_eq!(before.0, [[263,263],[516,516],[319,318],[404,405],[205,207],[265,265],[54,53]]);
        assert_eq!(after.0, [[96,96],[200,200],[158,157],[404,405],[205,207],[104,104],[54,53]]);
        // Each rank: six units per full stream, three per half, two per third.
        assert_eq!((before.1, after.1), (13230, 13230));
    }

    #[test]
    fn close_contests_never_buy_distance_or_new_slots() {
        for (cut, limit, rate) in [(POSE_FULL, POSE_NEAR, EACH), (POSE_HALF, POSE_MIDDLE, POSE_OTHER)] {
            let mut f = Feed::default();
            let mut now = Instant::now();
            for (a, b, winner) in [(-0.2, -0.1, 100), (-0.1, -0.2, 100), (0.1, -0.1, 101), (-1., -0.1, 100)] {
                let row = (1..cut as u32).map(|i| (i, 1.)).chain([(100, limit + a), (101, limit + b)]);
                f.rank(now, row.collect(), vec![]);
                assert_eq!(f.slots[&Thing::Player(winner)].pose, Some(rate));
                assert_ne!(f.slots[&Thing::Player(201 - winner)].pose, Some(rate));
                now += RANK_EVERY;
            }
        }
    }

    /// How many of each player's poses and states come in ten seconds,
    /// players standing `apart` m from one another in a row.
    fn ten_seconds(players: u32, apart: f32) -> Vec<(usize, usize)> {
        let (mut feed, start) = (Feed::default(), Instant::now());
        let mut got = vec![(0, 0); players as usize];
        for ms in (0..10_000).step_by(5) {
            let now = start + Duration::from_millis(ms);
            if feed.stale(now) {
                feed.rank(now, (0..players).map(|i| (i, i as f32 * apart)).collect(), Vec::new());
            }
            for i in 0..players {
                let d = i as f32 * apart;
                if ms % 45 == 0 && feed.pose(Thing::Player(i), Some(d), now, false) {
                    got[i as usize].0 += 1;
                }
                if ms % 50 == 0 && feed.state(Thing::Player(i), false, now) {
                    got[i as usize].1 += 1;
                }
            }
        }
        got
    }

    #[test]
    fn few_players_near_get_everything() {
        for (poses, states) in ten_seconds(POSE_FULL as u32, 5.0) {
            assert_eq!((poses, states), (223, 200));
        }
    }

    #[test]
    fn a_crowd_costs_no_more_however_big() {
        let poses = |n| ten_seconds(n, 0.5).iter().map(|g| g.0).sum::<usize>();
        let (small, big, huge) = (poses(POSE_THIRD as u32), poses(40), poses(80));
        assert_eq!(big, huge);
        assert!(big <= small + 5, "{small} {big}");
        // Everything of 40 would be 223 each.
        assert!(big * 3 < 40 * 223, "{big}");
        // The nearest still come each time, then half, then a third, then none.
        let got = ten_seconds(40, 0.5);
        assert_eq!(got[POSE_FULL - 1].0, 223);
        assert!((105..=115).contains(&got[POSE_HALF - 1].0), "{}", got[POSE_HALF - 1].0);
        assert!((70..=80).contains(&got[POSE_THIRD - 1].0), "{}", got[POSE_THIRD - 1].0);
        assert_eq!(got[39].0, 0);
        // Everyone's place still does.
        assert!(got.iter().all(|g| g.1 >= 95));
    }

    #[test]
    fn far_states_thin_out_but_changes_come_at_once() {
        let got = ten_seconds(3, 100.0);
        assert_eq!(got[0].1, 200);
        assert!((95..=105).contains(&got[1].1), "{}", got[1].1);
        assert!((60..=70).contains(&got[2].1), "{}", got[2].1);
        let (mut feed, now) = (Feed::default(), Instant::now());
        feed.rank(now, vec![(1, 300.0)], Vec::new());
        assert!(feed.state(Thing::Player(1), false, now));
        assert!(!feed.state(Thing::Player(1), false, now));
        assert!(feed.state(Thing::Player(1), true, now));
    }

    #[test]
    fn a_still_players_heartbeat_is_not_thinned_again() {
        // Every tier that gets poses at all gets each heartbeat, however
        // soon after the last; those who get none, none.
        let (mut feed, start) = (Feed::default(), Instant::now());
        let row: Vec<(u32, f32)> = (0..30).map(|i| (i, 1.0 + i as f32 * 0.5)).collect();
        feed.rank(start, row.clone(), Vec::new());
        for i in 0..30 {
            let apart = feed.slots[&Thing::Player(i)].pose;
            for n in 0..8u64 {
                let now = start + Duration::from_millis(n * 30);
                let beat = n % 2 == 0;
                let d = Some(row[i as usize].1);
                let goes = feed.pose(Thing::Player(i), d, now, beat);
                if beat {
                    assert_eq!(goes, apart.is_some(), "{i} {n}");
                }
            }
        }
    }

    #[test]
    fn one_at_the_end_of_the_order_does_not_flicker() {
        let (mut feed, now) = (Feed::default(), Instant::now());
        let row = |last: f32| (0..POSE_THIRD as u32 - 1).map(|i| (i, 1.0)).chain([(100, last), (101, 5.0)]).collect::<Vec<_>>();
        feed.rank(now, row(4.9), Vec::new());
        assert!(feed.pose(Thing::Player(100), Some(4.9), now, false));
        assert!(!feed.pose(Thing::Player(101), Some(5.0), now, false));
        feed.rank(now, row(5.1), Vec::new());
        assert!(feed.pose(Thing::Player(100), Some(5.1), now + Duration::from_secs(1), false));
    }

    #[test]
    fn players_come_before_other_people() {
        let (mut feed, now) = (Feed::default(), Instant::now());
        let peds = |n: u32| (0..n).map(|i| (i, 1.0, true, false)).collect::<Vec<_>>();
        let posed = |feed: &mut Feed| (0..30).filter(|&i| feed.pose(Thing::Object(i), Some(1.0), now, false)).count();
        feed.rank(now, Vec::new(), peds(30));
        assert_eq!(posed(&mut feed), PED_POSE[2]);
        let mut feed = Feed::default();
        feed.rank(now, (0..40).map(|i| (i, 2.0)).collect(), peds(30));
        assert_eq!(posed(&mut feed), 0);
    }

    #[test]
    fn a_priority_body_trades_pose_slots_without_moving_states() {
        let now = Instant::now();
        let mut objects: Vec<_> = (0..50).map(|id| (id, 1., true, false)).collect();
        objects.extend([(50, 20., true, false), (51, POSE_FAR + 1., true, false), (52, 2., false, true)]);
        let players = vec![(1, 2.), (2, 3.)];
        let mut ordinary = Feed::default();
        ordinary.rank(now, players.clone(), objects.clone());
        let mut feed = Feed::default();
        feed.rank_with_priority(now, players.clone(), objects.clone(), |_| false);
        assert_eq!(feed.slots[&Thing::Object(50)].pose, None);
        for (thing, was) in &ordinary.slots {
            assert_eq!(feed.slots[thing].pose, was.pose);
        }
        feed.rank_with_priority(now + RANK_EVERY, players, objects.clone(), |id| id >= 50);
        assert_eq!(feed.slots[&Thing::Object(50)].pose, Some(EACH));
        assert_eq!(feed.slots[&Thing::Object(50)].state, STATE_OTHER);
        for (thing, was) in &ordinary.slots {
            let slot = &feed.slots[thing];
            assert_eq!(slot.state, was.state);
            if matches!(thing, Thing::Player(_) | Thing::Object(51 | 52)) {
                assert_eq!(slot.pose, was.pose);
            }
        }
        // Even a pedestrian that already had a slot must give it up.
        for rate in [EACH, POSE_OTHER, POSE_EVERY_THIRD] {
            let count = |f: &Feed| f.slots.values().filter(|s| s.pose == Some(rate)).count();
            assert_eq!(count(&feed), count(&ordinary));
        }
        let mut full = Feed::default();
        full.rank_with_priority(now, (0..40).map(|i| (i, 2.)).collect(), objects, |id| id == 50);
        assert_eq!(full.slots[&Thing::Object(50)].pose, None);
        let mut distant = Feed::default();
        distant.rank_with_priority(now, vec![], vec![(50, POSE_NEAR + 1., true, false)], |_| true);
        assert_eq!(distant.slots[&Thing::Object(50)].pose, Some(POSE_OTHER));
    }

    /// States of object `id` that come in ten seconds, sent `gaps` ms apart
    /// in turn.
    fn object_states(feed: &mut Feed, id: u32, gaps: &[u64]) -> usize {
        // Each run well after the one before, whichever feed that was.
        static RUNS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let start = Instant::now() + Duration::from_secs(100 * RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let (mut at, mut got, mut turn) = (0, 0, 0);
        while at < 10_000 {
            got += usize::from(feed.state(Thing::Object(id), false, start + Duration::from_millis(at)));
            at += gaps[turn % gaps.len()];
            turn += 1;
        }
        got
    }

    #[test]
    fn a_kept_car_is_not_put_back_by_street_life() {
        let (mut feed, now) = (Feed::default(), Instant::now());
        // Forty parked cars and people nearer than a race's car 30 m off,
        // and more kept cars than are few.
        let mut objects: Vec<(u32, f32, bool, bool)> = (0..STATE_FULL[1] as u32).map(|i| (i, 5.0, i % 2 == 0, false)).collect();
        objects.extend((0..=STATE_FEW as u32).map(|i| (100 + i, 30.0, false, true)));
        feed.rank(now, Vec::new(), objects);
        assert_eq!(object_states(&mut feed, 100, &[50]), 200, "the race's car comes each time");
        assert_eq!(object_states(&mut feed, STATE_FULL[1] as u32 - 1, &[50]), 100, "the street life gives way");
        // The other way round they came ten times a second, as the street's own.
        let mut feed = Feed::default();
        let mut objects: Vec<(u32, f32, bool, bool)> = (0..STATE_FULL[1] as u32).map(|i| (i, 5.0, false, false)).collect();
        objects.push((100, 30.0, false, false));
        feed.rank(now, Vec::new(), objects);
        assert_eq!(object_states(&mut feed, 100, &[50]), 100);
    }

    #[test]
    fn a_few_kept_cars_come_each_time_farther_off() {
        let (mut feed, now) = (Feed::default(), Instant::now());
        let cars = |n: u32| -> Vec<(u32, f32, bool, bool)> {
            (0..n).map(|i| (i, 100.0, false, true)).chain([(900, 300.0, false, true), (901, 100.0, false, false)]).collect()
        };
        feed.rank(now, Vec::new(), cars(STATE_FEW as u32 - 1));
        assert_eq!(object_states(&mut feed, 0, &[50]), 200, "100 m off, each time");
        assert_eq!(object_states(&mut feed, 900, &[50]), 100, "300 m off, every other");
        assert_eq!(object_states(&mut feed, 901, &[50]), 100, "a parked car as before");
        // A crowd of them thins by distance as before.
        let mut feed = Feed::default();
        feed.rank(now, Vec::new(), cars(STATE_FEW as u32));
        assert_eq!(object_states(&mut feed, 0, &[50]), 100);
        assert!((66..=67).contains(&object_states(&mut feed, 900, &[50])));
    }

    #[test]
    fn thinned_states_keep_their_share_whatever_the_senders_frames() {
        let (mut feed, now) = (Feed::default(), Instant::now());
        feed.rank(now, Vec::new(), vec![(1, 100.0, false, false), (2, 300.0, false, false)]);
        // Twenty a second on the frames of a game at 30: 67 and 33 ms apart.
        // By the time alone the far one came 5.5 times a second, not 6.7.
        assert_eq!(object_states(&mut feed, 1, &[67, 33]), 100);
        assert!((66..=67).contains(&object_states(&mut feed, 2, &[67, 33])), "{}", object_states(&mut feed, 2, &[67, 33]));
        // Bunched by the network: three at once, then a wait.
        assert_eq!(object_states(&mut feed, 1, &[0, 0, 150]), 134);
        // One that says where it is once a second (a parked car) always comes.
        assert_eq!(object_states(&mut feed, 2, &[1000]), 10);
        // Fifteen a second (a game before 2026-12-14 at 60 frames): every third.
        assert_eq!(object_states(&mut feed, 2, &[67]), 50);
    }
}
