//! Keep one local car while its remote driver changes to a parked object.
use super::*;
#[path = "patrol_drive.rs"]
pub(super) mod approach;
use larp_net::{
    NetObject,
    world::{DISPATCH, EMERGENCY_VEHICLES},
};

#[derive(Debug)]
pub(super) struct Arrival {
    owner: u32,
    model: u64,
    at: [f32; 3],
    seen: Instant,
    pub(super) exited: bool,
    align_tried: bool,
    drive: approach::Drive,
    pub(super) appearance: crate::vehicle_looks::PatrolLooks,
}

fn private_driver(s: &PlayerState) -> bool {
    let driver = flags::IN_VEHICLE | flags::DRIVER;
    s.vehicle != 0
        && s.seat_parent == 0
        && s.seat == -1
        && s.health > 0
        && s.flags & (driver | flags::DEAD) == driver
        && (larp_net::world::dispatch_model(s.model)
            || larp_net::world::rescue_driver(s.model, s.vehicle))
}

impl Arrival {
    fn new(owner: u32, s: &PlayerState, now: Instant) -> Self {
        Self {
            owner,
            model: s.vehicle,
            at: s.pos,
            seen: now,
            exited: false,
            align_tried: false,
            drive: Default::default(),
            appearance: Default::default(),
        }
    }

    // Match the server's first-exit window and the original driver's retry deadline.
    fn can_wait(&self, bits: u32, owner: u32, s: &PlayerState, now: Instant) -> bool {
        let age = now.saturating_duration_since(self.seen);
        bits & EMERGENCY_VEHICLES != 0
            && self.owner == owner
            && foot_sample(s)
            && s.seat == larp_net::NO_SEAT
            && age <= Duration::from_secs(12)
            && (self.exited
                || (age <= Duration::from_secs(4) && v3(self.at).distance(v3(s.pos)) <= 4.))
    }

    fn matches(&self, car: &NetObject) -> bool {
        self.exited
            && self.owner == car.owner
            && self.model == car.model
            && v3(self.at).distance(v3(car.pos)) <= 4.
    }
}

pub(super) fn observe(
    m: &Mod,
    p: &mut Puppet,
    view: &View,
    o: &NetObject,
    s: &PlayerState,
    now: Instant,
    seen: Instant,
) {
    let active = view.mod_bits & DISPATCH != 0 && o.owner_epoch == 0 && o.model == s.model;
    if active && private_driver(s) && p.riding.is_none() {
        if p.patrol
            .as_ref()
            .is_none_or(|a| a.owner != o.owner || a.model != s.vehicle || a.exited)
        {
            approach::cancel(m, p);
            p.patrol = Some(Box::new(Arrival::new(o.owner, s, seen)));
        } else if let Some(a) = &mut p.patrol {
            a.at = s.pos;
            a.seen = seen;
        }
        return;
    }
    approach::cancel(m, p);
    let Some(a) = &mut p.patrol else { return };
    if active
        && a.can_wait(view.mod_bits, o.owner, s, now)
        && let Slot::Have { guid, model } = p.vehicle
        && model == a.model
    {
        if !a.exited {
            a.exited = true;
            if world::model_of(m, guid) == Some(model) && car_is_clear(m, guid) {
                crate::far_cars::forget(m, guid);
                crate::drive::release(m, guid, true);
                p.lights.stop_horn_and_reset(m, guid);
            }
        }
        return;
    }
    // A held car cannot become a new driver's private car by model alone.
    if (a.exited || (foot_sample(s) && p.ped.guid().is_none()))
        && let Slot::Have { guid, model } = p.vehicle
    {
        if world::model_of(m, guid) == Some(model) {
            retire_car(m, guid);
        }
        p.vehicle = Slot::None;
    }
    p.patrol = None;
}

