//! Let the local traffic AI drive an approaching police car. The officer and
//! the parked car keep their network identities throughout the trip.
use super::*;
use larp_mod_api::{Args, natives as n, script::vehicle};

#[derive(Debug)]
struct Trip {
    goal: [f32; 3],
    ordered: Instant,
    stopped: Option<Instant>,
}

#[derive(Debug, Default)]
pub(super) struct Drive {
    task: Option<(Guid, Guid, Trip)>,
    failed: bool,
    signal_car: Option<Guid>,
    audio_check: Option<Instant>,
    moving: Option<Instant>,
    equipped: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Action {
    Route,
    Keep,
    Yield,
}

// A police model can also be ordinary traffic. Only infer the destination
// when a marked response is already heading towards its game's player.
fn approaching(s: &PlayerState, goal: [f32; 3], running: bool) -> bool {
    if !private_driver(s)
        || !larp_net::world::dispatch_model(s.model)
        || !s.lights.is_some_and(|l| l.siren > 0)
        || !(2.0..=70.).contains(&s.speed)
    {
        return false;
    }
    let distance = v3(goal).distance(v3(s.pos));
    // Give the shared parking position control as the source brakes.
    let min = if running { 18. } else { 42. };
    if s.speed < 6. && distance <= 42. {
        return false;
    }
    let closing = (goal[0] - s.pos[0]) * s.velocity[0] + (goal[1] - s.pos[1]) * s.velocity[1];
    (min..=larp_net::world::PATROL_RANGE).contains(&distance)
        && (running || closing > distance * 1.5)
}

impl Trip {
    fn action(&mut self, goal: [f32; 3], speed: f32, gap: f32, now: Instant) -> Action {
        // A blocked street or a different turn can leave the driver unable
        // to reach the shared stop. Give back control once, without re-tasking.
        if !(0.0..=35.).contains(&gap) || !speed.is_finite() {
            return Action::Yield;
        }
        if speed < 0.8 {
            if now.saturating_duration_since(*self.stopped.get_or_insert(now))
                >= Duration::from_secs(2)
            {
                return Action::Yield;
            }
        } else {
            self.stopped = None;
        }
        if now.saturating_duration_since(self.ordered) >= Duration::from_secs(1)
            && v3(self.goal).distance(v3(goal)) >= 25.
        {
            return Action::Route;
        }
        Action::Keep
    }
}

// Kerosene Auto Drive's Fast route, with the Cfx.re pedestrian and
// stationary-car avoidance flags. Individual flags still need a road test.
// https://kerosene.gg/research/vehicles/auto-drive/
const RESPONSE_STYLE: i32 = 786_468 | 2 | 16 | 8;

fn route(m: &Mod, ped: Guid, car: Guid, goal: [f32; 3], speed: f32) -> bool {
    // Kerosene's Auto Drive notes document the second argument as a car
    // handle. The generated wrapper currently describes it as a vector.
    m.native_exists(n::TASK_VEHICLE_DRIVE_TO_COORD)
        && m.call(
            n::TASK_VEHICLE_DRIVE_TO_COORD,
            &Args::new()
                .guid(ped)
                .guid(car)
                .vector(v3(goal))
                .float(speed.clamp(12., 35.))
                .int(1)
                .int(0)
                .int(RESPONSE_STYLE)
                .float(7.5)
                .float(-1.),
        )
        .is_some()
}

// Ownership transfer can clear the motion history before the NPC is next
// stepped. Stop an outstanding AI order even if it misses the candidate list.
pub(in crate::puppets) fn expire(m: &Mod, view: &View, now: Instant) {
    let ids: Vec<_> = puppets()
        .by_object
        .iter()
        .filter_map(|(&id, p)| {
            let a = p.patrol.as_ref()?;
            if a.drive.task.is_none() && !p.lights.patrol_active() {
                return None;
            }
            let current = view
                .objects
                .get(&id)
                .is_some_and(|o| o.owner_epoch == 0 && o.owner == a.owner)
                && view.players.contains_key(&a.owner)
                && view.id != Some(a.owner)
                && view
                    .object_history
                    .get(&id)
                    .and_then(|h| h.back())
                    .is_some_and(|(s, at)| {
                        private_driver(s)
                            && s.vehicle == a.model
                            && now.saturating_duration_since(*at) <= Duration::from_millis(700)
                    });
            (!current).then_some(id)
        })
        .collect();
    for id in ids {
        let Some(mut p) = puppets().by_object.remove(&id) else {
            continue;
        };
        cancel(m, &mut p);
        puppets().by_object.insert(id, p);
    }
}

pub(in crate::puppets) fn cancel(m: &Mod, p: &mut Puppet) {
    end_route(m, p);
    if let Some(car) = p.vehicle.guid() {
        silence(m, p, car);
    }
}

fn silence(m: &Mod, p: &mut Puppet, car: Guid) {
    let Some(a) = p.patrol.as_mut() else { return };
    a.drive.moving = None;
    if p.lights.patrol_active()
        && p.vehicle.guid() == Some(car)
        && !retired(car)
        && world::model_of(m, car) == Some(a.model)
        && car_is_clear(m, car)
    {
        p.lights.patrol_siren(m, car, false, Instant::now());
    }
}

fn end_route(m: &Mod, p: &mut Puppet) {
    let Some(a) = p.patrol.as_mut() else { return };
    let Some((ped, car, _)) = a.drive.task.take() else {
        return;
    };
    if let Slot::Have { guid, model } = p.ped
        && guid == ped
        && p.vehicle.guid() == Some(car)
        && game::player_ped(m).is_some_and(|me| me != ped)
        && !crate::skin::is_own(ped)
        && world::model_of(m, ped) == Some(model)
        && world::model_of(m, car) == Some(a.model)
        && world::seat_occupant(m, car, -1) == Some(Some(ped))
        && world::can_take_task(m, ped)
    {
        world::end_tasks(m, ped);
    }
    p.vehicle_tick = None;
    crate::stats::event("ev=patrol_drive mode=shared".to_string());
}

pub(in crate::puppets) fn local(
    m: &Mod,
    p: &mut Puppet,
    view: &View,
    id: u32,
    ped: Guid,
    car: Guid,
    s: &PlayerState,
) -> bool {
    if p.patrol.is_none() {
        return false;
    }
    let driving = drive(m, p, view, id, ped, car, s).is_some();
    if !driving {
        end_route(m, p);
    }
    // Close cars can arrive under shared steering for their entire trip.
    signal(m, p, view, id, ped, car, s);
    driving
}

// Siren equipment identified by Gamen0ut and the Kerosene team.
// https://kerosene.gg/research/vehicles/sirens/
const SIREN_ITEMS: [u32; 4] = [0x4fd248b1, 0xe98f6ca0, 0xeceabcd5, 0x8b99f1d5];

fn has_siren(parts: &[(u32, u32)]) -> bool {
    SIREN_ITEMS
        .iter()
        .all(|hash| parts.iter().any(|(_, item)| item == hash))
}

impl Drive {
    fn begin_signal(&mut self, car: Guid, now: Instant) -> bool {
        if self.signal_car == Some(car) {
            return false;
        }
        self.signal_car = Some(car);
        self.audio_check = Some(now);
        self.moving = None;
        self.equipped = false;
        true
    }

