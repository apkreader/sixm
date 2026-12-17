//! Empty cars, shared with the people (`npcs`): a game shares those in the
//! spots it is in charge of, as vehicle objects marked [`PARKED_TAG`], and
//! clears its own elsewhere. Sitting in one takes it over like any shared car
//! ([`crate::objects`]).

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use larp_mod_api::natives as n;
use larp_mod_api::{Args, Guid, Mod, Vector3, game};
use larp_net::world::{DISPATCH_HANDOFF, PATROL_RETURN};
use larp_net::{Client, ObjectKind, PARKED_TAG, View};

use crate::{objects, puppets, world};

/// The most parked cars we share at once.
const MOST: usize = 80;
/// Shared within this (m) of our player.
const SHARE: f32 = larp_net::server::RELEVANT;
const NEW_PER_SCAN: usize = 4;
/// The most of our own cleared in one look.
const CLEAR_MOST: usize = 10;
const PENDING_WAIT: Duration = Duration::from_secs(5);
/// Keep one grant while its owner is still by the car, even when alone.
const BY_CAR: f32 = 25.0;

fn room_for(have: usize, patrol: bool, bits: u32) -> bool {
    let limit = if patrol && bits & PATROL_RETURN != 0 { larp_net::server::MAX_PARKED_EACH } else { MOST };
    have < limit
}

#[derive(Default)]
struct Parked {
    patrols: HashMap<Guid, Patrol>,
    next_tag: u32,
    pending: HashMap<u32, (Guid, Instant, u64, [f32;3])>,
    /// Cars our player has sat in: never cleared.
    used: HashSet<String>,
    last_used: Option<(u32, Guid)>,
}

/// Model alone cannot identify a police car. Ordinary traffic can use the same one.
struct Patrol {
    model: u64,
    at: Vector3,
    seen: Instant,
    empty: bool,
}

impl Parked {
    fn note_driver(&mut self, car: Guid, model: u64, [x, y, z]: [f32; 3], now: Instant) {
        if !car.is_some() || model == 0 || ![x, y, z].iter().all(|v| v.is_finite())
            || self.pending.values().any(|(g, ..)| *g == car)
        {
            self.patrols.remove(&car);
            return;
        }
        self.patrols.insert(car, Patrol { model, at: Vector3::new(x, y, z), seen: now, empty: false });
        if self.patrols.len() > larp_net::server::MAX_PEDS_EACH
            && let Some((&old, _)) = self.patrols.iter().min_by_key(|(_, p)| p.seen)
        {
            self.patrols.remove(&old);
        }
    }

    fn rank(&mut self, cars: &mut [(f32, Guid, Vector3, bool)], bits: u32, now: Instant) {
        // Empty seats can take several scans to confirm. Allow one unanswered
        // request to expire without losing the original handle and position.
        let window = Duration::from_secs(if bits & PATROL_RETURN != 0 { 12 } else { 4 });
        self.patrols.retain(|_, p| bits & DISPATCH_HANDOFF != 0
            && now.saturating_duration_since(p.seen) <= window);
        for (far, g, at, first) in cars.iter_mut() {
            *first = *far <= 100. && self.patrols.get(g).is_some_and(|p| p.at.distance(*at) <= 4.);
        }
        cars.sort_by(|a, b| b.3.cmp(&a.3).then_with(|| a.0.total_cmp(&b.0)));
    }

    fn offer_patrol(&mut self, g: Guid, model: u64, wait_for_exit: bool) -> bool {
        if self.pending.values().any(|(car, ..)| *car == g) { return false; }
        let Some(p) = self.patrols.get_mut(&g).filter(|p| p.model == model) else { return false };
        // The reliable share can overtake the driver's on-foot state. This
        // matters even for the street owner when linking the driver back.
        !wait_for_exit || std::mem::replace(&mut p.empty, true)
    }

    fn request(&mut self, g: Guid, model: u64, pos: [f32; 3], now: Instant) -> u32 {
        self.next_tag = (self.next_tag + 1) & !PARKED_TAG;
        let tag = self.next_tag | PARKED_TAG;
        self.pending.insert(tag, (g, now, model, pos));
        tag
    }