// A ped creation can still be awaiting proof. Use the same slot and request
// key as step, so resolving the ped never makes a second car.
pub(super) fn without_ped(
    m: &Mod,
    p: &mut Puppet,
    view: &View,
    o: &NetObject,
    s: &PlayerState,
    history: &VecDeque<(PlayerState, Instant)>,
    now: Instant,
) {
    if p.ped.guid().is_some() || !private_driver(s) || p.patrol.is_none() || p.riding.is_some() {
        return;
    }
    let Some((_, seen)) = history.back() else {
        return;
    };
    if now.saturating_duration_since(*seen) > Duration::from_millis(700) {
        return;
    }
    drive_slot(
        m,
        &mut p.vehicle,
        Some(VehicleKey::Npc(o.id)),
        s.vehicle,
        v3(s.pos),
        s.heading,
        None,
        VehicleQueue::Patrol,
    );
    let Some(car) = p.vehicle.guid() else {
        return;
    };
    if prepare(m, p, view, o.id, o.owner, car, s.vehicle) {
        return;
    }
    let motion = latest_motion(history, s, now).filter(|_| view.players.contains_key(&o.owner));
    steer_vehicle(
        m,
        None,
        p,
        car,
        s,
        confirmed_stationary(history, now),
        owner_fresh(history, now),
        false,
        "npc_copy",
        o.id,
        Some((
            EntityRef::Object(o.id),
            o.owner,
            crate::far_cars::Tier::Traffic,
        )),
        motion,
    );
}

pub(super) fn prepare(
    m: &Mod,
    p: &mut Puppet,
    view: &View,
    id: u32,
    owner: u32,
    car: Guid,
    model: u64,
) -> bool {
    if !view.vehicle_looks {
        return false;
    }
    let Some(a) = p.patrol.as_mut().filter(|a| {
        !a.exited
            && a.owner == owner
            && a.model == model
            && a.seen.elapsed() <= Duration::from_millis(700)
    }) else {
        return false;
    };
    let looks = view.objects.get(&id).and_then(|o| o.looks.as_ref());
    a.appearance.prepare(m, id, owner, car, model, looks)
}

fn paired_officer(view: &View, car: &NetObject) -> Option<u32> {
    if view.mod_bits & EMERGENCY_VEHICLES == 0
        || car.kind != ObjectKind::Vehicle
        || car.owner_epoch != 0
        || Some(car.owner) == view.id
        || car.auto_place
        || car.street.is_some()
        || car.tag & larp_net::PARKED_TAG == 0
        || !car.parked_source.is_some_and(|(id, _)| id == car.owner)
    {
        return None;
    }
    let (&id, _) = view.parked_patrols.iter().find(|(_, v)| **v == car.id)?;
    let o = view.objects.get(&id)?;
    (o.owner == car.owner
        && o.owner_epoch == 0
        && o.kind == ObjectKind::Ped
        && larp_net::world::responder_model(o.model))
    .then_some(id)
}

#[derive(Debug, PartialEq, Eq)]
enum Parking {
    Reuse,
    Align,
    Replace,
    Wait,
}

// The local driver may have stopped on a different part of the street.
// Only move the empty car over a short, clear stretch of the same road.
// Otherwise let the parked object use its ordinary checked spawn site.
fn parking(
    at: Vector3,
    target: Vector3,
    ready: impl FnOnce() -> bool,
    clear: impl FnOnce(Vector3, f32) -> bool,
) -> Parking {
    let gap = at.distance(target);
    if !gap.is_finite() {
        return Parking::Wait;
    }
    if gap <= 4. {
        return Parking::Reuse;
    }
    if !ready() {
        return Parking::Wait;
    }
    if gap > 12. || (at.z - target.z).abs() > 1.5 {
        return Parking::Replace;
    }
    let middle = Vector3::new(
        (at.x + target.x) * 0.5,
        (at.y + target.y) * 0.5,
        (at.z + target.z) * 0.5,
    );
    if clear(middle, gap * 0.5 + PLACE_CLEAR) {
        Parking::Align
    } else {
        Parking::Replace
    }
}

