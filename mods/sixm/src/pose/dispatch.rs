//! A spectator can have a whole crowd closer than the officers they see.
use super::{Guid, NPC_AUDIENCE_M, NPC_EVERY_MS, NPC_PER_ROUND, NPC_POSE_BYTES};
use larp_net::world::DISPATCH;
use std::collections::HashSet;
use std::time::Duration;

// An officer walking and aiming already has native movement tasks. Playing
// the second game's partial skeleton over those tasks fights the local gait.
// Preserve close contact, including arrests, on the player's own timeline.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Officer {
    Local,
    Contact(u32),
    Shared,
}

fn presentation(
    s: &larp_net::PlayerState,
    owner: Option<(u32, f32)>,
    recent_fire: bool,
    moving: bool,
) -> Officer {
    use larp_net::flags;
    if !crate::npcs::effects::on_foot(s) {
        return Officer::Shared;
    }
    if recent_fire || s.flags & (flags::SHOOTING | flags::AIMING) != 0 {
        return Officer::Local;
    }
    if let Some((id, d)) = owner
        && (0.0..=CONTACT_M).contains(&d)
    {
        return Officer::Contact(id);
    }
    if moving {
        return Officer::Local;
    }
    Officer::Shared
}

const CONTACT_M: f32 = 1.65;

fn separation(a: &larp_net::PlayerState, b: &larp_net::PlayerState) -> f32 {
    (a.pos[0] - b.pos[0])
        .hypot(a.pos[1] - b.pos[1])
        .hypot(a.pos[2] - b.pos[2])
}