    fn expire_requests(&mut self, now: Instant) {
        self.pending.retain(|_, (_, at, ..)| now.saturating_duration_since(*at) < PENDING_WAIT);
    }

    fn granted(&mut self, tag: u32, car: Guid) {
        self.pending.remove(&tag);
        self.patrols.remove(&car);
    }
}

static PARKED: Mutex<Option<Parked>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Parked) -> R) -> R {
    f(PARKED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Parked::default))
}

/// Drop connection-scoped handle claims. Preserve the tag counter across reconnects.
pub fn clear() {
    with(|s| { s.pending.clear(); s.used.clear(); s.last_used = None; s.patrols.clear(); });
}

pub(crate) fn note_dispatch_car(g: Guid, model: u64, at: [f32; 3], now: Instant) {
    with(|s| s.note_driver(g, model, at, now));
}

pub enum Claim { Bound(Guid), Defer, Reject }
fn matches_request(model:u64, pos:[f32;3], grant_model:u64, grant_pos:[f32;3]) -> bool {
    model != 0 && model == grant_model && pos == grant_pos
}
pub fn claim(m:&Mod, tag:u32, model:u64, pos:[f32;3]) -> Claim {
    let Some((g,_,asked,at))=with(|s| s.pending.get(&tag).copied()) else {return Claim::Reject};
    // Compare original request metadata, not the car's current position:
    // a player may already have entered and driven it away.
    if !matches_request(asked,at,model,pos) { return Claim::Reject }
    match world::existence(m,g) {
        Some(false)=>return Claim::Reject,
        None=>return Claim::Defer,
        Some(true)=>{}
    }
    match world::model_of(m,g) {
        None|Some(0)=>Claim::Defer,
        Some(actual) if actual==model=>{with(|s|s.granted(tag, g));Claim::Bound(g)}
        _=>Claim::Reject,
    }
}
pub fn pending_car(g:Guid)->bool { with(|s|s.pending.values().any(|(car,..)|*car==g)) }
/// Every tick: remembers what our player sits in.
pub fn note_used(m: &Mod, player: Guid) {
    if let Some(v) = world::vehicle_of(m, player) {
        // The object can be granted after we got in. Remember the exact
        // binding so a later use of the same handle cannot inherit it.
        if with(|s| s.last_used.is_some_and(|(_, g)| g == v)) { return; }
        let last = objects::object_id_for_vehicle(v).map(|id| (id, v));
        with(|s| {
            s.used.insert(v.to_string());
            s.last_used = last;
        });
    }
}

/// A stationary car of the game's own with every seat confirmed empty,
/// that nothing of ours claims. An unreadable native is not proof.
/// Cars a save put there count too: another player's save differs.
pub(crate) fn protected_car(g: Guid) -> bool {
    with(|s| s.used.contains(&g.to_string()) || s.pending.values().any(|(p, ..)| *p == g))
}

fn empty_car(m: &Mod, g: Guid) -> bool {
    !objects::is_object(g)
        && !puppets::is_puppet(g)
        && !crate::is_ours(g)
        && !protected_car(g)
        && world::exists(m, g)
        // A clone on its way or a mission vehicle is not ours to take.
        && m.call(n::IS_ENTITY_A_MISSION_ENTITY, &Args::new().guid(g)).is_some_and(|r| !r.bool())
        && stationary_and_unoccupied(m, g)
}

pub(crate) fn stationary_and_unoccupied(m: &Mod, g: Guid) -> bool {
    parked_and_empty(
            m.call(n::GET_ENTITY_SPEED, &Args::new().guid(g)).map(|r| r.float()),
            m.call(n::GET_VEHICLE_MAX_NUMBER_OF_PASSENGERS, &Args::new().guid(g)).map(|r| r.int()),
            |seat| world::seat_occupant(m, g, seat),
        )
}

fn parked_and_empty(
    speed: Option<f32>,
    passengers: Option<i32>,
    seat: impl FnMut(i32) -> Option<Option<Guid>>,
) -> bool {
    let Some(count) = passengers.and_then(crate::world::capped_passengers) else { return false };
    if !speed.is_some_and(|speed| (0.0..=0.35).contains(&speed)) { return false; }
    let mut seat = seat;
    (-1..count).all(|index| seat(index) == Some(None))
}