// A reliable grant can beat the interpolated exit or the seat readback.
// Err means defer creation while that same private copy is still present.
pub(crate) fn promote(m: &Mod, view: &View, car: &NetObject) -> Result<Option<Slot>, ()> {
    let Some(id) = paired_officer(view, car) else {
        return Ok(None);
    };
    let (guid, align_tried) = {
        let ps = puppets();
        let Some(p) = ps.by_object.get(&id) else {
            return Ok(None);
        };
        let Some(a) = p.patrol.as_ref() else {
            return Ok(None);
        };
        let Slot::Have { guid, model } = p.vehicle else {
            return Ok(None);
        };
        if model != car.model || a.owner != car.owner {
            return Ok(None);
        }
        if !a.matches(car) {
            return Err(());
        }
        (guid, a.align_tried)
    };
    if retired(guid)
        || !car_is_clear(m, guid)
        || crate::parked::protected_car(guid)
        || crate::is_ours(guid)
        || crate::objects::is_object(guid)
        || world::model_of(m, guid) != Some(car.model)
        || !crate::parked::stationary_and_unoccupied(m, guid)
    {
        return Err(());
    }
    let at = game::coords(m, guid).ok_or(())?;
    let target = v3(car.pos);
    let recovery = parking(
        at,
        target,
        || {
            use larp_mod_api::script::entity;
            !crate::tp::busy()
                && car.heading.is_finite()
                && crate::flight::kind(m, car.model) == crate::flight::Kind::Ground
                && entity::is_entity_dead(m, guid) == Some(false)
                && entity::is_entity_in_air(m, guid) == Some(false)
                && entity::has_collision_loaded_around_entity(m, guid) == Some(true)
                && !view.states.values().any(|(s, seen)| {
                    seen.elapsed() <= Duration::from_secs(2)
                        && s.seat_parent == car.id
                        && s.flags & flags::IN_VEHICLE != 0
                })
                && view.object_states.get(&car.id).is_none_or(|(s, seen)| {
                    seen.elapsed() <= Duration::from_secs(2)
                        && s.vehicle == car.model
                        && (0.0..=0.35).contains(&s.speed)
                        && v3(s.pos).distance(target) <= 1.
                })
                && known_clear(
                    crate::far_cars::from_us(target),
                    || world::closest_vehicle_read(m, target, 4., 0),
                    || world::closest_ped_read(m, target, 4.),
                )
        },
        |mid, radius| {
            !align_tried
                && crate::far_cars::from_us(mid).is_some_and(|d| d > radius)
                && world::others_near(m, mid, radius, false, |g| g == guid) == Some(false)
                && world::others_near(m, mid, radius, true, |_| false) == Some(false)
        },
    );
    match recovery {
        Parking::Wait => return Err(()),
        Parking::Align => {
            // Try once. If the title ignores the move, fall back to normal
            // creation on the next verified empty, stationary readback.
            let mut ps = puppets();
            let p = ps.by_object.get_mut(&id).ok_or(())?;
            if p.vehicle.guid() != Some(guid) {
                return Err(());
            }
            p.patrol
                .as_mut()
                .filter(|a| a.matches(car))
                .ok_or(())?
                .align_tried = true;
            drop(ps);
            let _ = world::set_coords_heading_no_offset(m, guid, target, car.heading);
            return Err(());
        }
        Parking::Replace => {
            retire_car(m, guid);
            if !retired(guid) {
                return Err(());
            }
        }
        Parking::Reuse => {}
    }
    let mut ps = puppets();
    let p = ps.by_object.get_mut(&id).ok_or(())?;
    if p.vehicle.guid() != Some(guid) || !p.patrol.as_ref().is_some_and(|a| a.matches(car)) {
        return Err(());
    }
    p.patrol = None;
    p.seated_check = None;
    let slot = std::mem::take(&mut p.vehicle);
    drop(ps);
    let reused = recovery == Parking::Reuse;
    crate::stats::event(format!("ev=patrol_park reused={}", u8::from(reused)));
    Ok(reused.then_some(slot))
}

#[cfg(test)]
mod tests {
    use super::*;
    use larp_net::world::{DISPATCH, EMERGENCY_VEHICLES};

    fn driver() -> PlayerState {
        PlayerState {
            model: 0xe0d227a44387b3e9,
            vehicle: 77,
            health: 100,
            seat: -1,
            flags: flags::IN_VEHICLE | flags::DRIVER,
            ..Default::default()
        }
    }

    fn foot() -> PlayerState {
        PlayerState {
            vehicle: 0,
            flags: 0,
            seat: larp_net::NO_SEAT,
            ..driver()
        }
    }

    #[test]
    fn only_a_live_private_patrol_can_load_a_car_while_the_ped_is_pending() {
        let s = driver();
        assert!(private_driver(&s));
        for other in [
            foot(),
            PlayerState { seat: 0, ..s },
            PlayerState {
                seat_parent: 9,
                ..s
            },
            PlayerState { model: 123, ..s },
            PlayerState { health: 0, ..s },
            PlayerState {
                flags: s.flags | flags::DEAD,
                ..s
            },
        ] {
            assert!(!private_driver(&other));
        }
    }

    #[test]
    fn emergency_priority_requires_the_correct_crew() {
        let emt = PlayerState {
            model: 0x6134999300302880,
            vehicle: 0x3b0670bea7102573,
            ..driver()
        };
        let fire = PlayerState {
            model: 0xea63208e69650ea6,
            vehicle: 0x9f174535f0776a5b,
            ..driver()
        };
        assert!(private_driver(&emt) && private_driver(&fire));
        assert!(!private_driver(&PlayerState {
            vehicle: fire.vehicle,
            ..emt
        }));
        assert!(!private_driver(&PlayerState {
            vehicle: 77,
            ..fire
        }));
    }

