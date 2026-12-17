//! Lifecycle edges for moving NPC copies. Local IDs never leave this map.
//! "Shown" means a validated pre-step car with coordinates, NOT a rendered frame.
use super::{Guid, PlayerState, Slot, Vector3, flags};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

const REPORT: Duration = Duration::from_secs(15);
const LIMIT: usize = 256;
const OTHER: usize = 5;

#[derive(Default)]
struct Edges {
    distance: [u32; 5],
    age: [u32; 4],
    cause: [u32; 6],
}

fn band(d: f32) -> usize {
    if !d.is_finite() || d < 0.0 {
        4
    } else if d < 60.0 {
        0
    } else if d < 120.0 {
        1
    } else if d <= 200.0 {
        2
    } else {
        3
    }
}

fn inc(v: &mut u32) {
    *v = v.saturating_add(1);
}

impl Edges {
    fn add(&mut self, distance: usize, age: Duration, why: usize) {
        inc(&mut self.distance[distance]);
        inc(&mut self.age[match age.as_millis() {
            0..=499 => 0,
            500..=1999 => 1,
            2000..=4999 => 2,
            _ => 3,
        }]);
        inc(&mut self.cause[why]);
    }
}

struct Body {
    guid: Guid,
    at: Vector3,
    stamp: Instant,
}

struct Track {
    start: Instant,
    prev: Instant,
    reason: usize,
    // Keep the retired distance gate at index zero for existing stats readers.
    waits: [Duration; 6],
    body: Option<Body>,
    // Snapshot: no verified binding, off-target, near target, unknown.
    status: usize,
}

impl Track {
    fn new(now: Instant) -> Self {
        Self {
            start: now,
            prev: now,
            reason: OTHER,
            waits: [Duration::ZERO; 6],
            body: None,
            status: 3,
        }
    }

    fn end(&mut self, now: Instant, here: Option<Vector3>, why: usize, out: &mut Edges) {
        if let Some(old) = self.body.take() {
            let d = here
                .filter(|_| now.saturating_duration_since(old.stamp) <= Duration::from_millis(250))
                .map_or(4, |v| band(v.distance(old.at)));
            out.add(d, now.saturating_duration_since(self.start), why);
            *self = Self::new(now);
        }
    }
}

#[derive(Default)]
pub(super) struct Meter {
    tracks: BTreeMap<u32, Track>,
    shown: Edges,
    lost: Edges,
    overflow: bool,
    since: Option<Instant>,
}

fn counts(v: &[u32]) -> String {
    v.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
}

impl Meter {
    // Reset lifetimes on purge, without shortening the reporting interval.
    pub(super) fn purge(&mut self) {
        *self = Self {
            since: self.since,
            ..Self::default()
        };
    }

    pub(super) fn start_frame(&mut self, view: &super::View, here: Option<Vector3>, now: Instant) {
        self.tracks.retain(|id, t| {
            let Some(o) = view.objects.get(id).filter(|o| o.kind == super::ObjectKind::Ped) else {
                t.end(now, here, 0, &mut self.lost);
                return false;
            };
            if Some(o.owner) == view.id {
                return false;
            } // handed over, not removed
            t.status = 3;
            true
        });
    }

    pub(super) fn state(&mut self, id: u32, s: &PlayerState, d: Option<f32>, age: Duration, now: Instant) {
        let need = flags::DRIVER | flags::IN_VEHICLE;
        let active = s.vehicle != 0
            && s.flags & need == need
            && s.flags & flags::DEAD == 0
            && age <= Duration::from_secs(2)
            && d.is_some_and(|v| (0.0..=larp_net::server::RELEVANT).contains(&v));
        if !active && self.tracks.get(&id).is_none_or(|t| t.body.is_none()) {
            self.tracks.remove(&id);
            return;
        }
        if self.tracks.len() >= LIMIT && !self.tracks.contains_key(&id) {
            self.overflow |= active;
            return;
        }
        let t = self.tracks.entry(id).or_insert_with(|| Track::new(now));
        if t.body.is_none() {
            t.waits[t.reason] += now.saturating_duration_since(t.prev);
        }
        t.prev = now;
        t.reason = OTHER;
        if active {
            t.status = if t.body.is_some() { 4 } else { 0 };
        }
    }

    pub(super) fn observed(
        &mut self,
        id: u32,
        guid: Guid,
        at: Vector3,
        target: Vector3,
        here: Option<Vector3>,
        now: Instant,
    ) {
        let Some(t) = self.tracks.get_mut(&id) else { return };
        if !at.distance(target).is_finite() {
            t.status = 3;
            return;
        }
        if t.body.as_ref().is_some_and(|b| b.guid != guid) {
            let active = t.status != 3;
            t.end(now, here, 2, &mut self.lost);
            if active {
                t.status = 0;
            }
        }
        if t.status == 3 && t.body.is_none() {
            return;
        }
        if t.body.is_none() {
            let why = (0..6).max_by_key(|&i| t.waits[i]).unwrap_or(OTHER);
            self.shown.add(
                here.map_or(4, |v| band(v.distance(at))),
                now.saturating_duration_since(t.start),
                why,
            );
        }
        if t.status != 3 {
            t.status = if at.distance(target) > 8.0 { 1 } else { 2 };
        }
        t.body = Some(Body { guid, at, stamp: now });
    }