    fn responding(&mut self, driver: &PlayerState, now: Instant) -> bool {
        if !marked(driver) {
            self.moving = None;
            return false;
        }
        // Keep the siren through brief braking, including the handback to
        // shared steering near the stop. A standing car cannot start it.
        if driver.speed >= 2. {
            self.moving = Some(now);
        }
        self.moving
            .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(1200))
    }
}

fn marked(s: &PlayerState) -> bool {
    private_driver(s)
        && larp_net::world::dispatch_model(s.model)
        && !crate::damage::wrecked(s)
        && (0.0..=70.).contains(&s.speed)
        && s.lights
            .is_some_and(|l| l.siren > 0 && l.flags & larp_net::light_flags::HORN == 0)
}

fn signal(m: &Mod, p: &mut Puppet, view: &View, id: u32, ped: Guid, car: Guid, s: &PlayerState) {
    let Some(a) = p.patrol.as_mut() else { return };
    let now = Instant::now();
    let first = a.drive.begin_signal(car, now);
    if a.exited
        || view.mod_bits & EMERGENCY_VEHICLES == 0
        || view.id == Some(a.owner)
        || !view.players.contains_key(&a.owner)
        || !view
            .objects
            .get(&id)
            .is_some_and(|o| o.owner_epoch == 0 && o.owner == a.owner && o.model == s.model)
        || a.model != s.vehicle
        || p.vehicle.guid() != Some(car)
        || !marked(s)
        || !view.object_states.get(&id).is_some_and(|(driver, at)| {
            now.saturating_duration_since(*at) <= Duration::from_millis(700)
                && same_motion(s, driver)
                && a.drive.responding(driver, now)
        })
    {
        silence(m, p, car);
        return;
    }
    // Avoid inspecting the equipment and seats every frame. Recheck a
    // delayed lightbar instead of giving up for the rest of the response.
    if !first && a.drive.audio_check.is_some_and(|t| t > now) {
        return;
    }
    a.drive.audio_check = Some(now + Duration::from_millis(200));
    if retired(car)
        || !car_is_clear(m, car)
        || crate::skin::is_own(ped)
        || !game::player_ped(m).is_some_and(|me| me != ped)
        || world::model_of(m, ped) != Some(s.model)
        || world::model_of(m, car) != Some(a.model)
        || !replica_seats_match(m, car, Some(ped))
    {
        silence(m, p, car);
        return;
    }
    let lights = crate::vehicle_lights::read_siren(m, car).map_or(-1, |s| i32::from(s.level()));
    if !a.drive.equipped {
        a.drive.equipped =
            crate::vehicle_looks::read(m, car, a.model).is_some_and(|v| has_siren(&v.parts));
        if !a.drive.equipped {
            a.drive.audio_check = Some(now + Duration::from_millis(750));
            return;
        }
    }
    if lights <= 0 {
        p.lights.patrol_siren(m, car, false, now);
        return;
    }
    let starting = !p.lights.patrol_active();
    if starting && m.native_exists(n::SET_VEHICLE_HAS_MUTED_SIRENS) {
        vehicle::set_vehicle_has_muted_sirens(m, car, false);
    }
    let held = p.lights.patrol_siren(m, car, true, now);
    if starting && held {
        let audio = m
            .native_exists(n::IS_VEHICLE_SIREN_AUDIO_ON)
            .then(|| vehicle::is_vehicle_siren_audio_on(m, car))
            .flatten()
            .map_or(-1, i32::from);
        let kit = crate::paint_factory::fitted_kit(car).unwrap_or_default();
        crate::stats::event(format!(
            "ev=patrol_native car={id} kit={kit:x} lights={lights} audio={audio} equipped=true held=true"
        ));
    }
}