    #[test]
    fn first_exit_keeps_the_same_patrol_and_repeated_foot_states_cannot_extend_it() {
        let now = Instant::now();
        let mut a = Arrival::new(2, &driver(), now);
        let bits = DISPATCH | EMERGENCY_VEHICLES;
        assert!(!a.can_wait(DISPATCH, 2, &foot(), now));
        assert!(!a.can_wait(bits, 3, &foot(), now));
        assert!(!a.can_wait(
            bits,
            2,
            &PlayerState {
                pos: [5., 0., 0.],
                ..foot()
            },
            now
        ));
        assert!(!a.can_wait(bits, 2, &foot(), now + Duration::from_secs(5)));
        assert!(a.can_wait(bits, 2, &foot(), now));
        a.exited = true;
        assert!(a.can_wait(
            bits,
            2,
            &PlayerState {
                pos: [8., 0., 0.],
                ..foot()
            },
            now + Duration::from_secs(6)
        ));
        assert!(!a.can_wait(bits, 2, &foot(), now + Duration::from_secs(13)));
    }

    #[test]
    fn patrol_parking_reuses_a_clear_short_approach_and_never_crosses_traffic() {
        let target = Vector3::default();
        let at = |x| Vector3::new(x, 0., 0.);
        assert_eq!(
            parking(at(4.), target, || unreachable!(), |_, _| unreachable!()),
            Parking::Reuse
        );
        assert_eq!(
            parking(at(8.), target, || false, |_, _| unreachable!()),
            Parking::Wait
        );
        assert_eq!(
            parking(
                at(8.),
                target,
                || true,
                |mid, radius| {
                    assert_eq!(mid.x, 4.);
                    assert!(radius >= 4. + PLACE_CLEAR);
                    true
                }
            ),
            Parking::Align
        );
        assert_eq!(
            parking(at(8.), target, || true, |_, _| false),
            Parking::Replace
        );
        assert_eq!(
            parking(at(35.), target, || true, |_, _| unreachable!()),
            Parking::Replace
        );
        assert_eq!(
            parking(
                Vector3::new(0., 0., 7.),
                target,
                || true,
                |_, _| unreachable!()
            ),
            Parking::Replace
        );
        assert_eq!(
            parking(
                at(f32::NAN),
                target,
                || unreachable!(),
                |_, _| unreachable!()
            ),
            Parking::Wait
        );
    }

    #[test]
    fn server_link_and_matching_car_are_required_even_with_two_identical_parked_models() {
        let mut view = View::default();
        view.id = Some(3);
        view.mod_bits = DISPATCH | EMERGENCY_VEHICLES;
        let s = driver();
        let ped = larp_net::NetObject {
            auto_place: false,
            id: 5,
            owner: 2,
            kind: ObjectKind::Ped,
            model: s.model,
            pos: s.pos,
            heading: 0.,
            tag: 1,
            parked_source: None,
            street: None,
            paint_epoch: None,
            paint: None,
            owner_epoch: 0,
            looks: None,
        };
        let car = larp_net::NetObject {
            kind: ObjectKind::Vehicle,
            id: 7,
            model: 77,
            tag: larp_net::PARKED_TAG | 2,
            parked_source: Some((2, 0)),
            ..ped.clone()
        };
        view.objects.insert(5, ped);
        assert_eq!(paired_officer(&view, &car), None);
        view.parked_patrols.insert(5, 7);
        assert_eq!(paired_officer(&view, &car), Some(5));
        for other in [
            larp_net::NetObject {
                id: 8,
                ..car.clone()
            },
            larp_net::NetObject {
                owner: 3,
                ..car.clone()
            },
            larp_net::NetObject {
                tag: 0,
                ..car.clone()
            },
            larp_net::NetObject {
                owner_epoch: 1,
                ..car.clone()
            },
        ] {
            assert_eq!(paired_officer(&view, &other), None);
        }
        let mut a = Arrival::new(2, &s, Instant::now());
        assert!(!a.matches(&car));
        a.exited = true;
        assert!(a.matches(&car));
        assert!(!a.matches(&larp_net::NetObject {
            model: 78,
            ..car.clone()
        }));
        assert!(!a.matches(&larp_net::NetObject {
            pos: [9., 0., 0.],
            ..car
        }));
    }
}