fn keep_empty(quiet: bool, reported: Vector3, used: Option<Vector3>, here: Option<Vector3>, seen: &dyn Fn(Vector3) -> bool) -> bool {
    !quiet && (seen(used.unwrap_or(reported)) || used.zip(here).is_some_and(|(car, owner)| car.distance(owner) <= BY_CAR))
}

// Unlike a new ambient share, a patrol is already a registered copy. Check
// the same seats before boarding and again before giving it to the game.
fn patrol_seats(driver: Option<Guid>, passengers: Option<i32>, mut seat: impl FnMut(i32) -> Option<Option<Guid>>) -> bool {
    let Some(count) = passengers.filter(|n| (0..=world::MAX_PASSENGERS).contains(n)) else { return false };
    seat(-1) == Some(driver) && (0..count).all(|i| seat(i) == Some(None))
}

fn patrol_cabin(m: &Mod, car: Guid, driver: Option<Guid>) -> bool {
    car.is_some() && !protected_car(car) && !crate::is_ours(car) && !puppets::is_puppet(car)
        && objects::object_id_for_vehicle(car).is_some() && world::exists(m, car)
        && larp_mod_api::script::entity::is_entity_dead(m, car) == Some(false)
        && puppets::car_is_clear(m, car)
        && patrol_seats(driver, larp_mod_api::script::vehicle::get_vehicle_max_number_of_passengers(m, car),
            |i| world::seat_occupant(m, car, i))
}

pub(crate) fn available_patrol(m: &Mod, car: Guid) -> bool {
    patrol_cabin(m, car, None)
        && larp_mod_api::script::entity::get_entity_speed(m, car).is_some_and(|v| (0.0..=0.35).contains(&v))
}

pub(crate) fn patrol_driver(m: &Mod, car: Guid, ped: Guid) -> bool {
    ped.is_some() && patrol_cabin(m, car, Some(ped)) && world::vehicle_of(m, ped) == Some(car)
}

pub(crate) fn inherited_parked(view: &View, car: &larp_net::NetObject) -> bool {
    view.mod_bits & larp_net::world::PATROL_RETURN != 0 && car.kind == ObjectKind::Vehicle
        && car.tag & PARKED_TAG != 0 && car.street.is_none() && !car.auto_place && car.owner_epoch != 0
        && view.id.is_some_and(|me| car.owner == me && !car.claims_local_parked(me, view.street_session))
}

// The car can change hands a tick before its driver. Keep it within the
// handoff radius even when the previous owner was the last other viewer.
fn keep_inherited(view: &View, car: &larp_net::NetObject, quiet: bool, distance: Option<f32>) -> bool {
    !quiet && distance.is_some_and(|d| (0.0..=120.).contains(&d)) && inherited_parked(view, car)
}