fn drive(
    m: &Mod,
    p: &mut Puppet,
    view: &View,
    id: u32,
    ped: Guid,
    car: Guid,
    s: &PlayerState,
) -> Option<()> {
    let a = p.patrol.as_mut()?;
    let now = Instant::now();
    if a.exited
        || a.drive.failed
        || view.mod_bits & EMERGENCY_VEHICLES == 0
        || view.id == Some(a.owner)
        || !view.players.contains_key(&a.owner)
        || a.model != s.vehicle
        || crate::damage::wrecked(s)
        || a.drive
            .task
            .as_ref()
            .is_some_and(|(driver, veh, _)| (*driver, *veh) != (ped, car))
    {
        return None;
    }
    let (owner, updated) = view.states.get(&a.owner)?;
    let (driver, seen) = view.object_states.get(&id)?;
    let goal = owner.pos;
    if now.saturating_duration_since(*updated) > Duration::from_secs(1)
        || now.saturating_duration_since(*seen) > Duration::from_millis(700)
        || owner.health <= 0
        || owner.flags & flags::DEAD != 0
        || !same_motion(s, driver)
        || !approaching(driver, goal, a.drive.task.is_some())
        || !private_driver(s)
        || crate::damage::wrecked(driver)
        || crate::flight::kind(m, s.vehicle) != crate::flight::Kind::Ground
        || !car_is_clear(m, car)
        || crate::skin::is_own(ped)
        || game::player_ped(m)? == ped
        || world::model_of(m, ped)? != s.model
        || !world::can_take_task(m, ped)
        || traffic_physics(m, car, Some(ped), s).is_err()
    {
        return None;
    }

    let at = game::coords(m, car)?;
    let gap = at.distance(v3(driver.pos));
    // Allow room for other local traffic on a long approach. Tighten this
    // envelope near the destination so the driver and parked spot agree.
    let room = (v3(driver.pos).distance(v3(goal)) * 0.25).clamp(4., 25.);
    let action = if a.drive.task.is_some() && gap > room {
        Action::Yield
    } else if let Some((_, _, trip)) = &mut a.drive.task {
        trip.action(goal, world::speed(m, car), gap, now)
    } else if gap <= 10. && at.distance(v3(goal)) > 25. {
        Action::Route
    } else {
        return None;
    };
    if action == Action::Yield {
        a.drive.failed = true;
        return None;
    }
    if action == Action::Route {
        let start = a.drive.task.is_none();
        if start {
            crate::far_cars::forget(m, car);
            crate::drive::release(m, car, false);
            world::keep_whole(m, car);
            world::set_engine(m, car, true);
            p.engine = Some(true);
            p.ambient_burst = None;
        }
        if !route(m, ped, car, goal, driver.speed) {
            a.drive.failed = true;
            return None;
        }
        if start {
            crate::stats::event(format!("ev=patrol_drive mode=local car={id}"));
        }
        let stopped = a.drive.task.as_ref().and_then(|(_, _, trip)| trip.stopped);
        a.drive.task = Some((
            ped,
            car,
            Trip {
                goal,
                ordered: now,
                stopped,
            },
        ));
    }
    crate::damage::follow(m, car, s);
    crate::vehicle_lights::apply(m, car, driver.lights, true, &mut p.lights, now);
    p.doing = "local police response";
    Some(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use larp_net::VehicleLights;

    #[test]
    fn patrol_response_avoids_pedestrians_without_waiting_for_signals() {
        assert_eq!(RESPONSE_STYLE & 128, 0);
        assert_eq!(RESPONSE_STYLE & (2 | 16 | 4), 2 | 16 | 4);
        assert_eq!(RESPONSE_STYLE & (64 | 256 | 512), 0);
    }

    #[test]
    fn patrol_signal_requires_a_complete_siren_and_never_repeats_on_a_route_change() {
        let mut drive = Drive::default();
        let a = Guid { low: 1, high: 0 };
        let b = Guid { low: 2, high: 0 };
        let parts = SIREN_ITEMS.map(|hash| (0, hash));
        assert!(!has_siren(&parts[..3]));
        assert!(has_siren(&parts));
        let t = Instant::now();
        assert!(drive.begin_signal(a, t));
        assert!(!drive.begin_signal(a, t + Duration::from_secs(3)));
        assert!(drive.begin_signal(b, t + Duration::from_secs(4)));
    }

    #[test]
    fn patrol_sound_skips_parked_dead_or_already_honking_drivers() {
        let s = patrol();
        assert!(Drive::default().responding(&s, Instant::now()));
        for other in [
            PlayerState { speed: 0., ..s },
            PlayerState { health: 0, ..s },
            PlayerState { lights: None, ..s },
            PlayerState {
                lights: Some(VehicleLights {
                    flags: larp_net::light_flags::SIREN | larp_net::light_flags::HORN,
                    siren: 3,
                }),
                ..s
            },
        ] {
            assert!(!Drive::default().responding(&other, Instant::now()));
        }
    }

    #[test]
    fn patrol_audio_bridges_braking_but_stops_at_arrival_or_when_lights_go_out() {
        let t = Instant::now();
        let mut d = Drive::default();
        let moving = patrol();
        let stopped = PlayerState {
            speed: 0.,
            ..moving
        };
        assert!(!d.responding(&stopped, t));
        assert!(d.responding(&moving, t));
        assert!(d.responding(&stopped, t + Duration::from_millis(900)));
        assert!(!d.responding(&stopped, t + Duration::from_millis(1300)));
        assert!(d.responding(&moving, t + Duration::from_secs(2)));
        assert!(!d.responding(
            &PlayerState {
                lights: None,
                ..moving
            },
            t + Duration::from_secs(2)
        ));
        assert!(!d.responding(&stopped, t + Duration::from_secs(2)));
    }

    fn patrol() -> PlayerState {
        PlayerState {
            flags: flags::IN_VEHICLE | flags::DRIVER,
            seat: -1,
            model: 0xe0d227a44387b3e9,
            vehicle: 0xbf0a70c52349c98f,
            health: 100,
            speed: 20.,
            velocity: [0., 20., 0.],
            lights: Some(VehicleLights {
                flags: larp_net::light_flags::SIREN,
                siren: 2,
            }),
            ..Default::default()
        }
    }

    #[test]
    fn patrol_drives_locally_only_while_an_active_response_is_approaching() {
        let s = patrol();
        let to = [0., 120., 0.];
        assert!(approaching(&s, to, false));
        for other in [
            PlayerState { seat: 0, ..s },
            PlayerState {
                seat_parent: 9,
                ..s
            },
            PlayerState {
                flags: s.flags | flags::DEAD,
                ..s
            },
            PlayerState { health: 0, ..s },
            PlayerState { model: 8, ..s },
            PlayerState { lights: None, ..s },
            PlayerState {
                speed: f32::NAN,
                ..s
            },
            PlayerState { speed: 0., ..s },
        ] {
            assert!(!approaching(&other, to, false));
        }
        assert!(!approaching(&s, [0., -80., 0.], false));
        assert!(!approaching(&s, [0., 12., 0.], false));
        assert!(!approaching(&s, [0., f32::NAN, 0.], true));
        assert!(!approaching(&s, [0., 500., 0.], true));
        assert!(approaching(&s, [0., 30., 0.], true));
        assert!(!approaching(&s, [0., 12., 0.], true));
        assert!(!approaching(
            &PlayerState { speed: 4., ..s },
            [0., 30., 0.],
            true
        ));
    }

    #[test]
    fn patrol_task_survives_packet_jitter_and_yields_for_a_stall_or_large_gap() {
        let now = Instant::now();
        let mut trip = Trip {
            goal: [0., 120., 0.],
            ordered: now,
            stopped: None,
        };
        let later = |ms| now + Duration::from_millis(ms);
        assert_eq!(trip.action([1., 121., 0.], 0., 0., now), Action::Keep);
        assert_eq!(
            trip.action([0., 150., 0.], 13., 5., later(300)),
            Action::Keep
        );
        assert_eq!(
            trip.action([0., 150., 0.], 13., 5., later(1600)),
            Action::Route
        );
        assert_eq!(trip.action(trip.goal, 0., 6., later(1900)), Action::Keep);
        assert_eq!(trip.action(trip.goal, 0., 8., later(4000)), Action::Yield);
        assert_eq!(trip.action(trip.goal, 16., 45., later(4100)), Action::Yield);
    }
}