    pub(super) fn after(&mut self, id: u32, ped: Slot, car: Slot, here: Option<Vector3>, now: Instant) {
        let Some(t) = self.tracks.get_mut(&id) else { return };
        if let Some(b) = &t.body {
            if matches!(car, Slot::VerifyVehicle {guid,..} if guid == b.guid) {
                t.status = 3;
                return;
            }
            if car.guid() != Some(b.guid) {
                t.end(
                    now,
                    here,
                    if car.guid().is_some() { 2 } else { 1 },
                    &mut self.lost,
                );
            } else if t.status == 4 {
                t.status = 3;
            }
        }
        if t.body.is_none() {
            if car.guid().is_some() || matches!(car, Slot::VerifyVehicle { .. }) {
                t.status = 3;
            }
            t.reason = match (ped, car) {
                (Slot::Asked { .. }, _) => 2,
                (Slot::Have { .. }, Slot::None) => 3,
                (Slot::Have { .. }, Slot::Asked { .. } | Slot::VerifyVehicle { .. }) => 4,
                (Slot::None, _) => 1,
                _ => OTHER,
            };
        }
    }

    pub(super) fn finish(&mut self, now: Instant) {
        if now.saturating_duration_since(*self.since.get_or_insert(now)) < REPORT {
            return;
        }
        self.since = Some(now);
        let mut snap = [0; 4];
        for t in self.tracks.values() {
            inc(&mut snap[t.status.min(3)]);
        }
        let a = std::mem::take(&mut self.shown);
        let b = std::mem::take(&mut self.lost);
        let capped = std::mem::take(&mut self.overflow);
        if !capped && self.tracks.is_empty() && a.distance == [0; 5] && b.distance == [0; 5] {
            return;
        }
        crate::stats::event(format!(
            "ev=traffic_pop show={} wait={} why={} lost={} age={} end={} snap={} cap={}",
            counts(&a.distance),
            counts(&a.age),
            counts(&a.cause),
            counts(&b.distance),
            counts(&b.age),
            counts(&b.cause[..3]),
            counts(&snap),
            u8::from(capped)
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lifecycle_not_frame_counts() {
        assert_eq!(
            [59., 60., 120., 200., 201., f32::NAN].map(band),
            [0, 1, 2, 2, 3, 4]
        );
        let mut m = Meter::default();
        let start = Instant::now();
        let s = PlayerState {
            vehicle: 2,
            flags: flags::IN_VEHICLE | flags::DRIVER,
            ..Default::default()
        };
        let pos = Vector3::default();
        let car = Guid { low: 3, high: 4 };
        m.state(7, &s, Some(230.), Duration::ZERO, start);
        m.after(7, Slot::None, Slot::None, Some(pos), start);
        for secs in [2, 3] {
            let now = start + Duration::from_secs(secs);
            m.state(7, &s, Some(40.), Duration::ZERO, now);
            m.observed(7, car, pos, Vector3::new(40., 0., 0.), Some(pos), now);
            assert_eq!(m.tracks[&7].status, 1);
        }
        assert_eq!(m.shown.distance, [1, 0, 0, 0, 0]);
        assert_eq!(m.shown.age, [0, 0, 1, 0]);
        assert_eq!(m.shown.cause[1], 1);
        for _ in 0..2 {
            m.after(
                7,
                Slot::None,
                Slot::None,
                Some(pos),
                start + Duration::from_secs(4),
            );
        }
        assert_eq!(m.lost.distance, [0, 0, 0, 0, 1]);
    }
    #[test]
    fn waiting_is_bounded_and_stale_inputs_do_not_start_the_clock() {
        let mut m = Meter::default();
        let s = PlayerState {
            vehicle: 2,
            flags: flags::DRIVER | flags::IN_VEHICLE,
            ..Default::default()
        };
        let now = Instant::now();
        m.state(0, &s, Some(30.), Duration::from_secs(3), now);
        assert!(m.tracks.is_empty());
        for i in 0..=LIMIT {
            m.state(i as u32, &s, Some(40.), Duration::ZERO, now);
        }
        assert_eq!(m.tracks.len(), LIMIT);
        assert!(m.overflow);
        m.finish(now);
        m.purge();
        assert_eq!(m.since, Some(now));
        assert!(m.tracks.is_empty());
    }
}
