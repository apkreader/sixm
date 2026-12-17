//! Short presentation events share the officer's ordinary motion samples.
use super::*;
use larp_mod_api::script::{entity, ped, weapon};
use std::collections::VecDeque;

const FRESH: Duration = Duration::from_millis(350);

pub(crate) fn on_foot(s: &PlayerState) -> bool {
    s.health > 0
        && s.vehicle == 0
        && s.flags & (flags::DEAD | flags::IN_VEHICLE | flags::RAGDOLL) == 0
}

fn armed(hash: u64) -> bool {
    hash != 0 && hash != world::UNARMED && hash < u64::from(u32::MAX)
}

fn in_world(point: [f32; 3]) -> bool {
    point.iter().all(|n| n.is_finite() && n.abs() < 100_000.)
}

fn valid_aim(from: [f32; 3], point: [f32; 3]) -> bool {
    if point == [0.; 3] || !in_world(from) || !in_world(point) {
        return false;
    }
    let [x, y, z] = point;
    let distance = (x - from[0]).hypot(y - from[1]).hypot(z - from[2]);
    (0.25..=larp_net::world::PATROL_RANGE).contains(&distance)
}

// The target's chest is a visual approximation. No hit or damage is inferred.
fn target(m: &Mod, officer: Guid, firing: bool) -> Option<[f32; 3]> {
    let g = ped::get_current_target_for_ped(m, officer)?;
    if !g.is_some()
        || g == officer
        || !world::exists(m, g)
        || entity::is_entity_a_ped(m, g) != Some(true)
    {
        return None;
    }
    if !firing && (ped::is_ped_in_combat(m, officer, g) != Some(true) || world::is_dead(m, g)) {
        return None;
    }
    let p = game::coords(m, g)?;
    ([p.x, p.y, p.z] != [0.; 3]).then_some([p.x, p.y, p.z + 0.45])
}

// A firing frame may fall between network ticks. Store the point then, before
// the officer turns to face someone else. The GUID never leaves this game.
#[derive(Clone, Copy)]
pub(super) struct Shot {
    at: Instant,
    weapon: u64,
    point: Option<[f32; 3]>,
}

pub(super) fn shot(m: &Mod, officer: Guid, from: Vector3, at: Instant) -> Shot {
    let weapon = world::weapon(m, officer);
    let point = if armed(weapon) && game::in_any_vehicle(m, officer) == Some(false) {
        target(m, officer, true).filter(|&p| valid_aim([from.x, from.y, from.z], p))
    } else {
        None
    };
    Shot { at, weapon, point }
}

pub(super) fn tracking(m: &Mod, officer: Guid, state: &PlayerState) -> Option<[f32; 3]> {
    if weapon::is_weapon_a_gun(m, state.weapon as i32) != Some(true)
        || ped::is_ped_reloading(m, officer) != Some(false)
        || ped::is_ped_in_melee_combat(m, officer) != Some(false)
    {
        return None;
    }
    target(m, officer, false)
}

pub(super) fn publish(
    pending: Option<Shot>,
    now: Instant,
    state: &mut PlayerState,
    track: impl FnOnce(&PlayerState) -> Option<[f32; 3]>,
) {
    if !on_foot(state) || state.flags & flags::RELOADING != 0 {
        return;
    }
    let shot = pending.filter(|s| now.saturating_duration_since(s.at) <= FRESH);
    if shot.is_some() {
        state.flags |= flags::SHOOTING;
    }
    if !armed(state.weapon) {
        return;
    }
    let point = match shot {
        Some(s) if s.weapon == state.weapon => s.point,
        Some(_) => None,
        None => track(state),
    };
    if let Some(point) = point.filter(|&p| valid_aim(state.pos, p)) {
        state.aim = point;
        if shot.is_none() {
            state.flags |= flags::AIMING;
        }
    }
}

// The shot itself plays only through cue(). Keep the weapon raised for the
// normal aiming task without firing again on held or interpolated samples.
pub(crate) fn present(s: &mut PlayerState, cue: Option<([f32; 3], u64, u32)>) {
    let tracking = s.flags & (flags::AIMING | flags::SHOOTING) == flags::AIMING;
    s.flags &= !(flags::AIMING | flags::SHOOTING);
    if s.vehicle != 0 || s.flags & flags::IN_VEHICLE != 0 {
        return; // Vehicle damage uses the same three floats.
    }
    let point = std::mem::take(&mut s.aim);
    if !on_foot(s) || s.flags & flags::RELOADING != 0 || !armed(s.weapon) {
        return;
    }
    let fired = cue.filter(|&(p, w, _)| w == s.weapon && valid_aim(s.pos, p));
    if let Some(aim) = fired
        .map(|c| c.0)
        .or_else(|| (tracking && valid_aim(s.pos, point)).then_some(point))
    {
        s.aim = aim;
        s.flags |= flags::AIMING;
    }
}