/// From the population's tick. `together`: someone is near enough to share
/// with; `ours_at`: whether a spot is in our charge; `seen`: whether another
/// player is near enough to see it.
pub fn scan(m: &Mod, client: &Client, view: &View, together: bool, quiet: bool, ours_at: &dyn Fn(Vector3) -> bool, seen: &dyn Fn(Vector3) -> bool, covered: &dyn Fn(u64, Vector3) -> bool, shared_vehicle_spot: &dyn Fn(Vector3) -> bool) {
    let last = with(|s| {
        s.expire_requests(Instant::now());
        s.last_used
    });
    let here = game::player_ped(m).and_then(|p| game::coords(m, p));
    let mine: Vec<_> = view
        .objects
        .values()
        .filter(|o| o.kind == ObjectKind::Vehicle && o.tag & PARKED_TAG != 0 && Some(o.owner) == view.id)
        .collect();
    // Ours that no one needs: off the list, the car staying here.
    for &o in &mine {
        let p = view.object_states.get(&o.id).map_or(o.pos, |s| s.0.pos);
        // Our own states aren't echoed. After a drive the grant can still
        // say where we first shared the car. Once removed, a used car is
        // protected from the ordinary scan and wouldn't be shared again.
        let used = last.and_then(|(id, g)| {
            if quiet || id != o.id || !o.claims_local_parked(o.owner, view.street_session)
                || !objects::grant_ready(o, g) || world::existence(m, g) != Some(true)
                || o.model == 0 || world::model_of(m, g) != Some(o.model) { return None; }
            game::coords(m, g).filter(|c| c.x.is_finite() && c.y.is_finite() && c.z.is_finite())
        });
        // Scope loss alone is not retirement: the original owner can still be
        // driving a car marked PARKED_TAG. Absence of a local handle is not
        // evidence that the car is empty, either; objects::tick handles loss.
        // `quiet`: none of ours is shared (a race without traffic, a server
        // without ambient life).
        if !keep_empty(quiet, Vector3::new(p[0], p[1], p[2]), used, here, seen)
            && let Some(g) = objects::seat_vehicle(o.id)
            && world::existence(m, g) == Some(true)
            && !keep_inherited(view, o, quiet, here.zip(game::coords(m, g)).map(|(a, b)| a.distance(b)))
            && stationary_and_unoccupied(m, g)
        {
            client.remove_object(o.id);
        }
    }
    if !together {
        with(|s| s.patrols.clear());
        return;
    }
    let mut have = mine.len() + with(|s| s.pending.len());
    let mut added = 0;
    let mut cleared = 0;
    // Nearest first within each group. Both use the same parked-car budget.
    let here = here.unwrap_or_default();
    let mut all: Vec<_> = crate::pool::vehicles().unwrap_or_default().into_iter().filter_map(|g| game::coords(m, g).map(|c| (c.distance(here), g, c, false))).collect();
    with(|s| s.rank(&mut all, view.mod_bits, Instant::now()));
    for (far, g, c, patrol) in all {
        if far > SHARE { break; }
        // Moored boats stay each game's own: neither shared nor retired as
        // a duplicate. A boat spot makes a new boat as soon as its boat is
        // deleted, so a follower's retired duplicate came straight back, was
        // shared in turn, and the leader's went the same way: kayaks and
        // cruisers were shared ~100 times in 3 minutes, back and forth, and
        // piled up as duplicates (2026-12-11). A boat someone drives goes
        // with its driver like any vehicle.
        if world::model_of(m, g).is_some_and(|model| crate::flight::floats(m, model)) {
            continue;
        }
        if !empty_car(m, g) || world::model_of(m, g).is_some_and(|model| puppets::on_its_way(model, c)) {
            continue;
        }
        let Some(model) = world::model_of(m, g) else { continue };
        let duplicate = covered(model, c);
        let strict_follower = shared_vehicle_spot(c);
        let ours = ours_at(c);
        if patrol {
            if duplicate || !objects::private_car(view, g) || puppets::possible_copy(g, model, c)
                || !with(|s| s.offer_patrol(g, model, strict_follower || !ours || view.mod_bits & PATROL_RETURN != 0))
            {
                continue;
            }
        } else if strict_follower || !ours {
            // No model substitution. This path handles only fully verified
            // empty, non-mission cars with no local use or replication claim.
            if crate::npcs::can_retire_duplicate(strict_follower, ours, duplicate) && cleared < CLEAR_MOST && crate::npcs::clearing() {
                crate::npcs::delete_car(m, g);
                cleared += 1;
            }
            continue;
        }
        if !seen(c) {
            continue;
        }
        if !room_for(have, patrol, view.mod_bits) || added >= NEW_PER_SCAN {
            continue;
        }
        let tag = with(|s| s.request(g, model, [c.x, c.y, c.z], Instant::now()));
        client.share(ObjectKind::Vehicle, model, [c.x, c.y, c.z], world::heading(m, g).unwrap_or(0.0), tag);
        have += 1;
        added += 1;
    }
}

/// Cars of the game's own taken away for standing where a shared car is.
static SWEPT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// The most taken away in one sweep.
const SWEEP_MOST: usize = 4;

