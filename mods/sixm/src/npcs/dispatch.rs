//! A local emergency response can be outside the usual population owner's game.

use super::*;
use larp_net::server::MAX_PEDS_EACH;
use larp_net::world::{
    DISPATCH, DISPATCH_HANDOFF, EMERGENCY_VEHICLES, PATROL_APPROACH, PATROL_RANGE, dispatch_model,
    rescue_driver, rescue_model,
};

const REMEMBER: Duration = Duration::from_secs(30);

// While alone we have no network object to outlive the last star. Keep
// identities only. On arrival the normal scan must prove each actor again.
#[derive(Default)]
pub(super) struct Recent {
    sample: Option<(Guid, Instant)>,
    officers: Vec<(f32, Guid, u64)>,
}

impl Recent {
    pub(super) fn refresh(&mut self, player: Option<Guid>, now: Instant) {
        if self.sample.is_some_and(|(owner, at)| {
            Some(owner) != player || now.saturating_duration_since(at) >= REMEMBER
        }) {
            self.sample = None;
            self.officers.clear();
        }
    }

    fn record(
        &mut self,
        owner: Guid,
        now: Instant,
        actors: impl IntoIterator<Item = (f32, Guid, u64)>,
    ) {
        self.sample = Some((owner, now));
        self.officers.clear();
        for (distance, ped, model) in actors {
            if !(0.0..=100.0).contains(&distance) || self.contains(ped, model) {
                continue;
            }
            let i = self.officers.partition_point(|(d, ..)| *d <= distance);
            if i < MAX_PEDS_EACH {
                if self.officers.len() == MAX_PEDS_EACH {
                    self.officers.pop();
                }
                self.officers.insert(i, (distance, ped, model));
            }
        }
    }

    fn contains(&self, ped: Guid, model: u64) -> bool {
        self.officers
            .iter()
            .any(|&(_, g, m)| g == ped && m == model)
    }
}

pub(super) fn remember(m: &Mod, view: &View, player: Guid, here: Vector3, turn: f32, now: Instant) {
    let actors = people_around(m, here, turn).into_iter().filter_map(|ped| {
        let model = world::model_of(m, ped)?;
        if !dispatch_model(model) || is_shared(ped) || world::is_dead(m, ped) {
            return None;
        }
        let car = world::vehicle_of(m, ped);
        if !native(m, view, player, ped, model, car)
            || car.is_some_and(|c| traffic_driver(m, c, player) != Some(ped))
        {
            return None;
        }
        Some((game::coords(m, ped)?.distance(here), ped, model))
    });
    // The scan itself takes the NPC lock during ownership checks.
    let mut recent = with(|s| std::mem::take(&mut s.recent));
    recent.record(player, now, actors);
    with(|s| s.recent = recent);
}

pub(super) fn enabled(bits: u32, quiet: bool, racing: bool) -> bool {
    !quiet && bits & DISPATCH != 0 && crate::combat::police_allowed(bits, racing)
}

pub(super) fn leaving(bits: u32, epoch: u32, model: u64) -> bool {
    epoch != 0 && bits & DISPATCH_HANDOFF != 0 && dispatch_model(model)
}

pub(super) fn rescue(bits: u32, model: u64, car: u64) -> bool {
    bits & EMERGENCY_VEHICLES != 0 && rescue_driver(model, car)
}

// A station worker can be handed over as ordinary ambient traffic. Require
// a driver state or a server-confirmed link to the responder's parked car.
pub(super) fn rescue_handoff(view: &View, id: u32, model: u64) -> bool {
    view.mod_bits & EMERGENCY_VEHICLES != 0
        && view.mod_bits & DISPATCH_HANDOFF != 0
        && rescue_model(model)
        && (view.patrol_returns.contains_key(&id)
            || view.parked_patrols.contains_key(&id)
            || view.object_states.get(&id).is_some_and(|(s, _)| {
                s.model == model && sample_matches(true, s) && rescue_driver(model, s.vehicle)
            }))
}