// Use the original timeline. A flag on an interpolated or held frame
// would repeat for as long as that frame stays on screen.
pub(crate) fn cue(
    seen: &mut Option<u32>,
    history: &VecDeque<(PlayerState, Instant)>,
    upto: u32,
    now: Instant,
) -> Option<([f32; 3], u64, u32)> {
    let latest = &history.back()?.0;
    let newer = |a: u32, b: u32| (a.wrapping_sub(b) as i32) > 0;
    let Some(last) = seen.filter(|&last| !newer(last, latest.seq) && on_foot(latest)) else {
        *seen = Some(latest.seq);
        return None;
    };
    if last == latest.seq {
        return None;
    }
    let mut result = None;
    for (s, at) in history.iter().filter(|(s, _)| newer(s.seq, last)) {
        if newer(s.time, upto) {
            break;
        }
        *seen = Some(s.seq);
        if !on_foot(s) || s.model != latest.model {
            result = None;
            continue;
        }
        if s.flags & flags::SHOOTING == 0
            || !s.heading.is_finite()
            || !in_world(s.pos)
            || now.saturating_duration_since(*at) > FRESH
            || upto.wrapping_sub(s.time) > FRESH.as_millis() as u32
        {
            continue;
        }
        let point = if armed(s.weapon) && valid_aim(s.pos, s.aim) {
            s.aim
        } else {
            // Older senders and shots without a readable target only have facing.
            let [dx, dy, _] = world::forward(0., s.heading.to_radians());
            let [x, y, z] = s.pos;
            [x + 20. * dx, y + 20. * dy, z + 0.45]
        };
        if valid_aim(s.pos, point) {
            result = Some((point, s.weapon, s.seq));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(seq: u32) -> PlayerState {
        PlayerState {
            health: 100,
            model: 0xe0d227a44387b3e9,
            time: seq * 100,
            seq,
            ..Default::default()
        }
    }

    #[test]
    fn dispatch_event_between_updates_goes_once_and_never_uses_vehicle_data() {
        let now = Instant::now();
        let shot = Shot {
            at: now,
            weapon: 0,
            point: None,
        };
        let mut pending = Some(shot);
        let mut state = sample(10);
        publish(pending.take(), now + SEND_EVERY, &mut state, |_| None);
        assert_ne!(state.flags & flags::SHOOTING, 0);
        assert_eq!(state.aim, [0.; 3]);
        let mut next = sample(11);
        publish(pending.take(), now + SEND_EVERY, &mut next, |_| None);
        assert_eq!(next.flags, 0);
        for mut s in [
            PlayerState {
                vehicle: 7,
                aim: [1., 2., 3.],
                ..next
            },
            PlayerState {
                flags: flags::IN_VEHICLE,
                ..next
            },
            PlayerState {
                flags: flags::DEAD,
                ..next
            },
            PlayerState { health: 0, ..next },
        ] {
            let before = s;
            publish(Some(shot), now, &mut s, |_| panic!("no on-foot aim"));
            present(&mut s, Some(([4., 5., 6.], 0, 10)));
            assert_eq!(s, before);
        }
        let late = now + Duration::from_secs(1);
        publish(Some(shot), late, &mut next, |_| None);
        assert_eq!(next.flags, 0);
    }

    #[test]
    fn a_shot_keeps_its_original_target_across_send_and_playback_frames() {
        let now = Instant::now();
        let point = [10., -4., 7.5];
        let weapon = 0x362c_337e;
        let shot = Shot {
            at: now,
            weapon,
            point: Some(point),
        };
        let mut firing = PlayerState {
            weapon,
            ..sample(2)
        };
        publish(Some(shot), now + SEND_EVERY, &mut firing, |_| {
            panic!("target already captured")
        });
        assert_eq!(firing.flags, flags::SHOOTING);
        assert_eq!(firing.aim, point);
        let mut expired = PlayerState {
            weapon,
            ..sample(3)
        };
        let late = now + Duration::from_secs(1);
        publish(Some(shot), late, &mut expired, |_| None);
        assert_eq!(expired.flags, 0);
        assert_eq!(expired.aim, [0.; 3]);
        let mut later = PlayerState {
            weapon,
            ..sample(3)
        };
        let history = VecDeque::from([(firing, now), (later, now)]);
        let mut seen = Some(1);
        let shot = cue(&mut seen, &history, 300, now);
        assert_eq!(shot, Some((point, weapon, 2)));
        present(&mut later, shot);
        assert_eq!(later.aim, point);
        assert_eq!(later.flags, flags::AIMING);
        present(&mut firing, cue(&mut seen, &history, 300, now));
        assert_eq!(firing.flags, 0);
        assert_eq!(firing.aim, [0.; 3]);
    }

    #[test]
    fn a_bad_remote_shot_point_falls_back_to_facing_without_aiming_during_a_reload() {
        let now = Instant::now();
        let mut firing = PlayerState {
            flags: flags::SHOOTING,
            heading: 0.,
            weapon: 0x362c_337e,
            aim: [f32::NAN; 3],
            ..sample(2)
        };
        let history = VecDeque::from([(firing, now)]);
        let shot = cue(&mut Some(1), &history, 200, now);
        assert_eq!(shot, Some(([0., 20., 0.45], firing.weapon, 2)));
        firing.flags |= flags::RELOADING;
        present(&mut firing, shot);
        assert_eq!(firing.flags, flags::RELOADING);
        assert_eq!(firing.aim, [0.; 3]);
    }

    #[test]
    fn non_firing_aim_requires_an_armed_live_officer_and_a_nearby_target() {
        let now = Instant::now();
        let target = [4., 3., 1.];
        let armed = PlayerState {
            weapon: 0x362c_337e,
            ..sample(1)
        };
        let mut state = armed;
        publish(None, now, &mut state, |_| Some(target));
        present(&mut state, None);
        assert_eq!(state.aim, target);
        assert_eq!(state.flags, flags::AIMING);
        for mut invalid in [
            PlayerState {
                weapon: world::UNARMED,
                ..armed
            },
            PlayerState {
                flags: flags::RELOADING,
                ..armed
            },
            PlayerState {
                flags: flags::RAGDOLL,
                ..armed
            },
            PlayerState { health: 0, ..armed },
        ] {
            publish(None, now, &mut invalid, |_| panic!("must not sample aim"));
            invalid.flags |= flags::AIMING;
            invalid.aim = target;
            present(&mut invalid, None);
            assert_eq!(invalid.aim, [0.; 3]);
            assert_eq!(invalid.flags & flags::AIMING, 0);
        }
        for bad in [[0.; 3], [f32::NAN; 3], [f32::INFINITY; 3], [800., 2., 3.]] {
            let mut s = armed;
            publish(None, now, &mut s, |_| Some(bad));
            assert_eq!(s.flags, 0);
            s.flags = flags::AIMING;
            s.aim = bad;
            present(&mut s, Some((bad, armed.weapon, 1)));
            assert_eq!(s.aim, [0.; 3]);
            assert_eq!(s.flags, 0);
        }
    }

    #[test]
    fn dispatch_playback_catches_a_short_event_without_repeating_or_rewinding() {
        let t = Instant::now();
        let event = PlayerState {
            flags: flags::SHOOTING,
            heading: 90.,
            ..sample(2)
        };
        let history = VecDeque::from([(sample(1), t), (event, t), (sample(3), t)]);
        let mut seen = Some(1);
        assert!(cue(&mut seen, &history, 100, t).is_none());
        let (point, _, seq) = cue(&mut seen, &history, 300, t).unwrap();
        assert_eq!(seq, 2);
        assert!(point[0] < 0. && point[1].abs() < 0.001);
        assert!(cue(&mut seen, &history, 300, t).is_none());
        assert!(cue(&mut None, &history, 300, t).is_none());
        assert!(cue(&mut Some(1), &history, 300, t + Duration::from_secs(1)).is_none());
        for last in [
            PlayerState {
                flags: flags::DEAD,
                ..sample(3)
            },
            PlayerState {
                vehicle: 5,
                ..sample(3)
            },
            PlayerState {
                heading: f32::NAN,
                ..event
            },
        ] {
            let mut h = history.clone();
            if last.seq == 2 {
                h[1].0 = last;
            } else {
                h[2].0 = last;
            }
            assert!(cue(&mut Some(1), &h, 300, t).is_none());
        }
    }
}