// There is no arrest flag. Match a single close officer with an actual
// player pose on the same clock, excluding gunfights and passing runners.
pub(crate) fn partner(view: &larp_net::View, owner: u32, now: std::time::Instant) -> Option<u32> {
    use larp_net::{flags, world};
    if view.mod_bits & world::DISPATCH_HANDOFF == 0
        || view.id == Some(owner)
        || view.object_poses.is_empty()
    {
        return None;
    }
    let fresh = |at| now.saturating_duration_since(at) <= Duration::from_millis(350);
    let stamp = |key| {
        let (_, packet, at) = view.pose_windows.get(&key)?.back()?;
        if !fresh(*at) {
            return None;
        }
        super::playback::read(packet)
    };
    let ready = |s: &larp_net::PlayerState| {
        crate::npcs::effects::on_foot(s)
            && s.flags & (flags::SHOOTING | flags::AIMING | flags::SPRINTING) == 0
            && (0.0..=3.5).contains(&s.speed)
    };
    let (p, at) = view.states.get(&owner)?;
    if !fresh(*at) || !ready(p) {
        return None;
    }
    let player_ms = stamp((false, owner))?;
    view.object_poses
        .keys()
        .filter_map(|&id| {
            let o = view.objects.get(&id)?;
            if o.owner != owner || o.owner_epoch != 0 || !world::dispatch_model(o.model) {
                return None;
            }
            let history = view.object_history.get(&id)?;
            let (s, seen) = history.back()?;
            let d = separation(s, p);
            if !fresh(*seen)
                || s.model != o.model
                || !ready(s)
                || !(0.0..=CONTACT_M).contains(&d)
                || player_ms.abs_diff(stamp((true, id))?) > 350
                || history
                    .iter()
                    .rev()
                    .take_while(|(_, t)| {
                        now.saturating_duration_since(*t) < Duration::from_millis(500)
                    })
                    .any(|(s, _)| s.flags & flags::SHOOTING != 0)
            {
                return None;
            }
            Some((d, id))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
        .map(|(_, id)| id)
}

pub(crate) fn officer(view: &larp_net::View, id: u32, now: std::time::Instant) -> Officer {
    use larp_net::{flags, world};
    if view.mod_bits & world::DISPATCH_HANDOFF == 0 {
        return Officer::Shared;
    }
    let Some(o) = view.objects.get(&id).filter(|o| {
        o.owner_epoch == 0 && Some(o.owner) != view.id && world::dispatch_model(o.model)
    }) else {
        return Officer::Shared;
    };
    let Some(history) = view.object_history.get(&id) else {
        return Officer::Shared;
    };
    let Some((s, seen)) = history.back() else {
        return Officer::Shared;
    };
    let fresh = |at| now.saturating_duration_since(at) < Duration::from_millis(500);
    if s.model != o.model || !fresh(*seen) || !crate::npcs::effects::on_foot(s) {
        return Officer::Shared;
    }
    let owner = view
        .states
        .get(&o.owner)
        .map(|(p, _)| (o.owner, separation(s, p)))
        .filter(|&(_, d)| d <= CONTACT_M && partner(view, o.owner, now) == Some(id));
    let mut firing = false;
    let mut moving = false;
    for (sample, at) in history.iter().rev() {
        if !fresh(*at) || sample.model != s.model || !crate::npcs::effects::on_foot(sample) {
            break;
        }
        firing |= sample.flags & flags::SHOOTING != 0;
        if now.saturating_duration_since(*at) < Duration::from_millis(200) {
            moving |= sample.speed > 0.45
                || sample.flags
                    & (flags::WALKING | flags::RUNNING | flags::SPRINTING | flags::AIMING)
                    != 0;
        }
    }
    presentation(s, owner, firing, moving)
}

#[test]
fn dispatch_keeps_contact_poses_but_leaves_the_gait_and_weapon_to_the_game() {
    let mut s = larp_net::PlayerState {
        health: 100,
        ..Default::default()
    };
    assert_eq!(presentation(&s, None, false, true), Officer::Local);
    assert_eq!(
        presentation(&s, Some((4, 1.)), false, true),
        Officer::Contact(4)
    );
    assert_eq!(presentation(&s, Some((4, 1.)), true, true), Officer::Local);
    assert_eq!(
        presentation(&s, Some((4, 6.)), false, false),
        Officer::Shared
    );
    assert_eq!(
        presentation(&s, Some((4, 2.5)), false, true),
        Officer::Local
    );
    s.flags = larp_net::flags::AIMING;
    assert_eq!(presentation(&s, Some((4, 1.)), false, true), Officer::Local);
    assert_eq!(presentation(&s, None, false, false), Officer::Local);
    s.flags = larp_net::flags::RAGDOLL;
    assert_eq!(presentation(&s, Some((4, 1.)), true, true), Officer::Shared);
}

pub(super) struct Candidate {
    pub id: u32,
    pub ped: Guid,
    pub here: f32,
    pub audience: f32,
}

pub(super) struct Round {
    pub contact: Option<u32>,
    officers: HashSet<u32>,
    officer_bytes: usize,
    remaining: usize,
}

impl Round {
    pub(super) fn order(
        bits: u32,
        near: &mut [Candidate],
        on_foot: impl Fn(u32, Guid) -> bool,
    ) -> Self {
        // Check ownership once per candidate, outside the sort.
        let officers: HashSet<_> = near
            .iter()
            .filter(|n| {
                bits & DISPATCH != 0
                    && (0.0..=NPC_AUDIENCE_M).contains(&n.here)
                    && on_foot(n.id, n.ped)
            })
            .map(|n| n.id)
            .collect();
        let contact = near
            .iter()
            .filter(|n| n.here <= 3. && officers.contains(&n.id))
            .min_by(|a, b| a.here.total_cmp(&b.here).then(a.id.cmp(&b.id)))
            .map(|n| n.id);
        near.sort_by(|a, b| {
            let key = |n: &Candidate| (Some(n.id) != contact, !officers.contains(&n.id));
            key(a).cmp(&key(b)).then(a.audience.total_cmp(&b.audience))
        });
        // Reserve a full pose for an arrest first. Divide the rest between
        // officers so a single busy rig cannot crowd out its neighbours.
        let remaining = NPC_PER_ROUND * NPC_POSE_BYTES;
        let reserved = usize::from(contact.is_some());
        let share =
            (remaining - reserved * larp_net::MAX_POSE) / (officers.len() - reserved).max(1);
        Self {
            contact,
            officers,
            officer_bytes: share.clamp(NPC_POSE_BYTES, larp_net::MAX_POSE),
            remaining,
        }
    }

    pub(super) fn officer(&self, id: u32) -> bool {
        self.officers.contains(&id)
    }

    // Missing one sample during an exit should not hide a whole second
    // of motion. Give an unavailable rig one round off between attempts.
    pub(super) fn resting(&self, id: u32, since: Duration) -> bool {
        if self.contact == Some(id) {
            false
        } else if self.officer(id) {
            since.as_millis() < 2 * NPC_EVERY_MS
        } else {
            since < Duration::from_secs(1)
        }
    }

    pub(super) fn limit(&self, id: u32) -> usize {
        if self.contact == Some(id) {
            larp_net::MAX_POSE
        } else if self.officer(id) {
            self.officer_bytes
        } else {
            NPC_POSE_BYTES
        }
    }

    // Count actual bytes. Shrinking every other packet could drop it below
    // the 40 turns needed for the playback clock.
    pub(super) fn spend(&mut self, bytes: usize) -> bool {
        let Some(left) = self.remaining.checked_sub(bytes) else {
            return false;
        };
        self.remaining = left;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pose::{HEADER, Motion, encode, playback, unpack};

    #[test]
    fn dispatch_pairs_one_close_officer_with_current_poses_from_the_same_game() {
        use larp_net::{NetObject, ObjectKind, PlayerState, View, world};
        use std::{collections::VecDeque, sync::Arc, time::Instant};
        let now = Instant::now();
        let mut v = View::default();
        v.mod_bits = world::DISPATCH_HANDOFF;
        let mut motion = Motion::default();
        motion.observe(vec![([0., 0., 0., 1.], [0.; 4]); 64], &[1.; 64]);
        motion.shifted.fill(true);
        let mut packet = encode(1, 2, &motion, &[true; 64], larp_net::MAX_POSE);
        playback::stamp(&mut packet, 100);
        let pose = (1, Arc::<[u8]>::from(packet), now);
        let q = Arc::new(VecDeque::from([pose.clone()]));
        let p = PlayerState {
            health: 100,
            time: 100,
            ..Default::default()
        };
        v.states.insert(8, (p, now));
        v.pose_windows.insert((false, 8), q.clone());
        for (id, x) in [(3, 1.), (2, 1.), (4, 2.)] {
            let s = PlayerState {
                model: 0xe0d227a44387b3e9,
                pos: [x, 0., 0.],
                ..p
            };
            v.objects.insert(
                id,
                NetObject {
                    id,
                    owner: 8,
                    owner_epoch: 0,
                    kind: ObjectKind::Ped,
                    model: s.model,
                    auto_place: false,
                    pos: s.pos,
                    heading: 0.,
                    tag: 0,
                    parked_source: None,
                    street: None,
                    paint_epoch: None,
                    paint: None,
                    looks: None,
                },
            );
            v.object_history.insert(id, VecDeque::from([(s, now)]));
            v.object_poses.insert(id, pose.clone());
            v.pose_windows.insert((true, id), q.clone());
        }
        assert_eq!(partner(&v, 8, now), Some(2));
        assert_eq!(officer(&v, 2, now), Officer::Contact(8));
        assert_ne!(officer(&v, 3, now), Officer::Contact(8));
        v.objects.get_mut(&2).unwrap().owner_epoch = 1;
        assert_eq!(partner(&v, 8, now), Some(3));
        assert_eq!(partner(&v, 8, now + Duration::from_millis(400)), None);
        v.pose_windows.remove(&(false, 8));
        assert_eq!(partner(&v, 8, now), None);
    }

    fn candidate(id: u32, here: f32, audience: f32) -> Candidate {
        Candidate {
            id,
            ped: Guid {
                low: u64::from(id),
                high: 1,
            },
            here,
            audience,
        }
    }

    #[test]
    fn officer_at_the_player_precedes_a_crowd_nearer_the_observer() {
        let mut near: Vec<_> = (1..=12).map(|id| candidate(id, 20., id as f32)).collect();
        near.push(candidate(13, 2., 14.));
        near.push(candidate(14, 0.8, 15.));
        near.push(candidate(15, 0.5, 16.));
        let round = Round::order(DISPATCH, &mut near, |id, _| id == 13 || id == 14);
        assert_eq!(near[0].id, 14);
        assert_eq!(round.limit(14), larp_net::MAX_POSE);
        assert_eq!(near[1].id, 13);
        assert!(
            near[2..]
                .iter()
                .all(|n| round.limit(n.id) == NPC_POSE_BYTES)
        );
        assert!(near[2..].windows(2).all(|p| p[0].audience <= p[1].audience));
    }

    #[test]
    fn active_officers_beyond_contact_range_get_poses_before_the_crowd() {
        let mut near: Vec<_> = (1..=12).map(|id| candidate(id, 20., id as f32)).collect();
        near.push(candidate(13, 14., 22.));
        near.push(candidate(14, 24., 18.));
        let round = Round::order(DISPATCH, &mut near, |id, _| id >= 13);
        assert_eq!(round.contact, None);
        assert_eq!((near[0].id, near[1].id), (14, 13));
        assert!(round.limit(14) > NPC_POSE_BYTES);
        assert!(round.limit(13) > NPC_POSE_BYTES);
        assert_eq!(round.limit(1), NPC_POSE_BYTES);
    }

    #[test]
    fn several_active_officers_share_the_existing_pose_budget() {
        let mut near: Vec<_> = (1..=7)
            .map(|id| candidate(id, id as f32, id as f32))
            .collect();
        let mut round = Round::order(DISPATCH, &mut near, |_, _| true);
        assert_eq!(round.limit(1), larp_net::MAX_POSE);
        for n in near {
            let bytes = round.limit(n.id);
            assert!((NPC_POSE_BYTES..=larp_net::MAX_POSE).contains(&bytes));
            assert!(round.spend(bytes));
        }
        assert!(!round.spend(NPC_POSE_BYTES));
    }

    #[test]
    fn a_missed_sample_retries_sooner_when_a_driver_gets_out() {
        let mut near = [
            candidate(1, 1., 5.),
            candidate(2, 20., 4.),
            candidate(3, 5., 8.),
        ];
        let round = Round::order(DISPATCH, &mut near, |id, _| id != 3);
        assert!(!round.resting(1, Duration::ZERO));
        assert!(round.resting(2, Duration::from_millis(100)));
        assert!(!round.resting(2, Duration::from_millis(200)));
        assert!(round.resting(3, Duration::from_millis(200)));
        assert!(!round.resting(3, Duration::from_secs(1)));
    }

    #[test]
    fn ordinary_order_without_an_agreed_nearby_officer_on_foot() {
        for (bits, distance, owned) in [
            (0, 1., true),
            (DISPATCH, NPC_AUDIENCE_M + 1., true),
            (DISPATCH, f32::NAN, true),
            (DISPATCH, 1., false),
        ] {
            let mut near = [candidate(1, distance, 10.), candidate(2, 20., 2.)];
            let round = Round::order(bits, &mut near, |id, _| id == 1 && owned);
            assert_eq!(near[0].id, 2);
            assert_eq!(round.limit(1), NPC_POSE_BYTES);
        }
    }

    #[test]
    fn close_pose_keeps_all_animated_turns_inside_the_round_budget() {
        let mut near = [candidate(1, 1., 10.)];
        let mut round = Round::order(DISPATCH, &mut near, |_, _| true);
        let mut motion = Motion::default();
        motion.observe(vec![([0., 0., 0., 1.], [0.; 4]); 560], &[1.; 560]);
        motion.shifted.fill(true);
        let worth: Vec<_> = (0..560).map(|i| i < 80).collect();
        let mut packet = encode(1, 2, &motion, &worth, round.limit(1));
        playback::stamp(&mut packet, 100);
        assert_eq!(playback::read(&packet), Some(100));
        let pose = unpack(&packet[HEADER..], 560).unwrap();
        assert_eq!(pose.q.iter().flatten().count(), 80);
        assert!(packet.len() > NPC_POSE_BYTES && round.spend(packet.len()));
        for _ in 0..8 {
            assert!(round.spend(NPC_POSE_BYTES));
        }
        assert!(!round.spend(NPC_POSE_BYTES));
        assert!(round.spend(NPC_PER_ROUND * NPC_POSE_BYTES - packet.len() - 8 * NPC_POSE_BYTES));
        assert!(!round.spend(1));
    }
}