// Rendering trails the network. The last sample may already report death
// even though the body here is still standing. Allow the same gap during
// an arrest as the server's dispatch_heir.
pub(super) fn live_handoff(view: &View, id: u32, model: u64, now: Instant) -> bool {
    view.object_states.get(&id).is_some_and(|(s, at)| {
        s.model == model
            && s.health > 0
            && s.flags & flags::DEAD == 0
            && now.saturating_duration_since(*at) <= Duration::from_secs(12)
    })
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Promotion {
    Remove,
    Wait,
    Ready,
}

pub(super) fn promotion(terminal: bool, health: Option<i32>, blocked: Option<&str>) -> Promotion {
    if terminal
        || health.is_some_and(|hp| hp <= 0)
        || matches!(blocked, Some("dead_or_dying" | "missing"))
    {
        Promotion::Remove
    } else if health.is_none() || blocked.is_some() {
        Promotion::Wait
    } else {
        Promotion::Ready
    }
}

// An out-of-range Share is refused without a reply, reserving the
// handle for five seconds even if the driver reaches us on the next scan.
pub(super) fn can_request(alive: bool, distance: f32, approach: bool) -> bool {
    let radius = if approach { PATROL_RANGE } else { 100. };
    alive && (0.0..=radius).contains(&distance)
}

fn start(stars: Option<i32>, model: u64) -> bool {
    matches!(stars, Some(1..=6)) && dispatch_model(model)
}

fn eligible(bits: u32, stars: Option<i32>, model: u64, car: Option<u64>, remembered: bool) -> bool {
    start(stars, model)
        || (remembered && dispatch_model(model))
        || car.is_some_and(|vehicle| rescue(bits, model, vehicle))
}

// The server checks its own, possibly newer, view of both positions.
fn observed(
    approach: bool,
    here: Vector3,
    at: Vector3,
    others: impl Iterator<Item = ([f32; 3], Duration)>,
) -> bool {
    let viewer = if approach { PATROL_RANGE } else { 120. };
    can_request(true, here.distance(at), approach)
        && others.into_iter().any(|([x, y, z], age)| {
            age <= Duration::from_secs(2) && at.distance(Vector3::new(x, y, z)) <= viewer
        })
}

pub(super) fn nearby(view: &View, here: Vector3, at: Vector3, now: Instant, driving: bool) -> bool {
    observed(
        driving && view.mod_bits & PATROL_APPROACH != 0,
        here,
        at,
        view.states
            .iter()
            .filter(|(id, (s, _))| {
                Some(**id) != view.id && s.health > 0 && s.flags & flags::DEAD == 0
            })
            .map(|(_, (s, received))| (s.pos, now.saturating_duration_since(*received))),
    )
}

impl Npcs {
    pub(super) fn has_room(&self) -> bool {
        self.mine.len() + self.pending.len() < MAX_PEDS_EACH
    }

    // Let pending answers and removals settle before yielding another slot.
    pub(super) fn can_make_room(&self) -> bool {
        self.mine.len() >= MAX_PEDS_EACH
            && self.pending.is_empty()
            && self.mine.values().all(|x| x.remove_requested.is_none())
    }
}

// Keep at most one candidate for this scan. Use the walker's live position
// and distance to the closest player, including the owner and other viewers.
#[derive(Default)]
pub(super) struct Spare(Option<(f32, u32, Guid)>);

impl Spare {
    pub(super) fn consider(
        &mut self,
        id: u32,
        ped: Guid,
        at: Vector3,
        players: &[(u32, [f32; 3])],
    ) {
        let mut nearest = f32::INFINITY;
        for &(_, [x, y, z]) in players {
            let d = at.distance(Vector3::new(x, y, z));
            if !d.is_finite() || d <= COVERAGE_RADIUS {
                return;
            }
            nearest = nearest.min(d);
        }
        if nearest.is_finite() && self.0.is_none_or(|(far, ..)| nearest > far) {
            self.0 = Some((nearest, id, ped));
        }
    }

    pub(super) fn take_for(&mut self, distance: f32) -> Option<(u32, Guid)> {
        self.0
            .take_if(|(far, ..)| *far > distance)
            .map(|(_, id, ped)| (id, ped))
    }
}

pub(super) fn priority(
    view: &View,
    stars: Option<i32>,
    ped: Guid,
    model: u64,
    here: Vector3,
    at: Vector3,
    now: Instant,
    car: Option<u64>,
) -> bool {
    let remembered = dispatch_model(model) && with(|s| s.recent.contains(ped, model));
    if !eligible(view.mod_bits, stars, model, car, remembered)
        || !nearby(view, here, at, now, car.is_some())
    {
        return false;
    }
    // A copy being made may not have a bound handle yet.
    if view.object_states.iter().any(|(id, (s, seen))| {
        now.saturating_duration_since(*seen) <= REPLICA_MAX_AGE
            && view.objects.get(id).is_some_and(|o| {
                o.kind == ObjectKind::Ped && Some(o.owner) != view.id && o.model == model
            })
            && at.distance(Vector3::new(s.pos[0], s.pos[1], s.pos[2])) <= 1.8
    }) {
        return false;
    }
    true
}

fn native_actor(mission: Option<bool>, population: Option<i32>) -> bool {
    mission == Some(false) && crate::race::games_own(population)
}

fn verified_driver(ped: Guid, seat: Option<Option<Guid>>) -> bool {
    seat == Some(Some(ped))
}

pub(super) fn seat_ready(
    ped: Guid,
    seated: Option<bool>,
    car: bool,
    driver: Option<Option<Guid>>,
) -> bool {
    seated == Some(car) && (!car || verified_driver(ped, driver))
}

// On exit the wheel can be empty before the ped leaves the car. Skip
// those samples for at most one scan. A confirmed new driver wins at once.
fn changing_seat(
    age: Option<Duration>,
    car: bool,
    seated: Option<bool>,
    driver: Option<Option<Guid>>,
) -> bool {
    age.is_some_and(|t| t < SCAN_EVERY)
        && (seated != Some(car) || (car && driver.flatten().is_none()))
}

pub(super) fn between_seats(m: &Mod, ped: Guid, car: Option<Guid>, last: Option<Instant>) -> bool {
    changing_seat(
        last.map(|t| t.elapsed()),
        car.is_some(),
        game::in_any_vehicle(m, ped),
        car.and_then(|g| world::seat_occupant(m, g, -1)),
    )
}

// Validation and state sampling use independent vehicle reads. They must
// agree before the remote driver can lose or acquire its car.
pub(super) fn sample_matches(driving: bool, state: &PlayerState) -> bool {
    let mask = flags::IN_VEHICLE | flags::DRIVER;
    if driving {
        state.vehicle != 0 && state.seat == -1 && state.flags & mask == mask
    } else {
        state.vehicle == 0 && state.flags & mask == 0
    }
}

/// Recheck ownership after the share, including when a driver gets out.
/// A pending player model swap and a script taking control both end it.
pub(super) fn native(
    m: &Mod,
    view: &View,
    player: Guid,
    ped: Guid,
    model: u64,
    car: Option<Guid>,
) -> bool {
    let mission = |g| {
        m.call(n::IS_ENTITY_A_MISSION_ENTITY, &Args::new().guid(g))
            .map(|r| r.bool())
    };
    let population = |g| {
        m.call(n::GET_ENTITY_POPULATION_TYPE, &Args::new().guid(g))
            .map(|r| r.int())
    };
    if ped == player
        || crate::is_ours(ped)
        || crate::skin::is_own(ped)
        || puppets::is_puppet(ped)
        || crate::objects::is_object(ped)
        || !world::exists(m, ped)
        || world::model_of(m, ped) != Some(model)
        || !native_actor(mission(ped), population(ped))
        || game::coords(m, ped).is_none_or(|at| puppets::pending_player_ped(ped, model, at))
        || game::in_any_vehicle(m, ped) != Some(car.is_some())
    {
        return false;
    }
    let Some(car) = car else { return true };
    if !traffic()
        || !world::exists(m, car)
        || !native_actor(mission(car), population(car))
        || crate::is_ours(car)
        || crate::parked::protected_car(car)
        || !crate::objects::private_car(view, car)
        || world::vehicle_of(m, ped) != Some(car)
        || !verified_driver(ped, world::seat_occupant(m, car, -1))
    {
        return false;
    }
    let clear = match game::in_any_vehicle(m, player) {
        Some(false) => true,
        Some(true) => world::vehicle_of(m, player).is_some_and(|v| v != car),
        None => false,
    };
    clear
        && world::model_of(m, car)
            .zip(game::coords(m, car))
            .is_some_and(|(vehicle, at)| {
                vehicle != 0
                    && (!rescue_model(model) || rescue(view.mod_bits, model, vehicle))
                    && !puppets::possible_copy(car, vehicle, at)
            })
}

#[cfg(test)]
mod tests {
    use super::*;
    use larp_net::world::SHARED_WANTED;

    const OFFICER: u64 = 0xe0d227a44387b3e9;
    const EMT: u64 = 0x6134999300302880;
    const AMBULANCE: u64 = 0x3b0670bea7102573;
    const FIREFIGHTER: u64 = 0xea63208e69650ea6;
    const FIRE_TRUCK: u64 = 0x9f174535f0776a5b;

    #[test]
    fn rescue_priority_requires_a_matching_driver_and_vehicle_even_with_stars() {
        let bits = DISPATCH | SHARED_WANTED | EMERGENCY_VEHICLES;
        for (ped, car, wrong) in [
            (EMT, AMBULANCE, FIRE_TRUCK),
            (FIREFIGHTER, FIRE_TRUCK, AMBULANCE),
        ] {
            assert!(eligible(bits, None, ped, Some(car), false));
            assert!(eligible(bits, Some(0), ped, Some(car), false));
            assert!(!eligible(
                bits & !EMERGENCY_VEHICLES,
                Some(5),
                ped,
                Some(car),
                false
            ));
            assert!(!eligible(bits, Some(5), ped, Some(wrong), false));
            assert!(!eligible(bits, Some(5), ped, Some(42), false));
            assert!(!eligible(bits, Some(5), ped, None, true));
            assert!(!eligible(bits, Some(5), 42, Some(car), false));
        }
        assert!(eligible(bits, Some(2), OFFICER, None, false));
        assert!(eligible(bits, Some(0), OFFICER, None, true));
        assert!(!eligible(bits, Some(0), OFFICER, Some(AMBULANCE), false));
    }

    #[test]
    fn a_rescue_handoff_needs_evidence_of_the_vehicle_after_getting_out() {
        let mut view = View::default();
        view.mod_bits = DISPATCH | SHARED_WANTED | DISPATCH_HANDOFF | EMERGENCY_VEHICLES;
        let id = 4;
        let now = Instant::now();
        let driver = PlayerState {
            model: EMT,
            health: 100,
            seat: -1,
            vehicle: AMBULANCE,
            flags: flags::IN_VEHICLE | flags::DRIVER,
            ..Default::default()
        };
        assert!(!rescue_handoff(&view, id, EMT));
        view.object_states.insert(id, (driver, now));
        assert!(rescue_handoff(&view, id, EMT));
        assert!(!rescue_handoff(&view, id, FIREFIGHTER));
        view.object_states.get_mut(&id).unwrap().0.seat = 0;
        assert!(!rescue_handoff(&view, id, EMT));
        view.object_states.remove(&id);
        view.patrol_returns.insert(id, 17);
        assert!(rescue_handoff(&view, id, EMT));
        view.mod_bits &= !EMERGENCY_VEHICLES;
        assert!(!rescue_handoff(&view, id, EMT));
    }

    #[test]
    fn only_a_negotiated_driver_extends_the_approach_range() {
        let entering = Vector3::new(390., 0., 0.);
        let origin = Vector3::default();
        let mut view = View::default();
        view.states.insert(
            2,
            (
                PlayerState {
                    health: 100,
                    ..Default::default()
                },
                Instant::now(),
            ),
        );
        let sees = |view: &View, driving| nearby(view, origin, entering, Instant::now(), driving);
        assert!(!sees(&view, true));
        view.mod_bits = PATROL_APPROACH;
        assert!(sees(&view, true));
        assert!(!sees(&view, false));
        assert!(!can_request(true, 401., true));
        assert!(can_request(true, 400., true));
        assert!(!can_request(false, 120., true));
        view.states.get_mut(&2).unwrap().0.pos[0] = -30.;
        assert!(!sees(&view, true));
    }

    #[test]
    fn approaching_cars_wait_for_server_range_before_claiming_the_driver() {
        assert!(!can_request(true, 125., false));
        assert!(!can_request(true, f32::NAN, false));
        assert!(can_request(true, 100., false));
        assert!(can_request(true, 90., false));
        assert!(!can_request(false, 1., false));
    }

    #[test]
    fn only_a_transferred_officer_leaves_under_the_new_owner() {
        let bits = DISPATCH | SHARED_WANTED | larp_net::world::DISPATCH_HANDOFF;
        assert!(leaving(bits, 1, OFFICER));
        assert!(!leaving(bits, 0, OFFICER));
        assert!(!leaving(bits, 1, 123));
        assert!(!leaving(DISPATCH | SHARED_WANTED, 1, OFFICER));
    }

    #[test]
    fn a_terminal_officer_cannot_be_promoted_from_a_delayed_live_copy() {
        let now = Instant::now();
        let alive = PlayerState {
            model: OFFICER,
            health: 100,
            ..Default::default()
        };
        let mut view = View::default();
        assert!(!live_handoff(&view, 7, OFFICER, now));
        for state in [
            PlayerState {
                flags: flags::DEAD,
                ..alive
            },
            PlayerState { health: 0, ..alive },
            PlayerState { model: 1, ..alive },
        ] {
            view.object_states.insert(7, (state, now));
            assert!(!live_handoff(&view, 7, OFFICER, now));
        }
        // A fade at arrest can outlast the normal visibility window.
        view.object_states.insert(7, (alive, now));
        assert!(live_handoff(
            &view,
            7,
            OFFICER,
            now + Duration::from_secs(4)
        ));
        assert!(!live_handoff(
            &view,
            7,
            OFFICER,
            now + Duration::from_secs(13)
        ));
    }

    #[test]
    fn a_live_owner_sample_cannot_revive_a_dead_or_dying_copy() {
        assert_eq!(promotion(true, Some(100), None), Promotion::Remove);
        assert_eq!(promotion(false, Some(0), None), Promotion::Remove);
        assert_eq!(
            promotion(false, Some(100), Some("dead_or_dying")),
            Promotion::Remove
        );
        assert_eq!(promotion(false, None, None), Promotion::Wait);
        for blocked in ["ragdoll", "falling", "getting_up", "unreadable"] {
            assert_eq!(promotion(false, Some(100), Some(blocked)), Promotion::Wait);
        }
        assert_eq!(promotion(false, Some(100), None), Promotion::Ready);
    }

    #[test]
    fn a_transferred_officer_waits_for_a_proven_driver_seat_or_exit() {
        let ped = Guid { low: 1, high: 1 };
        let other = Guid { low: 2, high: 1 };
        assert!(seat_ready(ped, Some(false), false, None));
        assert!(seat_ready(ped, Some(true), true, Some(Some(ped))));
        assert!(!seat_ready(ped, None, false, None));
        assert!(!seat_ready(ped, Some(true), false, None));
        assert!(!seat_ready(ped, Some(false), true, Some(Some(ped))));
        for driver in [None, Some(None), Some(Some(other))] {
            assert!(!seat_ready(ped, Some(true), true, driver));
        }
    }

    #[test]
    fn late_join_only_remembers_exact_officers_from_the_same_life() {
        let now = Instant::now();
        let owner = Guid { low: 1, high: 1 };
        let officer = Guid { low: 2, high: 1 };
        let other = Guid { low: 2, high: 2 };
        let mut recent = Recent::default();
        recent.record(owner, now, [(3., officer, OFFICER)]);
        recent.refresh(Some(owner), now + Duration::from_secs(29));
        assert!(recent.contains(officer, OFFICER));
        assert!(!recent.contains(officer, 1));
        assert!(!recent.contains(other, OFFICER));
        recent.refresh(Some(owner), now + REMEMBER);
        assert!(!recent.contains(officer, OFFICER));
        for current in [None, Some(other)] {
            recent.record(owner, now, [(3., officer, OFFICER)]);
            recent.refresh(current, now);
            assert!(!recent.contains(officer, OFFICER));
        }
    }

    #[test]
    fn a_full_pursuit_remembers_nearest_live_candidates_instead_of_pool_order() {
        let mut recent = Recent::default();
        let owner = Guid { low: 1, high: 1 };
        let ped = |low| Guid { low, high: 2 };
        recent.record(
            owner,
            Instant::now(),
            (1..=100).rev().map(|n| (n as f32, ped(n), OFFICER)),
        );
        assert_eq!(recent.officers.len(), MAX_PEDS_EACH);
        assert!(recent.contains(ped(1), OFFICER));
        assert!(recent.contains(ped(7), OFFICER));
        assert!(recent.contains(ped(12), OFFICER));
        assert!(recent.contains(ped(96), OFFICER));
        assert!(!recent.contains(ped(97), OFFICER));
    }

    #[test]
    fn pursuit_is_negotiated_and_requires_stars_only_to_start() {
        let both = SHARED_WANTED | DISPATCH;
        assert!(enabled(both, false, false));
        assert!(!enabled(SHARED_WANTED, false, false));
        assert!(!enabled(DISPATCH, false, false));
        assert!(!enabled(both, true, false));
        assert!(!enabled(both, false, true));
        for stars in [None, Some(-1), Some(0), Some(7)] {
            assert!(!start(stars, OFFICER));
        }
        assert!(start(Some(1), OFFICER));
        assert!(!start(Some(5), 0x3544d53f5e91b166)); // story deputy
        let origin = Vector3::default();
        let fresh = ([0.; 3], Duration::ZERO);
        assert!(observed(false, origin, origin, [fresh].into_iter()));
    }

    #[test]
    fn a_pursuit_stays_local_to_both_games() {
        let here = Vector3::default();
        let at = Vector3::new(100., 0., 0.);
        let fresh = Duration::from_secs(2);
        let seen = |x, age| observed(false, here, at, [([x, 0., 0.], age)].into_iter());
        assert!(seen(220., fresh));
        assert!(!seen(220.1, fresh));
        assert!(!seen(100., fresh + Duration::from_millis(1)));
        assert!(!seen(f32::NAN, fresh));
        assert!(!observed(false, here, at, std::iter::empty()));
        assert!(!observed(
            false,
            here,
            Vector3::new(100.1, 0., 0.),
            [([100., 0., 0.], fresh)].into_iter()
        ));
    }

    #[test]
    fn officers_share_the_existing_owner_budget_including_pending_and_removing() {
        let now = Instant::now();
        let mut npcs = Npcs::default();
        for id in 1..=96 {
            let guid = Guid {
                low: u64::from(id),
                high: 1,
            };
            assert!(npcs.has_room(), "officer {id}");
            npcs.mine.insert(
                id,
                Mine {
                    driving: false,
                    dispatch: id <= 12,
                    trip: None,
                    fired: None,
                    guid,
                    last_sent: Some(now),
                    dead_since: None,
                    remove_requested: None,
                    looks_sender: Default::default(),
                },
            );
        }
        assert!(!npcs.has_room());
        assert!(npcs.can_make_room());
        assert!(npcs.mine.get_mut(&96).unwrap().ask_remove(now));
        assert!(!npcs.has_room(), "waiting for removal");
        assert!(!npcs.can_make_room(), "one removal at a time");
        let gone = npcs.mine.remove(&96).unwrap();
        assert!(npcs.has_room());
        npcs.pending.insert(
            97,
            Pending {
                guid: gone.guid,
                since: now,
                model: OFFICER,
                pos: [0.; 3],
                dispatch: true,
            },
        );
        assert!(!npcs.has_room());
        assert!(!npcs.can_make_room(), "wait for the pending answer");
        npcs.expire(now + PENDING_WAIT);
        assert!(npcs.has_room());
    }

    #[test]
    fn only_a_farther_walker_outside_everyones_local_crowd_can_give_way() {
        let players = [(1, [0.; 3]), (2, [100., 0., 0.])];
        let at = |x| Vector3::new(x, 0., 0.);
        let mut spare = Spare::default();
        let g = Guid { low: 1, high: 1 };
        spare.consider(1, g, at(95.), &players);
        spare.consider(2, g, at(2.), &players);
        spare.consider(3, g, at(f32::NAN), &players);
        assert_eq!(spare.take_for(1.), None);
        spare.consider(4, g, at(-80.), &players);
        spare.consider(5, g, at(-65.), &players);
        assert_eq!(spare.take_for(90.), None, "the walker is closer");
        assert_eq!(spare.take_for(20.), Some((4, g)));
        assert_eq!(spare.take_for(20.), None, "only one per scan");
    }

    #[test]
    fn never_relay_an_unverified_actor_or_another_drivers_car() {
        let g = Guid { low: 7, high: 1 };
        let other = Guid { low: 8, high: 1 };
        assert!(native_actor(Some(false), Some(4)));
        for pop in [None, Some(-1), Some(0), Some(7), Some(8)] {
            assert!(!native_actor(Some(false), pop));
        }
        assert!(!native_actor(Some(true), Some(4)));
        assert!(!native_actor(None, Some(4)));
        assert!(verified_driver(g, Some(Some(g))));
        for driver in [None, Some(None), Some(Some(other))] {
            assert!(!verified_driver(g, driver));
        }
    }

    #[test]
    fn patrol_does_not_publish_a_dismount_between_two_seat_reads() {
        let foot = PlayerState {
            model: OFFICER,
            ..Default::default()
        };
        let drive = PlayerState {
            vehicle: 42,
            seat: -1,
            flags: flags::IN_VEHICLE | flags::DRIVER,
            ..foot
        };
        assert!(sample_matches(true, &drive));
        assert!(sample_matches(false, &foot));
        assert!(!sample_matches(true, &foot));
        assert!(!sample_matches(false, &drive));
        assert!(!sample_matches(true, &PlayerState { seat: 0, ..drive }));
        assert!(!sample_matches(
            false,
            &PlayerState {
                vehicle: 0,
                ..drive
            }
        ));
    }

    #[test]
    fn a_driver_getting_out_skips_uncertain_seat_samples_without_reissuing_the_share() {
        let fresh = Some(SEND_CAR_EVERY);
        assert!(changing_seat(fresh, true, Some(true), Some(None)));
        assert!(changing_seat(fresh, false, Some(true), None));
        assert!(changing_seat(fresh, true, None, None));
        assert!(!changing_seat(fresh, false, Some(false), None));
        assert!(!changing_seat(
            fresh,
            true,
            Some(true),
            Some(Some(Guid { low: 2, high: 1 }))
        ));
        assert!(!changing_seat(Some(SCAN_EVERY), true, Some(true), None));
        assert!(!changing_seat(None, true, Some(true), None));
    }

    #[test]
    fn a_dead_or_departed_viewer_does_not_keep_an_exception_alive() {
        let mut v = View::default();
        let now = Instant::now();
        let at = Vector3::default();
        let alive = PlayerState {
            health: 100,
            ..Default::default()
        };
        v.id = Some(1);
        v.states.insert(1, (alive, now));
        assert!(!nearby(&v, at, at, now, false));
        v.states.insert(2, (alive, now));
        assert!(nearby(&v, at, at, now, false));
        v.states.insert(
            2,
            (
                PlayerState {
                    flags: flags::DEAD,
                    ..alive
                },
                now,
            ),
        );
        assert!(!nearby(&v, at, at, now, false));
        v.states
            .insert(2, (PlayerState { health: 0, ..alive }, now));
        assert!(!nearby(&v, at, at, now, false));
    }

    #[test]
    fn refused_requests_hold_their_guid_and_reserved_slot_until_expiry() {
        let now = Instant::now();
        let mut npcs = Npcs::default();
        let g = Guid { low: 7, high: 1 };
        npcs.pending.insert(
            1,
            Pending {
                guid: g,
                since: now,
                model: OFFICER,
                pos: [0.; 3],
                dispatch: true,
            },
        );
        assert_eq!(npcs.pending.len(), 1);
        npcs.expire(now + SCAN_EVERY);
        assert!(npcs.is_shared(g));
        npcs.expire(now + PENDING_WAIT);
        assert!(!npcs.is_shared(g));
        assert!(npcs.pending.is_empty());
    }
}