/// One car per spot: of the cars of one model within a metre of each other
/// one stays (a shared one if there is), and the others of the game's own
/// (bound to no shared object, no script's, empty and still) go: the same
/// car twice. Who owns a shared one does not matter. Copies released to the game when the mod went (it has no ticks
/// left to delete them) stood beside the next session's copies: 8 to 15
/// cars doubled after each reload (2026-12-12). Boats stay each game's own
/// (see `scan`).
pub fn sweep_doubles(m: &Mod) {
    if !crate::story::free(m) { return; }
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        *last = Some(Instant::now());
    }
    let bound = objects::bound_vehicles();
    // Every car, the shared ones first: of two at one spot, the first kept.
    let mut cars: Vec<(Guid, u64, Vector3, bool)> = crate::pool::vehicles().unwrap_or_default().into_iter()
        .filter_map(|g| Some((g, world::model_of(m, g)?, game::coords(m, g)?, bound.contains(&g)))).collect();
    cars.sort_by_key(|c| !c.3);
    let mut kept: Vec<(u64, Vector3)> = Vec::new();
    let mut swept = 0u32;
    for (g, model, at, is_bound) in cars {
        let twice = kept.iter().any(|(md, c)| *md == model && c.distance(at) < 1.0);
        if !twice || is_bound {
            kept.push((model, at));
            continue;
        }
        if swept as usize >= SWEEP_MOST || crate::flight::floats(m, model) || !empty_car(m, g) {
            continue;
        }
        crate::npcs::delete_car(m, g);
        swept += 1;
    }
    if swept > 0 {
        let all = SWEPT.fetch_add(swept, std::sync::atomic::Ordering::Relaxed) + swept;
        m.log(&format!("parked: {swept} cars standing in shared cars taken away ({all} in all)"));
    }    sweep_people(m);
}

static PEOPLE_SWEPT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// People the same way: a person of one of our copies' model standing in it
/// (within half a metre), nobody's and on foot, is a copy an earlier load
/// left behind. It is taken back and retired; the copy stays.
fn sweep_people(m: &Mod) {
    let player = game::player_ped(m);
    let mut ours: Vec<(u64, Vector3)> = Vec::new();
    let mut others: Vec<(Guid, u64, Vector3)> = Vec::new();
    for g in crate::pool::peds().unwrap_or_default() {
        if Some(g) == player || puppets::retired(g) {
            continue;
        }
        let (Some(model), Some(at)) = (world::model_of(m, g), game::coords(m, g)) else { continue };
        if puppets::is_puppet(g) || crate::objects::is_object(g) || crate::is_ours(g) {
            ours.push((model, at));
        } else {
            others.push((g, model, at));
        }
    }
    let mut swept = 0u32;
    for (g, model, at) in others {
        if swept as usize >= SWEEP_MOST {
            break;
        }
        if !ours.iter().any(|(md, c)| *md == model && c.distance(at) < 0.5)
            || m.call(n::IS_ENTITY_A_MISSION_ENTITY, &Args::new().guid(g)).is_some_and(|r| r.bool())
            || game::in_any_vehicle(m, g) != Some(false)
        {
            continue;
        }
        m.call(n::SET_ENTITY_AS_MISSION_ENTITY, &Args::new().guid(g).bool(true).bool(true));
        puppets::retire(m, g);
        swept += 1;
    }
    if swept > 0 {
        let all = PEOPLE_SWEPT.fetch_add(swept, std::sync::atomic::Ordering::Relaxed) + swept;
        m.log(&format!("parked: {swept} people standing in our copies taken away ({all} in all)"));
    }
}

/// `mod sixm peds`: the game's people, and those shown twice (the same
/// model within half a metre: one person twice).
pub fn peds_report(m: &Mod) -> String {
    let player = game::player_ped(m);
    let (mut total, mut puppets_n, mut mission) = (0, 0, 0);
    let mut seen: Vec<(u64, Vector3, Guid)> = Vec::new();
    let mut pairs = Vec::new();
    let what = |g: Guid| format!("{:08x} {}{}", g.high as u32,
        if puppets::is_puppet(g) { "p" } else { "-" },
        if m.call(n::IS_ENTITY_A_MISSION_ENTITY, &Args::new().guid(g)).is_some_and(|r| r.bool()) { " m" } else { "" });
    for g in crate::pool::peds().unwrap_or_default() {
        if Some(g) == player || !world::exists(m, g) {
            continue;
        }
        total += 1;
        if puppets::is_puppet(g) { puppets_n += 1; }
        if m.call(n::IS_ENTITY_A_MISSION_ENTITY, &Args::new().guid(g)).is_some_and(|r| r.bool()) { mission += 1; }
        let (Some(model), Some(at)) = (world::model_of(m, g), game::coords(m, g)) else { continue };
        if let Some((_, _, other)) = seen.iter().find(|(md, c, _)| *md == model && c.distance(at) < 0.5) {
            pairs.push(format!("[{} | {}]", what(*other), what(g)));
        }
        seen.push((model, at, g));
    }
    let doubled = pairs.len();
    pairs.truncate(6);
    format!("{total} people, {puppets_n} puppets or clones, {mission} a script's; {doubled} doubled (same model within 0.5 m){}{}\n{}",
        if pairs.is_empty() { "" } else { ": " }, pairs.join(" "), crate::leftovers::report())
}

/// `mod sixm vehicles`: what the game's vehicles are to us.
pub fn report(m: &Mod) -> String {
    let here = game::player_ped(m).and_then(|p| game::coords(m, p)).unwrap_or_default();
    let (mut total, mut exists, mut near, mut mission, mut moving, mut taken, mut empty) = (0, 0, 0, 0, 0, 0, 0);
    let mut seen: Vec<(u64, larp_mod_api::Vector3, Guid)> = Vec::new();
    let mut doubled = 0;
    let mut pairs = Vec::new();
    // What a car is to us: shared object id (or -), a script's (m), moving (v).
    let what = |g: Guid| format!("{}{}{}",
        crate::objects::object_id_for_vehicle(g).map_or("-".to_owned(), |id| id.to_string()),
        if m.call(n::IS_ENTITY_A_MISSION_ENTITY, &Args::new().guid(g)).is_some_and(|r| r.bool()) { " m" } else { "" },
        if world::speed(m, g) >= 0.3 { " v" } else { "" });
    for g in crate::pool::vehicles().unwrap_or_default() {
        total += 1;
        if !world::exists(m, g) {
            continue;
        }
        exists += 1;
        // The same model within a metre of another: one car shown twice.
        if let (Some(model), Some(at)) = (world::model_of(m, g), game::coords(m, g)) {
            if let Some((_, _, other)) = seen.iter().find(|(md, c, _)| *md == model && c.distance(at) < 1.0) {
                doubled += 1;
                if pairs.len() < 6 {
                    pairs.push(format!("[{} | {}]", what(*other), what(g)));
                }
            }
            seen.push((model, at, g));
        }
        if game::coords(m, g).is_some_and(|c| c.distance(here) < 150.0) {
            near += 1;
        }
        if m.call(n::IS_ENTITY_A_MISSION_ENTITY, &Args::new().guid(g)).is_some_and(|r| r.bool()) {
            mission += 1;
        } else if world::speed(m, g) >= 0.3 {
            moving += 1;
        } else if (-1..4).any(|seat| world::ped_in_seat(m, g, seat).is_some()) {
            taken += 1;
        } else {
            empty += 1;
        }
    }
    format!("{total} vehicles, {exists} exist, {near} within 150 m; {mission} a script's, {moving} moving, {taken} with someone in, {empty} empty; {doubled} doubled (same model within 1 m), {} taken away for doubling{}{}",
        SWEPT.load(std::sync::atomic::Ordering::Relaxed),
        if pairs.is_empty() { "" } else { ": " }, pairs.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_car_just_left_stays_shared_for_an_arrival_at_its_current_spot() {
        let old = Vector3::new(700., 0., 0.);
        let here = Some(Vector3::default());
        let car = Vector3::new(2., 0., 0.);
        // Drove away from the original share, got out alone, then a visitor arrived.
        assert!(keep_empty(false, old, Some(car), here, &|_| false));
        assert!(keep_empty(false, old, Some(car), Some(old), &|p| p == car));
        assert!(!keep_empty(false, old, Some(car), Some(old), &|p| p == old));
        assert!(!keep_empty(true, old, Some(car), here, &|_| true));
    }

    #[test]
    fn only_a_verified_used_car_near_its_owner_outlives_the_last_observer() {
        let here = Some(Vector3::default());
        let at = Vector3::new(25., 0., 0.);
        assert!(keep_empty(false, at, Some(at), here, &|_| false));
        for car in [None, Some(Vector3::new(25.1, 0., 0.)), Some(Vector3::new(f32::NAN, 0., 0.))] {
            assert!(!keep_empty(false, at, car, here, &|_| false));
        }
        assert!(!keep_empty(false, at, Some(at), None, &|_| false));
        assert!(keep_empty(false, at, None, None, &|p| p == at));
    }

    #[test]
    fn same_tag_is_not_proof_of_the_same_vehicle() {
        let a=[10.0,20.0,30.0];
        assert!(matches_request(4,a,4,a));
        assert!(!matches_request(4,a,5,a));
        assert!(!matches_request(4,a,4,[11.0,20.0,30.0]));
        assert!(!matches_request(0,a,0,a));
    }
    #[test]
    fn moving_unknown_or_occupied_cars_are_not_parked_candidates() {
        assert!(parked_and_empty(Some(0.1), Some(6), |_| Some(None)));
        assert!(!parked_and_empty(Some(4.0), Some(6), |_| Some(None)));
        assert!(!parked_and_empty(None, Some(6), |_| Some(None)));
        assert!(!parked_and_empty(Some(0.0), None, |_| Some(None)));
        assert!(!parked_and_empty(Some(0.0), Some(6), |seat| (seat != 4).then_some(None)));
        let occupant = Guid { low: 42, high: 0 };
        assert!(!parked_and_empty(Some(0.0), Some(6), |seat| Some((seat == 5).then_some(occupant))));
    }

    #[test]
    fn patrol_seats_require_the_expected_driver_and_no_passengers() {
        let officer = Guid { low: 7, high: 1 };
        let seated = |i: i32| Some((i == -1).then_some(officer));
        assert!(patrol_seats(None, Some(4), |_| Some(None)));
        assert!(patrol_seats(Some(officer), Some(4), seated));
        assert!(!patrol_seats(None, Some(4), seated));
        assert!(!patrol_seats(Some(officer), Some(4), |_| Some(None)));
        assert!(!patrol_seats(Some(officer), Some(4), |i| if i == 3 { None } else { seated(i) }));
        assert!(!patrol_seats(Some(officer), Some(4), |i| if i == 3 { Some(Some(officer)) } else { seated(i) }));
        for count in [None, Some(-1), Some(world::MAX_PASSENGERS + 1)] {
            assert!(!patrol_seats(Some(officer), count, seated));
        }
    }

    #[test]
    fn a_nearby_inherited_car_waits_for_the_patrol_even_before_the_link_arrives() {
        let mut view = View::default();
        view.id = Some(2);
        view.mod_bits = larp_net::world::PATROL_RETURN;
        let mut car = larp_net::NetObject { auto_place: false, id: 8, kind: ObjectKind::Vehicle,
            tag: PARKED_TAG | 2, owner: 2, model: 4, pos: [0.; 3], heading: 0.,
            parked_source: Some((1, 0)), street: None, paint_epoch: None, paint: None, owner_epoch: 1, looks: None };
        assert!(keep_inherited(&view, &car, false, Some(120.)));
        assert!(!keep_inherited(&view, &car, true, Some(5.)));
        for distance in [Some(120.1), Some(f32::NAN), None] {
            assert!(!keep_inherited(&view, &car, false, distance));
        }
        view.mod_bits = 0;
        assert!(!keep_inherited(&view, &car, false, Some(5.)));
        view.mod_bits = larp_net::world::PATROL_RETURN;
        car.owner_epoch = 0;
        assert!(!keep_inherited(&view, &car, false, Some(5.)));
        car.owner_epoch = 1;
        car.parked_source = Some((2, 0));
        assert!(!keep_inherited(&view, &car, false, Some(5.)));
        car.parked_source = Some((1, 0));
        car.tag = 0;
        assert!(!keep_inherited(&view, &car, false, Some(5.)));
    }

    #[test]
    fn a_follower_can_share_only_the_car_its_officer_just_left() {
        let mut book = Parked::default();
        let now = Instant::now();
        let car = Guid { low: 7, high: 1 };
        let other = Guid { low: 7, high: 2 };
        let at = Vector3::new(1., 0., 0.);
        book.note_driver(car, 9, [1., 0., 0.], now);
        assert!(!book.offer_patrol(other, 9, false));
        assert!(!book.offer_patrol(car, 10, false));
        assert!(!book.offer_patrol(car, 9, true), "wait for the on-foot sample");
        assert!(book.offer_patrol(car, 9, true));
        book.note_driver(car, 9, [1., 0., 0.], now);
        assert!(!book.offer_patrol(car, 9, true), "a new driver sample resets the exit");
        assert!(book.offer_patrol(car, 9, false), "ordinary authority need not wait");

        let mut cars = [(0., other, Vector3::default(), false), (1., car, at, false)];
        book.rank(&mut cars, DISPATCH_HANDOFF, now + Duration::from_secs(4));
        assert_eq!(cars[0].1, car, "the departing driver's car gets the free slot");
        assert!(cars[0].3 && !cars[1].3);
        cars[0].2.z = 4.01;
        book.rank(&mut cars, DISPATCH_HANDOFF, now + Duration::from_secs(4));
        assert!(cars.iter().all(|c| !c.3));
        book.rank(&mut cars, DISPATCH_HANDOFF, now + Duration::from_millis(4001));
        assert!(book.patrols.is_empty());
        book.note_driver(car, 9, [1., 0., 0.], now);
        book.rank(&mut cars, 0, now);
        assert!(book.patrols.is_empty());
    }

    #[test]
    fn patrol_waits_for_a_grant_and_can_retry_an_unanswered_share() {
        let mut book = Parked::default();
        let start = Instant::now();
        let car = Guid { low: 7, high: 1 };
        let bits = DISPATCH_HANDOFF | larp_net::world::PATROL_RETURN;
        book.note_driver(car, 9, [0.; 3], start);
        assert!(!book.offer_patrol(car, 9, true));
        assert!(book.offer_patrol(car, 9, true));
        let first = book.request(car, 9, [0.; 3], start + Duration::from_secs(1));
        assert!(!book.offer_patrol(car, 9, true));
        let retry = start + Duration::from_secs(7);
        let mut cars = [(1., car, Vector3::default(), false)];
        book.expire_requests(retry);
        book.rank(&mut cars, bits, retry);
        assert!(cars[0].3);
        assert!(!book.offer_patrol(car, 10, true));
        assert!(book.offer_patrol(car, 9, true));
        let second = book.request(car, 9, [0.; 3], retry);
        assert_ne!(first, second);
        assert!(!book.pending.contains_key(&first));
        book.granted(second, car);
        assert!(book.pending.is_empty() && book.patrols.is_empty());

        book.note_driver(car, 9, [0.; 3], start);
        book.rank(&mut cars, bits, start + Duration::from_secs(13));
        assert!(!cars[0].3);
        assert!(book.patrols.is_empty());
        assert!(!room_for(MOST, false, bits));
        assert!(!room_for(MOST, true, DISPATCH_HANDOFF));
        assert!(room_for(MOST, true, bits));
        assert!(!room_for(larp_net::server::MAX_PARKED_EACH, true, bits));
    }

    #[test]
    fn patrol_reports_are_bounded_and_do_not_renew_a_pending_car() {
        let mut book = Parked::default();
        let now = Instant::now();
        let car = |low| Guid { low, high: 1 };
        book.note_driver(car(1), 0, [0.; 3], now);
        book.note_driver(car(1), 9, [f32::NAN; 3], now);
        book.note_driver(Guid::NONE, 9, [0.; 3], now);
        assert!(book.patrols.is_empty());
        book.pending.insert(1, (car(1), now, 9, [0.; 3]));
        book.note_driver(car(1), 9, [0.; 3], now);
        assert!(book.patrols.is_empty());
        for i in 2..=(larp_net::server::MAX_PEDS_EACH as u64 + 2) {
            book.note_driver(car(i), 9, [0.; 3], now + Duration::from_millis(i));
        }
        assert_eq!(book.patrols.len(), larp_net::server::MAX_PEDS_EACH);
        assert!(!book.patrols.contains_key(&car(2)));
    }
}
