//! A follower can see officers its population leader never spawned. Only
//! the source game runs the pursuit. A nearby viewer can keep the same
//! officer as an ordinary NPC after the source leaves the scene.
use super::{Hub, ObjectKind, Peer, World, dist};
use crate::world::{
    DISPATCH, DISPATCH_HANDOFF, EMERGENCY_VEHICLES, PATROL_APPROACH, PATROL_RANGE, PATROL_RETURN,
    SHARED_WANTED, rescue_driver, rescue_model, rescue_vehicle, responder_model,
};
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
struct Participant {
    zone: u32,
    bits: u32,
    at: [f32; 3],
    age: Duration,
    alive: bool,
}

impl Participant {
    // A player can respawn in place. Their game keeps reporting the same
    // officers throughout, even while the player has zero health.
    fn at_scene(p: &Peer) -> Option<Self> {
        let (at, stamp) = p.raw_pose?;
        p.announced.then_some(Self {
            zone: p.zone,
            bits: p.mod_bits,
            at,
            age: stamp.elapsed(),
            alive: p.alive && !p.reported_dead,
        })
    }

    fn from_peer(p: &Peer) -> Option<Self> {
        Self::at_scene(p).filter(|p| p.alive)
    }

    fn near(self, at: [f32; 3], radius: f32) -> bool {
        let both = DISPATCH | SHARED_WANTED;
        self.bits & both == both
            && self.age <= Duration::from_secs(2)
            && dist(self.at, at) <= radius
    }
}

fn can_share(
    world: World,
    at: [f32; 3],
    source: Participant,
    viewers: impl IntoIterator<Item = Participant>,
) -> bool {
    world.ambient
        && world.people.is_none_or(|d| d.value() > 0.0)
        && source.near(at, 100.0)
        && viewers
            .into_iter()
            .any(|p| p.zone == source.zone && p.near(at, 120.0))
}

pub(super) enum Admission {
    Ordinary,
    OwnerOnly,
    Reject,
}

#[derive(Clone, Copy)]
pub(super) enum Check {
    Sweep,
    Removed,
    Departed,
}

// A moving car belongs to the driver's state. Once the driver steps
// out, the source can report the same car through the parked-car path.
pub(super) struct Patrol {
    model: u64,
    at: [f32; 3],
    seen: Instant,
    exited: bool,
}

fn patrol_driver(model: u64, s: &crate::PlayerState) -> bool {
    use crate::flags::{DEAD, DRIVER, IN_VEHICLE};
    s.model == model
        && s.health > 0
        && s.seat_parent == 0
        && s.vehicle != 0
        && (!rescue_model(model) || rescue_driver(model, s.vehicle))
        && s.seat == -1
        && s.flags & (DEAD | IN_VEHICLE | DRIVER) == (IN_VEHICLE | DRIVER)
}

// Both relay entries point at the same two IDs. Removing either ID or a
// player taking the car ends the link. A replacement connection cannot
// reuse the departing game's permission to publish the driver's seat.
#[derive(Clone, Copy)]
pub(super) struct Pair {
    officer: u32,
    car: u32,
    session: u64,
    parked: Option<([f32; 3], Instant)>,
}

impl Hub {
    fn link(&mut self, pair: Pair) {
        for id in [pair.officer, pair.car] {
            self.object_relays.entry(id).or_default().pair = Some(pair);
        }
    }

    pub(super) fn forget_pair(&mut self, id: u32) {
        if let Some(pair) = self.object_relays.get(&id).and_then(|r| r.pair) {
            for other in [pair.officer, pair.car] {
                if let Some(r) = self.object_relays.get_mut(&other) {
                    r.pair = None;
                }
            }
        }
    }

    pub(super) fn pair_patrol(&mut self, officer: u32, car: u32) {
        let vehicle = &self.objects[&car];
        let owner = &self.peers[&vehicle.owner];
        if owner.mod_bits & PATROL_RETURN == 0 {
            return;
        }
        let pair = Pair {
            officer,
            car,
            session: owner.session,
            parked: Some((vehicle.pos, Instant::now())),
        };
        let (source, zone, pos) = (vehicle.owner, owner.zone, vehicle.pos);
        self.forget_pair(officer);
        self.link(pair);

        // Only games that could already have a moving copy need the link.
        // A later join simply creates the shared parked car.
        for (&id, peer) in &self.peers {
            if id != source
                && peer.zone == zone
                && peer.mod_bits & EMERGENCY_VEHICLES != 0
                && peer.pos.is_some_and(|p| dist(p, pos) <= PATROL_RANGE)
            {
                let _ = peer
                    .tx
                    .send(crate::proto::ServerMsg::PatrolParked { officer, car });
            }
        }
    }

    fn return_car(&self, officer: u32) -> Option<u32> {
        let pair = self.object_relays.get(&officer)?.pair?;
        let (at, parked) = pair.parked?;
        let (ped, source, age, riding) = self.live_dispatch(officer)?;
        let owner = self.peers.get(&ped.owner)?;
        let car = self.objects.get(&pair.car)?;
        let last = self.object_relays.get(&pair.car)?.updated.unwrap_or(parked);
        if pair.officer != officer
            || age > Duration::from_secs(12)
            || riding
            || owner.session != pair.session
            || source.bits & PATROL_RETURN == 0
            || self.world.traffic.is_some_and(|d| d.value() <= 0.)
            || ped.owner_epoch != 0
            || car.owner_epoch != 0
            || car.street.is_some()
            || car.owner != ped.owner
            || !car.claims_local_parked(ped.owner, owner.street_session)
            || last.elapsed() > Duration::from_secs(12)
            || dist(car.pos, at) > 4.
            || dist(ped.pos, car.pos) > 45.
            || super::occupied_parked(self, car)
            || super::owner_at_wheel(self, car)
            || super::owner_driving(self, car)
        {
            return None;
        }
        Some(car.id)
    }

    fn can_take_patrol(&self, car: u32, who: u32) -> bool {
        let peer = &self.peers[&who];
        let vehicle = &self.objects[&car];
        peer.mod_bits & PATROL_RETURN != 0
            && !peer.tx.is_closed()
            && peer.conn.close_reason().is_none()
            && peer.zone == self.zone_of(vehicle.owner)
            && Participant::from_peer(peer).is_some_and(|p| p.near(vehicle.pos, 120.))
            && self
                .objects
                .values()
                .filter(|o| o.owner == who && o.kind == ObjectKind::Vehicle && super::ambient(o))
                .count()
                < super::MAX_PARKED_EACH
    }

    // Queue the car grant and the private instruction before the officer
    // grant. The client can act on the officer as soon as its grant arrives.
    pub(super) fn hand_patrol(&mut self, officer: u32, next: u32) {
        let Some(car) = self
            .return_car(officer)
            .filter(|&id| self.can_take_patrol(id, next))
        else {
            self.forget_pair(officer);
            return;
        };
        let session = self.peers[&next].session;
        self.link(Pair {
            officer,
            car,
            session,
            parked: None,
        });
        let o = self.objects.get_mut(&car).unwrap();
        o.assign_owner(next);
        let object = o.clone();
        super::bump(&mut self.object_window.transferred, ObjectKind::Vehicle);
        self.tell_zone(
            self.zone_of(next),
            0,
            &crate::proto::ServerMsg::Object { object },
        );
        let _ = self.peers[&next]
            .tx
            .send(crate::proto::ServerMsg::PatrolReturn { officer, car });
    }

    // A peer without a position may inherit ordinary traffic. It isn't
    // proof that a patrol car is still visible after the source leaves.
    fn clear_unseen_patrol(&mut self, officer: u32) {
        let Some(car) = self.return_car(officer) else {
            return;
        };
        let o = &self.objects[&car];
        let zone = self.zone_of(o.owner);
        if self.peers.iter().any(|(&id, p)| {
            id != o.owner
                && p.zone == zone
                && p.raw_pose.is_some_and(|(at, t)| {
                    t.elapsed() <= Duration::from_secs(2) && dist(at, o.pos) <= 120.
                })
        }) {
            return;
        }
        self.remove_object(car);
        super::bump(&mut self.object_window.removed, ObjectKind::Vehicle);
        self.tell_zone(zone, 0, &crate::proto::ServerMsg::Removed { object: car });
    }

    fn patrol_seat(&self, officer: u32, state: &crate::PlayerState) -> bool {
        use crate::flags::{DEAD, DRIVER, IN_VEHICLE};
        let Some(pair) = self.object_relays.get(&officer).and_then(|r| r.pair) else {
            return false;
        };
        if pair.officer != officer || pair.car != state.seat_parent || pair.parked.is_some() {
            return false;
        }
        let Some(car) = self.objects.get(&pair.car) else {
            return false;
        };
        let Some(ped) = self.objects.get(&officer) else {
            return false;
        };
        let Some(peer) = self.peers.get(&ped.owner) else {
            return false;
        };
        peer.mod_bits & PATROL_RETURN != 0
            && peer.session == pair.session
            && ped.owner == car.owner
            && car.owner_epoch == 1
            && ped.owner_epoch == 1
            && ped.kind == ObjectKind::Ped
            && car.kind == ObjectKind::Vehicle
            && car.tag & super::PARKED_TAG != 0
            && car.street.is_none()
            && state.model == ped.model
            && state.vehicle == car.model
            && state.vehicle != 0
            && state.health > 0
            && state.seat == -1
            && state.flags & (DEAD | IN_VEHICLE | DRIVER) == (IN_VEHICLE | DRIVER)
            && dist(car.pos, state.pos) <= 8.
            && !super::owner_at_wheel(self, car)
            && !self.peers.values().any(|p| {
                p.seat_parent == Some(car.id)
                    && p.driver_at
                        .is_some_and(|at| at.elapsed() < Duration::from_secs(2))
            })
    }

    pub(super) fn check_patrol_state(&mut self, id: u32, state: &mut crate::PlayerState) {
        if state.seat_parent != 0 && !self.patrol_seat(id, state) {
            state.seat_parent = 0;
        }
        // Moving the car away and then back cannot restore the parking proof.
        if let Some(pair) = self.object_relays[&id].pair
            && let Some((at, _)) = pair.parked
            && (if pair.car == id {
                state.vehicle != self.objects[&id].model
                    || dist(state.pos, at) > 4.
                    || !(0.0..=0.35).contains(&state.speed)
            } else {
                state.model != self.objects[&id].model
                    || state.vehicle != 0
                    || state.flags & (crate::flags::IN_VEHICLE | crate::flags::DEAD) != 0
                    || state.health <= 0
            })
        {
            self.forget_pair(id);
        }
    }

    pub(super) fn patrol_driving(&self, car: u32) -> bool {
        let Some(pair) = self.object_relays.get(&car).and_then(|r| r.pair) else {
            return false;
        };
        pair.car == car
            && pair.parked.is_none()
            && self.object_relays.get(&pair.officer).is_some_and(|r| {
                r.updated
                    .is_some_and(|at| at.elapsed() < Duration::from_secs(2))
                    && r.said.is_some_and(|s| s.6 == car)
            })
    }
}

impl super::ObjectRelay {
    pub(super) fn note_patrol(&mut self, model: u64, s: &crate::PlayerState, now: Instant) {
        use crate::flags::{DEAD, DRIVER, IN_VEHICLE};
        let seat = s.flags & (IN_VEHICLE | DRIVER);
        if patrol_driver(model, s) {
            self.patrol = Some(Patrol {
                model: s.vehicle,
                at: s.pos,
                seen: now,
                exited: false,
            });
        } else if let Some(car) = &mut self.patrol {
            // Only the first on-foot sample proves an exit. Later steps
            // away from the car must neither move it nor refresh the time.
            if s.model != model
                || s.health <= 0
                || s.flags & DEAD != 0
                || s.seat_parent != 0
                || s.vehicle != 0
                || s.seat != crate::proto::NO_SEAT
                || seat != 0
                || (!car.exited
                    && (now.saturating_duration_since(car.seen) > Duration::from_secs(4)
                        || dist(car.at, s.pos) > 4.))
            {
                self.patrol = None;
            } else {
                car.exited = true;
            }
        }
    }
}

impl Hub {
    // The client checks the native handle and all seats. Match the recent
    // driver even when the source already owns the street.
    pub(super) fn park_patrol(&mut self, id: u32, model: u64, at: [f32; 3]) -> Option<u32> {
        let source = Participant::from_peer(self.peers.get(&id)?)?;
        let rescue = rescue_vehicle(model);
        if source.bits & DISPATCH_HANDOFF == 0
            || (rescue && source.bits & EMERGENCY_VEHICLES == 0)
            || !self.wanted
            || self.own_peds
            || self.quiet_zones.contains(&source.zone)
            || self.world.traffic.is_some_and(|d| d.value() <= 0.)
        {
            return None;
        }
        let mut drivers = self.dispatch.iter().filter_map(|oid| {
            let o = self.objects.get(oid)?;
            if o.owner != id || o.owner_epoch != 0 {
                return None;
            }
            let relay = self.object_relays.get(oid)?;
            let car = relay.patrol.as_ref()?;
            let d = dist(car.at, at);
            if !car.exited || car.model != model || !(0.0..=4.).contains(&d) {
                return None;
            }
            // A share may have arrived before the exit datagram. The first
            // exit must still be prompt. A retry also needs fresh evidence
            // that the original game still controls a living officer here.
            let since = car.seen.elapsed();
            if since > Duration::from_secs(4) {
                let (_, _, age, riding) = self.live_dispatch(*oid)?;
                if source.bits & PATROL_RETURN == 0
                    || since > Duration::from_secs(12)
                    || age > Duration::from_secs(1)
                    || riding
                    || dist(o.pos, at) > 45.
                    || !relay.source.is_some_and(|(who, connection, _)| {
                        who == id && connection == self.peers[&id].conn.stable_id()
                    })
                {
                    return None;
                }
            }
            Some((*oid, d))
        });
        let (oid, _) = if source.bits & PATROL_RETURN != 0 {
            let driver = drivers.next()?;
            if drivers.next().is_some() {
                return None;
            }
            driver
        } else {
            drivers.min_by(|a, b| a.1.total_cmp(&b.1))?
        };
        let viewers = self.peers.iter().filter_map(|(&who, peer)| {
            (who != id
                && peer.mod_bits & DISPATCH_HANDOFF != 0
                && (!rescue || peer.mod_bits & EMERGENCY_VEHICLES != 0))
                .then(|| Participant::from_peer(peer))
                .flatten()
        });
        if !can_share(self.world, at, source, viewers)
            || self.objects.values().any(|o| {
                o.kind == ObjectKind::Vehicle
                    && self.zone_of(o.owner) == source.zone
                    && dist(o.pos, at) <= 1.8
            })
        {
            return None;
        }
        self.object_relays.get_mut(&oid).unwrap().patrol = None;
        Some(oid)
    }

    fn live_dispatch(&self, id: u32) -> Option<(&crate::NetObject, Participant, Duration, bool)> {
        if !self.dispatch.contains(&id) {
            return None;
        }
        let o = self.objects.get(&id)?;
        let owner = Participant::at_scene(self.peers.get(&o.owner)?)?;
        let relay = self.object_relays.get(&id)?;
        let (health, flags, _, vehicle, ..) = relay.said?;
        if health <= 0 || flags & crate::flags::DEAD != 0 {
            return None;
        }
        let riding = vehicle != 0 || flags & crate::flags::IN_VEHICLE != 0;
        Some((o, owner, relay.updated?.elapsed(), riding))
    }

    pub(super) fn dispatch_contact(&self, id: u32) -> bool {
        self.live_dispatch(id)
            .is_some_and(|(o, owner, age, riding)| {
                owner.alive && !riding && age <= Duration::from_secs(1) && owner.near(o.pos, 60.)
            })
    }

    // During a fade a game stops sampling NPCs before the player moves to
    // the station. A removal and the new player position may arrive in
    // either order. Never hand a live pursuit to another game's AI.
    pub(super) fn dispatch_heir(&self, id: u32, check: Check) -> Option<u32> {
        let (o, source, age, _) = self.live_dispatch(id)?;
        // Keep the original while it still moves. If the game drops it
        // during death, the observer can keep its copy immediately.
        let gone = match check {
            Check::Departed => true,
            Check::Removed => !source.alive,
            Check::Sweep => false,
        };
        if source.bits & DISPATCH_HANDOFF == 0
            || !self.wanted
            || self.own_peds
            || self.quiet_zones.contains(&source.zone)
            || !self.world.ambient
            || self.world.people.is_some_and(|d| d.value() <= 0.)
            || age > Duration::from_secs(12)
            || (!gone
                && (source.near(o.pos, 100.) || self.active_approach(o))
                && (!source.alive || age < Duration::from_secs(3)))
        {
            return None;
        }
        let car = self.return_car(id);
        self.peers
            .iter()
            .filter_map(|(&who, peer)| {
                if who == o.owner
                    || peer.zone != source.zone
                    || peer.mod_bits & DISPATCH_HANDOFF == 0
                    || (rescue_model(o.model) && peer.mod_bits & EMERGENCY_VEHICLES == 0)
                    || self.cull_blocked(id, who)
                {
                    return None;
                }
                let viewer = Participant::from_peer(peer)?;
                if !viewer.near(o.pos, 120.)
                    || self
                        .objects
                        .values()
                        .filter(|x| x.owner == who && x.kind == ObjectKind::Ped)
                        .count()
                        >= super::MAX_PEDS_EACH
                {
                    return None;
                }
                let together = car.is_some_and(|c| self.can_take_patrol(c, who));
                Some((who, dist(viewer.at, o.pos), together))
            })
            .min_by(|a, b| b.2.cmp(&a.2).then(a.1.total_cmp(&b.1)).then(a.0.cmp(&b.0)))
            .map(|(who, ..)| who)
    }

    // Run before removing or replacing the peer, while we still know the
    // source's zone and capabilities. An old connection cannot move a new
    // session's officers. No suitable observer means the scene ends here.
    pub(super) fn leave_dispatch(&mut self, owner: u32, connection: usize) {
        let Some(peer) = self.peers.get(&owner) else {
            return;
        };
        if peer.conn.stable_id() != connection {
            return;
        }
        let zone = peer.zone;
        let ids: Vec<_> = self
            .dispatch
            .iter()
            .copied()
            .filter(|id| self.objects.get(id).is_some_and(|o| o.owner == owner))
            .collect();
        for id in ids {
            let change = if let Some(next) = self.dispatch_heir(id, Check::Departed) {
                self.hand_patrol(id, next);
                self.dispatch.remove(&id);
                let o = self.objects.get_mut(&id).expect("dispatch officer");
                o.assign_owner(next);
                super::bump(&mut self.object_window.transferred, o.kind);
                crate::proto::ServerMsg::Object { object: o.clone() }
            } else {
                self.clear_unseen_patrol(id);
                self.remove_object(id);
                super::bump(&mut self.object_window.removed, ObjectKind::Ped);
                crate::proto::ServerMsg::Removed { object: id }
            };
            self.tell_zone(zone, owner, &change);
        }
    }

    // Clients don't know the other games' capabilities. Recheck when
    // the group changes, even if an older game remains beside the source.
    fn dispatch_viewers(&self, id: u32) -> impl Iterator<Item = Participant> {
        self.peers.iter().filter_map(move |(&other, p)| {
            if other == id {
                None
            } else {
                Participant::from_peer(p)
            }
        })
    }

    fn dispatch_in_scope(&self, id: u32, at: [f32; 3], rescue: bool) -> bool {
        let Some(source) = self.peers.get(&id).and_then(Participant::at_scene) else {
            return false;
        };
        let accepts = |p: &Participant| !rescue || p.bits & EMERGENCY_VEHICLES != 0;
        !self.quiet_zones.contains(&source.zone)
            && accepts(&source)
            && can_share(
                self.world,
                at,
                source,
                self.dispatch_viewers(id).filter(accepts),
            )
    }

    fn approach_in_scope(&self, id: u32, at: [f32; 3], rescue: bool) -> bool {
        let Some(source) = self.peers.get(&id).and_then(Participant::at_scene) else {
            return false;
        };
        let required = if rescue {
            EMERGENCY_VEHICLES | PATROL_APPROACH
        } else {
            PATROL_APPROACH
        };
        self.wanted
            && !self.own_peds
            && self.world.ambient
            && self.world.people.is_none_or(|d| d.value() > 0.)
            && self.world.traffic.is_none_or(|d| d.value() > 0.)
            && !self.quiet_zones.contains(&source.zone)
            && source.bits & required == required
            && source.near(at, PATROL_RANGE)
            && self.dispatch_viewers(id).any(|p| {
                p.zone == source.zone && p.bits & required == required && p.near(at, PATROL_RANGE)
            })
    }

    // Share carries no seat. A follower claiming a rescue driver must prove
    // the car even at close range. Ordinary workers stay with the street owner.
    pub(super) fn admit_dispatch(&mut self, id: u32) {
        self.dispatch.insert(id);
        let o = &self.objects[&id];
        if rescue_model(o.model) || !self.dispatch_in_scope(o.owner, o.pos, false) {
            self.object_relays.entry(id).or_default().updated = Some(Instant::now());
        }
    }

    // A street owner already has permission to share a worker on foot.
    // Give that object priority only if its first sample proves a rescue driver.
    pub(super) fn first_rescue_driver(&mut self, id: u32, state: &crate::PlayerState) {
        let o = &self.objects[&id];
        if o.kind == ObjectKind::Ped
            && o.owner_epoch == 0
            && rescue_model(o.model)
            && patrol_driver(o.model, state)
            && self
                .peers
                .get(&o.owner)
                .and_then(Participant::from_peer)
                .is_some()
            && self.approach_in_scope(o.owner, state.pos, true)
        {
            self.dispatch.insert(id);
        }
    }

    fn pending_approach(&self, id: u32) -> Option<Instant> {
        let r = self.object_relays.get(&id)?;
        r.updated
            .filter(|_| r.source.is_none() && self.dispatch.contains(&id))
    }

    pub(super) fn valid_patrol_start(&self, id: u32, state: &crate::PlayerState) -> bool {
        let Some(since) = self.pending_approach(id) else {
            return true;
        };
        since.elapsed() <= Duration::from_secs(2)
            && self.objects.get(&id).is_some_and(|o| {
                patrol_driver(o.model, state)
                    && self.approach_in_scope(o.owner, state.pos, rescue_model(o.model))
            })
    }

    fn active_approach(&self, o: &crate::NetObject) -> bool {
        let Some(r) = self.object_relays.get(&o.id) else {
            return false;
        };
        r.source.is_some_and(|(who, conn, _)| {
            who == o.owner
                && self
                    .peers
                    .get(&who)
                    .is_some_and(|p| p.conn.stable_id() == conn)
        }) && r
            .patrol
            .as_ref()
            .is_some_and(|p| !p.exited && p.seen.elapsed() < Duration::from_secs(3))
            && self.approach_in_scope(o.owner, o.pos, rescue_model(o.model))
    }

    pub(super) fn dispatch_still_visible(&self, id: u32) -> bool {
        let o = &self.objects[&id];
        if let Some(since) = self.pending_approach(id) {
            return since.elapsed() <= Duration::from_secs(2)
                && self.approach_in_scope(o.owner, o.pos, rescue_model(o.model));
        }
        self.dispatch_in_scope(o.owner, o.pos, rescue_model(o.model)) || self.active_approach(o)
    }

    // Shares carry no stars. The client checks its own wanted level. We
    // can check the model, both participants and the location. The usual
    // per-owner ped budget has already been checked in object_msg.
    pub(super) fn dispatch_share(
        &self,
        id: u32,
        kind: ObjectKind,
        model: u64,
        at: [f32; 3],
    ) -> Admission {
        if kind != ObjectKind::Ped || !self.wanted || self.own_peds || !responder_model(model) {
            return Admission::Ordinary;
        }
        let source = &self.peers[&id];
        let rescue = rescue_model(model);
        if rescue && !self.approach_in_scope(id, at, true) {
            return Admission::Ordinary;
        }
        let nearby = self.dispatch_in_scope(id, at, rescue);
        let approaching = !nearby && (rescue || self.approach_in_scope(id, at, false));
        // The game can keep reporting the old scene after a teleport.
        // A stale pursuit must not be re-admitted as ordinary street life.
        if source.mod_bits & DISPATCH != 0
            && !Participant::from_peer(source).is_some_and(|p| p.near(at, 100.) || approaching)
        {
            return Admission::Reject;
        }
        let active = nearby || approaching;
        // Only compare sightings across games. Within one game the Share
        // serial already rejects replays, and a pair may wear the same uniform.
        if self.objects.values().any(|o| {
            o.kind == ObjectKind::Ped
                && o.owner != id
                && o.model == model
                && (active || self.dispatch.contains(&o.id))
                && self.zone_of(o.owner) == source.zone
                // After a transfer the old game can still report the scene.
                // Keep its cull block even when a fresh share tag arrives.
                && (dist(o.pos, at) <= 1.8
                    || (approaching && self.cull_blocked(o.id, id)
                        && dist(o.pos, at) <= super::TAKE_WITHIN))
        }) {
            return Admission::Reject;
        }
        if !active || (rescue && !super::follows_ambient_at(self, id, at)) {
            return Admission::Ordinary;
        }
        Admission::OwnerOnly
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(distance: f32) -> Participant {
        Participant {
            zone: 1,
            bits: DISPATCH | SHARED_WANTED,
            at: [distance, 0.0, 0.0],
            age: Duration::ZERO,
            alive: true,
        }
    }

    #[test]
    fn only_a_recent_nearby_pair_in_one_zone_can_share() {
        let pair = |source, viewer| can_share(World::default(), [0.0; 3], source, [viewer]);
        let here = player(0.0);
        assert!(pair(player(100.0), player(120.0)));
        assert!(!pair(player(101.0), here));
        assert!(!pair(here, player(121.0)));
        assert!(!pair(here, Participant { zone: 2, ..here }));
        for absent in [
            Participant {
                bits: DISPATCH,
                ..here
            },
            Participant {
                bits: SHARED_WANTED,
                ..here
            },
            Participant {
                age: Duration::from_secs(3),
                ..here
            },
            player(f32::NAN),
        ] {
            assert!(!pair(absent, here));
            assert!(!pair(here, absent));
        }
    }

    #[test]
    fn no_exception_without_an_observer_or_with_people_off() {
        let here = player(0.0);
        let mut world = World::default();
        assert!(!can_share(world, here.at, here, []));
        world.ambient = false;
        assert!(!can_share(world, here.at, here, [here]));
        world.ambient = true;
        world.people = Some("0".parse().unwrap());
        assert!(!can_share(world, here.at, here, [here]));
    }

    #[test]
    fn a_mixed_group_needs_one_capable_viewer_and_never_inherits_a_pursuit() {
        use crate::proto::{ClientMsg, ServerMsg};
        use crate::server::{ServerOptions, hub, object_msg, start, welcome_bits};
        use crate::{Client, Identity};
        use std::time::Instant;

        let rt = tokio::runtime::Runtime::new().unwrap();
        let options = ServerOptions {
            bind: (std::net::Ipv4Addr::LOCALHOST, 0).into(),
            ..Default::default()
        };
        let server = rt.block_on(start(options, |_| {})).unwrap();
        let addr = server.addr.to_string();
        let _clients = ["first", "second", "third"]
            .map(|name| Client::connect(&addr, name, Identity::generate().unwrap()).unwrap());
        let shared = &server.hub;
        let deadline = Instant::now() + Duration::from_secs(10);
        while hub(shared).peers.values().filter(|p| p.announced).count() != 3 {
            assert!(Instant::now() < deadline, "waiting for all three peers");
            std::thread::sleep(Duration::from_millis(10));
        }

        // Exercise the real Share gate under the server lock, without
        // racing state datagrams against reliable commands. Simulate an
        // older leader by giving it the mask negotiated without DISPATCH.
        let [leader, source, viewer]: [u32; 3] = {
            let mut h = hub(shared);
            let ids: Vec<_> = h.peers.keys().copied().collect();
            for p in h.peers.values_mut() {
                p.pos = Some([0.; 3]);
                p.raw_pose = Some(([0.; 3], Instant::now()));
                p.alive = true;
            }
            h.peers.get_mut(&ids[0]).unwrap().mod_bits =
                welcome_bits(Some(SHARED_WANTED), true, true).unwrap();
            h.peers.get_mut(&ids[1]).unwrap().population = Some((Some(ids[0]), 0));
            h.peers.get_mut(&ids[2]).unwrap().raw_pose = None;
            ids.try_into().unwrap()
        };
        let share = |from, tag, x| {
            let msg = ClientMsg::Share {
                kind: ObjectKind::Ped,
                model: 0xe0d227a44387b3e9,
                pos: [x, 0., 0.],
                heading: 0.,
                tag,
            };
            object_msg(shared, from, msg).1.is_some()
        };
        assert!(
            !share(source, 1, 0.),
            "only the old leader has a fresh pose"
        );
        hub(shared).peers.get_mut(&viewer).unwrap().raw_pose = Some(([0.; 3], Instant::now()));
        // Officers in the same game can stand shoulder to shoulder.
        // Share tags distinguish these even though both wear the same uniform.
        assert!(share(source, 1, 0.));
        assert!(share(source, 2, 0.8), "the second officer vanished");
        assert!(!share(source, 2, 0.8), "the same report was replayed");
        assert!(!share(viewer, 1, 0.8), "the other game found a copy");
        // The global per-player ped budget also covers a large pursuit.
        let last = crate::server::MAX_PEDS_EACH as u32;
        for tag in 3..=last {
            assert!(share(source, tag, tag as f32 * 0.5), "officer {tag}");
        }
        assert_eq!(hub(shared).dispatch.len(), last as usize);
        assert!(!share(source, last + 1, 49.), "global ped budget");
        assert!(!share(leader, 1, 0.), "leader found the same officer");
        let object = *hub(shared).objects.keys().next().unwrap();
        assert!(
            object_msg(shared, viewer, ClientMsg::Take { object })
                .1
                .is_none()
        );
        let cull = ClientMsg::Remove {
            object,
            culled: Some(true),
        };
        assert!(matches!(
            object_msg(shared, source, cull).1,
            Some(ServerMsg::Removed { .. })
        ));
        assert!(!share(source, last, 0.), "replaying a tag cannot revive it");
        assert!(share(source, last + 1, 0.), "the cull freed a slot");
        let mut h = hub(shared);
        assert!(h.dispatch_in_scope(source, [0.; 3], false));
        h.peers.get_mut(&viewer).unwrap().raw_pose = None;
        assert!(!h.dispatch_in_scope(source, [0.; 3], false));
        let connection = h.peers[&source].conn.stable_id();
        h.leave_dispatch(source, connection.wrapping_add(1));
        assert_eq!(h.dispatch.len(), last as usize);
        h.leave_dispatch(source, connection);
        assert!(h.dispatch.is_empty() && h.objects.is_empty());
        assert!(h.set_zone(source, 1));
        assert!(h.dispatch.is_empty() && h.objects.is_empty());
    }

    fn group() -> (
        tokio::runtime::Runtime,
        crate::server::Server,
        [crate::Client; 3],
        [u32; 3],
    ) {
        use crate::server::{ServerOptions, hub, start};
        use crate::{Client, Identity};
        use std::time::Instant;

        let rt = tokio::runtime::Runtime::new().unwrap();
        let server = rt
            .block_on(start(
                ServerOptions {
                    bind: (std::net::Ipv4Addr::LOCALHOST, 0).into(),
                    ..Default::default()
                },
                |_| {},
            ))
            .unwrap();
        let shared = &server.hub;
        let clients = ["source", "nearby", "other"].map(|name| {
            Client::connect(
                &server.addr.to_string(),
                name,
                Identity::generate().unwrap(),
            )
            .unwrap()
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while hub(shared).peers.values().filter(|p| p.announced).count() != 3 {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        let ids = {
            let mut h = hub(shared);
            for p in h.peers.values_mut() {
                p.pos = Some([0.; 3]);
                p.raw_pose = Some(([0.; 3], Instant::now()));
                p.alive = true;
            }
            h.peers
                .keys()
                .copied()
                .collect::<Vec<_>>()
                .try_into()
                .unwrap()
        };
        (rt, server, clients, ids)
    }

    #[test]
    fn rescue_dispatch_needs_matching_driver_and_capability_even_up_close() {
        use crate::flags::{DRIVER, IN_VEHICLE};
        use crate::proto::{ClientMsg, PlayerState, ServerMsg};
        use crate::server::{hub, object_msg, said};

        let (_rt, server, _clients, [viewer, source, old]) = group();
        let mut h = hub(&server.hub);
        h.peers.get_mut(&old).unwrap().mod_bits &= !EMERGENCY_VEHICLES;
        h.peers.get_mut(&source).unwrap().population = Some((Some(viewer), 0));
        let model = 0x6134999300302880;
        let pos = [2., 0., 0.];
        let share = |h: &Hub| h.dispatch_share(source, ObjectKind::Ped, model, pos);
        for id in [source, viewer] {
            h.peers.get_mut(&id).unwrap().mod_bits &= !EMERGENCY_VEHICLES;
            assert!(matches!(share(&h), Admission::Ordinary));
            h.peers.get_mut(&id).unwrap().mod_bits |= EMERGENCY_VEHICLES;
        }
        assert!(matches!(share(&h), Admission::OwnerOnly));
        let foot = PlayerState {
            model,
            pos,
            health: 100,
            ..Default::default()
        };
        let driver = PlayerState {
            vehicle: 0x4987c27afc041e6d,
            seat: -1,
            flags: IN_VEHICLE | DRIVER,
            ..foot
        };
        drop(h);
        let request = ClientMsg::Share {
            kind: ObjectKind::Ped,
            model,
            pos,
            heading: 0.,
            tag: 1,
        };
        let Some(ServerMsg::Object { object }) = object_msg(&server.hub, source, request).1 else {
            panic!()
        };
        let id = object.id;
        let mut h = hub(&server.hub);
        assert!(h.dispatch.contains(&id));
        for invalid in [
            foot,
            PlayerState { seat: 0, ..driver },
            PlayerState {
                vehicle: 0x9f174535f0776a5b,
                ..driver
            },
            PlayerState {
                model: 0x903978ed51a7b94a,
                ..driver
            },
        ] {
            assert!(!h.valid_patrol_start(id, &invalid));
        }
        assert!(h.valid_patrol_start(id, &driver));
        let conn = h.peers[&source].conn.stable_id();
        let r = h.object_relays.get_mut(&id).unwrap();
        r.accept(source, conn, 1);
        r.note_patrol(model, &driver, Instant::now());
        r.said = Some(said(&driver));
        assert!(h.valid_patrol_start(id, &foot));
        let r = h.object_relays.get_mut(&id).unwrap();
        r.note_patrol(model, &foot, Instant::now());
        r.said = Some(said(&foot));
        assert!(h.dispatch_still_visible(id));
        assert_eq!(h.dispatch_heir(id, Check::Departed), Some(viewer));
        h.peers.get_mut(&viewer).unwrap().mod_bits &= !EMERGENCY_VEHICLES;
        assert!(!h.dispatch_still_visible(id));
        assert_eq!(h.dispatch_heir(id, Check::Departed), None);
        assert_eq!(h.park_patrol(source, driver.vehicle, pos), None);
        h.peers.get_mut(&viewer).unwrap().mod_bits |= EMERGENCY_VEHICLES;
        assert_eq!(h.park_patrol(source, driver.vehicle, pos), Some(id));
    }

    #[test]
    fn only_a_confirmed_driver_keeps_the_longer_approach_range() {
        use crate::flags::{DRIVER, IN_VEHICLE};
        use crate::proto::{ClientMsg, PlayerState, ServerMsg};
        use crate::server::{hub, object_msg, said};

        let (_rt, server, _clients, [source, viewer, other]) = group();
        let mut h = hub(&server.hub);
        h.peers.get_mut(&other).unwrap().raw_pose = None;
        let model = 0xe0d227a44387b3e9;
        let pos = [PATROL_RANGE, 0., 0.];
        let admit = |h: &Hub, at| h.dispatch_share(source, ObjectKind::Ped, model, at);
        assert!(matches!(admit(&h, pos), Admission::OwnerOnly));
        assert!(matches!(
            admit(&h, [PATROL_RANGE + 1., 0., 0.]),
            Admission::Reject
        ));
        for id in [source, viewer] {
            h.peers.get_mut(&id).unwrap().mod_bits &= !PATROL_APPROACH;
            assert!(matches!(admit(&h, pos), Admission::Reject));
            assert!(matches!(admit(&h, [100., 0., 0.]), Admission::OwnerOnly));
            h.peers.get_mut(&id).unwrap().mod_bits |= PATROL_APPROACH;
        }
        h.world.traffic = Some("0".parse().unwrap());
        assert!(matches!(admit(&h, pos), Admission::Reject));
        h.world.traffic = None;
        h.peers.get_mut(&viewer).unwrap().raw_pose = Some(([-1., 0., 0.], Instant::now()));
        assert!(matches!(admit(&h, pos), Admission::Reject));
        h.peers.get_mut(&viewer).unwrap().raw_pose = Some((pos, Instant::now()));
        drop(h);

        let request = ClientMsg::Share {
            kind: ObjectKind::Ped,
            model,
            pos,
            heading: 0.,
            tag: 1,
        };
        let Some(ServerMsg::Object { object }) = object_msg(&server.hub, source, request).1 else {
            panic!()
        };
        let id = object.id;
        let mut h = hub(&server.hub);
        let foot = PlayerState {
            model,
            pos,
            health: 100,
            ..Default::default()
        };
        let driver = PlayerState {
            vehicle: 42,
            flags: IN_VEHICLE | DRIVER,
            seat: -1,
            ..foot
        };
        assert!(h.dispatch_still_visible(id), "awaiting first state");
        assert!(!h.valid_patrol_start(id, &foot));
        assert!(!h.valid_patrol_start(id, &PlayerState { seat: 0, ..driver }));
        assert!(h.valid_patrol_start(id, &driver));
        let now = Instant::now();
        h.object_relays.get_mut(&id).unwrap().updated = Some(now - Duration::from_secs(3));
        assert!(!h.dispatch_still_visible(id), "no confirmation");
        assert!(!h.valid_patrol_start(id, &driver));
        h.object_relays.get_mut(&id).unwrap().updated = Some(now);
        let conn = h.peers[&source].conn.stable_id();
        let r = h.object_relays.get_mut(&id).unwrap();
        r.accept(source, conn, 1);
        r.note_patrol(model, &driver, now);
        r.said = Some(said(&driver));
        assert!(h.dispatch_still_visible(id));
        assert_eq!(h.dispatch_heir(id, Check::Sweep), None);
        assert_eq!(h.dispatch_heir(id, Check::Departed), Some(viewer));
        h.peers.get_mut(&viewer).unwrap().raw_pose = Some(([0.; 3], now));
        assert!(h.dispatch_still_visible(id));
        assert_eq!(h.dispatch_heir(id, Check::Departed), None);
        h.peers.get_mut(&viewer).unwrap().mod_bits &= !PATROL_APPROACH;
        assert!(!h.dispatch_still_visible(id));
        h.peers.get_mut(&viewer).unwrap().mod_bits |= PATROL_APPROACH;
        h.peers.get_mut(&viewer).unwrap().raw_pose = Some((pos, now));
        assert!(h.valid_patrol_start(id, &foot), "driver can exit");
        let r = h.object_relays.get_mut(&id).unwrap();
        r.accept(source, conn, 2);
        r.note_patrol(model, &foot, now);
        r.said = Some(said(&foot));
        assert!(!h.dispatch_still_visible(id));
        assert_eq!(h.dispatch_heir(id, Check::Sweep), Some(viewer));
        assert_eq!(h.park_patrol(source, 42, pos), None);
    }

    #[test]
    fn a_follower_can_share_the_car_its_officer_just_left_once() {
        use crate::flags::{DRIVER, IN_VEHICLE};
        use crate::proto::{ClientMsg, PARKED_TAG, PlayerState, ServerMsg};
        use crate::server::{hub, object_msg};
        use std::time::Instant;

        let (_rt, server, _clients, [leader, source, viewer]) = group();
        let shared = &server.hub;
        let share = |who, model, x, tag| {
            let msg = ClientMsg::Share {
                kind: if tag & PARKED_TAG == 0 {
                    ObjectKind::Ped
                } else {
                    ObjectKind::Vehicle
                },
                model,
                pos: [x, 0., 0.],
                heading: 0.,
                tag,
            };
            object_msg(shared, who, msg).1
        };
        let officer = 0xe0d227a44387b3e9;
        let Some(ServerMsg::Object { object }) = share(source, officer, 0., 1) else {
            panic!()
        };
        let mut h = hub(shared);
        h.peers.get_mut(&source).unwrap().population = Some((Some(leader), 0));
        h.peers.get_mut(&leader).unwrap().mod_bits &= !DISPATCH_HANDOFF;
        let now = Instant::now();
        let foot = PlayerState {
            model: officer,
            health: 100,
            ..Default::default()
        };
        let car = PlayerState {
            vehicle: 42,
            flags: IN_VEHICLE | DRIVER,
            seat: -1,
            ..foot
        };
        let relay = h.object_relays.entry(object.id).or_default();
        relay.note_patrol(officer, &car, now);
        let park = |tag: u32| share(source, 42, 0., PARKED_TAG | tag);
        drop(h);
        assert!(park(1).is_none(), "still driving");
        let mut h = hub(shared);
        let relay = h.object_relays.get_mut(&object.id).unwrap();
        relay.note_patrol(officer, &foot, now);
        assert!(h.park_patrol(viewer, 42, [0.; 3]).is_none());
        assert!(h.park_patrol(source, 43, [0.; 3]).is_none());
        assert!(h.park_patrol(source, 42, [0., 0., 4.1]).is_none());
        h.peers.get_mut(&source).unwrap().reported_dead = true;
        assert!(h.park_patrol(source, 42, [0.; 3]).is_none());
        h.peers.get_mut(&source).unwrap().reported_dead = false;
        h.peers.get_mut(&viewer).unwrap().mod_bits &= !DISPATCH_HANDOFF;
        assert!(h.park_patrol(source, 42, [0.; 3]).is_none());
        h.peers.get_mut(&viewer).unwrap().mod_bits |= DISPATCH_HANDOFF;
        h.world.traffic = Some("0".parse().unwrap());
        assert!(h.park_patrol(source, 42, [0.; 3]).is_none());
        h.world.traffic = None;
        drop(h);
        let Some(ServerMsg::Object { object: parked }) = park(1) else {
            panic!()
        };
        let mut h = hub(shared);
        assert!(!h.dispatch.contains(&parked.id));
        assert_eq!(parked.owner, source);
        h.remove_object(parked.id);
        assert!(
            h.park_patrol(source, 42, [0.; 3]).is_none(),
            "already consumed"
        );
        let relay = h.object_relays.get_mut(&object.id).unwrap();
        let old = now - Duration::from_secs(5);
        relay.note_patrol(officer, &car, old);
        relay.note_patrol(officer, &foot, now);
        assert!(h.park_patrol(source, 42, [0.; 3]).is_none(), "stale driver");
        let relay = h.object_relays.get_mut(&object.id).unwrap();
        relay.note_patrol(officer, &car, now);
        relay.note_patrol(
            officer,
            &PlayerState {
                pos: [5., 0., 0.],
                ..foot
            },
            now,
        );
        relay.note_patrol(officer, &foot, now);
        assert!(
            h.park_patrol(source, 42, [0.; 3]).is_none(),
            "walked back later"
        );
        let relay = h.object_relays.get_mut(&object.id).unwrap();
        relay.note_patrol(officer, &car, now);
        relay.note_patrol(officer, &foot, now);
        h.objects.insert(parked.id, parked);
        assert!(
            h.park_patrol(source, 42, [0.; 3]).is_none(),
            "already parked"
        );
    }

    fn parked_pair(shared: &crate::server::Shared, source: u32) -> (u32, u32) {
        use crate::flags::{DRIVER, IN_VEHICLE};
        use crate::proto::{ClientMsg, PARKED_TAG, PlayerState, ServerMsg};
        use crate::server::{hub, object_msg, said};

        let share = |kind, model, tag| {
            let msg = ClientMsg::Share {
                kind,
                model,
                tag,
                pos: [0.; 3],
                heading: 0.,
            };
            let Some(ServerMsg::Object { object }) = object_msg(shared, source, msg).1 else {
                panic!()
            };
            object.id
        };
        let model = 0xe0d227a44387b3e9;
        let officer = share(ObjectKind::Ped, model, 1);
        let mut h = hub(shared);
        let now = Instant::now();
        let connection = h.peers[&source].conn.stable_id();
        let relay = h.object_relays.entry(officer).or_default();
        let foot = PlayerState {
            model,
            health: 100,
            ..Default::default()
        };
        relay.note_patrol(
            model,
            &PlayerState {
                vehicle: 42,
                flags: IN_VEHICLE | DRIVER,
                seat: -1,
                ..foot
            },
            now,
        );
        relay.note_patrol(model, &foot, now);
        relay.accept(source, connection, 1);
        relay.said = Some(said(&foot));
        drop(h);
        (officer, share(ObjectKind::Vehicle, 42, PARKED_TAG | 1))
    }

    #[test]
    fn patrol_retry_needs_a_prompt_exit_and_current_owner_evidence() {
        use crate::flags::{DRIVER, IN_VEHICLE};
        use crate::server::{hub, said};
        let (_rt, server, _clients, [source, ..]) = group();
        let (officer, car) = parked_pair(&server.hub, source);
        let mut h = hub(&server.hub);
        h.remove_object(car);
        let model = h.objects[&officer].model;
        let foot = crate::PlayerState {
            model,
            health: 100,
            ..Default::default()
        };
        let driving = crate::PlayerState {
            vehicle: 42,
            flags: IN_VEHICLE | DRIVER,
            seat: -1,
            ..foot
        };
        let now = Instant::now();
        let left = now - Duration::from_secs(7);
        let relay = h.object_relays.get_mut(&officer).unwrap();
        relay.note_patrol(model, &driving, left);
        relay.note_patrol(model, &foot, now);
        assert!(h.park_patrol(source, 42, [0.; 3]).is_none());
        let relay = h.object_relays.get_mut(&officer).unwrap();
        relay.note_patrol(model, &driving, left);
        relay.note_patrol(model, &foot, left + Duration::from_millis(100));
        relay.updated = Some(left);
        assert!(h.park_patrol(source, 42, [0.; 3]).is_none());
        h.object_relays.get_mut(&officer).unwrap().updated = Some(now);
        h.peers.get_mut(&source).unwrap().mod_bits &= !PATROL_RETURN;
        assert!(h.park_patrol(source, 42, [0.; 3]).is_none());
        h.peers.get_mut(&source).unwrap().mod_bits |= PATROL_RETURN;
        h.object_relays.get_mut(&officer).unwrap().said = Some(said(&driving));
        assert!(h.park_patrol(source, 42, [0.; 3]).is_none());
        h.object_relays.get_mut(&officer).unwrap().said = Some(said(&foot));
        h.objects.get_mut(&officer).unwrap().pos = [46., 0., 0.];
        assert!(h.park_patrol(source, 42, [0.; 3]).is_none());
        h.objects.get_mut(&officer).unwrap().pos = [0.; 3];
        let relay = h.object_relays.get_mut(&officer).unwrap();
        let connection = relay.source.take();
        assert!(h.park_patrol(source, 42, [0.; 3]).is_none());
        h.object_relays.get_mut(&officer).unwrap().source = connection;
        assert_eq!(h.park_patrol(source, 42, [0.; 3]), Some(officer));
        assert!(h.park_patrol(source, 42, [0.; 3]).is_none());
        let relay = h.object_relays.get_mut(&officer).unwrap();
        let old = now - Duration::from_secs(13);
        relay.note_patrol(model, &driving, old);
        relay.note_patrol(model, &foot, old);
        relay.note_patrol(model, &foot, now);
        assert!(h.park_patrol(source, 42, [0.; 3]).is_none());
    }

    #[test]
    fn patrol_returns_to_its_driver_on_disconnect_and_only_the_pair_can_share_a_seat() {
        use crate::flags::{DRIVER, IN_VEHICLE};
        use crate::proto::PlayerState;
        use crate::server::{hub, occupied_parked, said};
        let (_rt, server, _clients, [source, other, viewer]) = group();
        let (officer, car) = parked_pair(&server.hub, source);
        let mut h = hub(&server.hub);
        h.peers.get_mut(&other).unwrap().mod_bits &= !PATROL_RETURN;
        let drive = PlayerState {
            model: h.objects[&officer].model,
            health: 100,
            vehicle: 42,
            flags: IN_VEHICLE | DRIVER,
            seat: -1,
            seat_parent: car,
            ..Default::default()
        };
        assert!(!h.patrol_seat(officer, &drive));
        let connection = h.peers[&source].conn.stable_id();
        h.leave_dispatch(source, connection);
        for id in [officer, car] {
            assert_eq!(
                (h.objects[&id].owner, h.objects[&id].owner_epoch),
                (viewer, 1)
            );
        }
        for mut bad in [
            PlayerState { model: 3, ..drive },
            PlayerState {
                vehicle: 43,
                ..drive
            },
            PlayerState { seat: 0, ..drive },
            PlayerState {
                flags: IN_VEHICLE,
                ..drive
            },
            PlayerState {
                seat_parent: car + 1,
                ..drive
            },
            PlayerState {
                pos: [50.; 3],
                ..drive
            },
        ] {
            h.check_patrol_state(officer, &mut bad);
            assert_eq!(bad.seat_parent, 0);
        }
        let mut good = drive;
        h.check_patrol_state(officer, &mut good);
        assert_eq!(good.seat_parent, car);
        h.object_relays.get_mut(&officer).unwrap().said = Some(said(&good));
        assert!(occupied_parked(&h, &h.objects[&car]));
        h.remove_object(car);
        h.check_patrol_state(officer, &mut good);
        assert_eq!(good.seat_parent, 0);
    }

    #[test]
    fn patrol_rechecks_movement_occupancy_and_scene_before_arrest_handoff() {
        use crate::server::hub;
        let (_rt, server, _clients, [source, viewer, other]) = group();
        let (officer, car) = parked_pair(&server.hub, source);
        let mut h = hub(&server.hub);
        let now = Instant::now();
        h.peers.get_mut(&source).unwrap().raw_pose = Some(([300., 0., 0.], now));
        assert_eq!(h.dispatch_heir(officer, Check::Sweep), Some(viewer));
        assert_eq!(h.return_car(officer), Some(car));
        h.object_relays.get_mut(&car).unwrap().updated = Some(now - Duration::from_secs(13));
        assert_eq!(h.return_car(officer), None);
        h.object_relays.get_mut(&car).unwrap().updated = Some(now);
        h.objects.get_mut(&car).unwrap().owner = other;
        assert_eq!(h.return_car(officer), None);
        h.objects.get_mut(&car).unwrap().owner = source;
        h.peers.get_mut(&viewer).unwrap().raw_pose = Some(([121., 0., 0.], now));
        assert!(!h.can_take_patrol(car, viewer));
        h.peers.get_mut(&viewer).unwrap().raw_pose = Some(([0.; 3], now));
        h.objects.get_mut(&car).unwrap().pos = [8., 0., 0.];
        assert_eq!(h.return_car(officer), None);
        h.objects.get_mut(&car).unwrap().pos = [0.; 3];
        h.objects.get_mut(&officer).unwrap().pos = [46., 0., 0.];
        assert_eq!(h.return_car(officer), None);
        h.objects.get_mut(&officer).unwrap().pos = [0.; 3];
        let peer = h.peers.get_mut(&other).unwrap();
        peer.seat_parent = Some(car);
        peer.passenger_at = Some(now);
        assert_eq!(h.return_car(officer), None);
        h.peers.get_mut(&other).unwrap().seat_parent = None;
        h.peers.get_mut(&viewer).unwrap().zone = 1;
        h.peers.get_mut(&other).unwrap().raw_pose = None;
        assert_eq!(h.dispatch_heir(officer, Check::Departed), None);
        let connection = h.peers[&source].conn.stable_id();
        h.leave_dispatch(source, connection);
        assert!(!h.objects.contains_key(&officer));
        assert!(!h.objects.contains_key(&car));
    }

    #[test]
    fn patrol_does_not_guess_between_two_matching_drivers() {
        use crate::proto::{ClientMsg, ServerMsg};
        use crate::server::{hub, object_msg};
        let (_rt, server, _clients, [source, ..]) = group();
        let shared = &server.hub;
        let (officer, car) = parked_pair(shared, source);
        let msg = ClientMsg::Share {
            kind: ObjectKind::Ped,
            model: 0xe0d227a44387b3e9,
            tag: 2,
            pos: [1., 0., 0.],
            heading: 0.,
        };
        let Some(ServerMsg::Object { object }) = object_msg(shared, source, msg).1 else {
            panic!()
        };
        let mut h = hub(shared);
        let mut moved = crate::PlayerState {
            vehicle: 42,
            pos: [5., 0., 0.],
            ..Default::default()
        };
        h.check_patrol_state(car, &mut moved);
        assert!(h.return_car(officer).is_none());
        h.remove_object(car);
        for id in [officer, object.id] {
            h.object_relays.entry(id).or_default().patrol = Some(Patrol {
                model: 42,
                at: [0.; 3],
                seen: Instant::now(),
                exited: true,
            });
        }
        assert!(h.park_patrol(source, 42, [0.; 3]).is_none());
        h.remove_object(object.id);
        assert_eq!(h.park_patrol(source, 42, [0.; 3]), Some(officer));
    }

    #[test]
    fn only_a_live_observer_can_take_over_when_the_source_leaves_the_scene() {
        use crate::proto::{ClientMsg, PlayerState, ServerMsg};
        use crate::server::{hub, object_msg, said};
        use std::time::Instant;

        let (_rt, server, _clients, [source, nearby, other]) = group();
        let shared = &server.hub;
        let request = ClientMsg::Share {
            kind: ObjectKind::Ped,
            model: 0xe0d227a44387b3e9,
            pos: [1., 0., 0.],
            heading: 0.,
            tag: 1,
        };
        let Some(ServerMsg::Object { object }) = object_msg(shared, source, request).1 else {
            panic!()
        };
        let id = object.id;
        let mut h = hub(shared);
        assert!(h.dispatch.contains(&id));
        let state = PlayerState {
            health: 100,
            ..Default::default()
        };
        let r = h.object_relays.entry(id).or_default();
        r.accept(source, 1, 1);
        r.said = Some(said(&state));
        assert!(h.dispatch_contact(id));
        h.objects.get_mut(&id).unwrap().pos = [60., 0., 0.];
        assert!(h.dispatch_contact(id));
        h.objects.get_mut(&id).unwrap().pos = [60.1, 0., 0.];
        assert!(!h.dispatch_contact(id));
        h.objects.get_mut(&id).unwrap().pos = object.pos;
        assert_eq!(
            h.dispatch_heir(id, Check::Sweep),
            None,
            "the current pursuit stays with its source"
        );
        // The player can still be at the scene while the fade has stopped
        // sending NPC updates. Don't revive a long abandoned body.
        h.peers.get_mut(&other).unwrap().mod_bits &= !DISPATCH_HANDOFF;
        h.peers.get_mut(&source).unwrap().alive = false;
        assert!(h.dispatch_in_scope(source, object.pos, false));
        assert!(!h.dispatch_contact(id));
        assert!(matches!(
            h.dispatch_share(source, ObjectKind::Ped, object.model, object.pos),
            Admission::Reject
        ));
        assert_eq!(h.dispatch_heir(id, Check::Sweep), None);
        assert_eq!(h.dispatch_heir(id, Check::Removed), Some(nearby));
        h.peers.get_mut(&nearby).unwrap().reported_dead = true;
        assert_eq!(h.dispatch_heir(id, Check::Removed), None);
        h.peers.get_mut(&nearby).unwrap().reported_dead = false;
        h.object_relays.get_mut(&id).unwrap().updated =
            Some(Instant::now() - Duration::from_secs(4));
        assert_eq!(
            h.dispatch_heir(id, Check::Sweep),
            None,
            "still at the respawn point"
        );
        h.peers.get_mut(&source).unwrap().alive = true;
        assert_eq!(h.dispatch_heir(id, Check::Sweep), Some(nearby));
        h.object_relays.get_mut(&id).unwrap().updated =
            Some(Instant::now() - Duration::from_secs(13));
        assert_eq!(h.dispatch_heir(id, Check::Sweep), None);
        h.object_relays.get_mut(&id).unwrap().updated = Some(Instant::now());
        h.peers.get_mut(&source).unwrap().raw_pose = Some(([300., 0., 0.], Instant::now()));
        assert!(!h.dispatch_contact(id));
        assert_eq!(h.dispatch_heir(id, Check::Sweep), Some(nearby));
        h.peers.get_mut(&nearby).unwrap().alive = false;
        assert_eq!(h.dispatch_heir(id, Check::Sweep), None);
        h.peers.get_mut(&nearby).unwrap().alive = true;
        h.peers.get_mut(&nearby).unwrap().raw_pose = Some(([121.1, 0., 0.], Instant::now()));
        assert_eq!(h.dispatch_heir(id, Check::Sweep), None);
        assert_eq!(h.dispatch_heir(id, Check::Departed), None);
        h.peers.get_mut(&nearby).unwrap().raw_pose = Some(([0.; 3], Instant::now()));
        h.object_relays.get_mut(&id).unwrap().said =
            Some(said(&PlayerState { health: 0, ..state }));
        assert_eq!(h.dispatch_heir(id, Check::Sweep), None);
        h.object_relays.get_mut(&id).unwrap().said = Some(said(&state));
        drop(h);
        let remove = || ClientMsg::Remove {
            object: id,
            culled: None,
        };
        let Some(ServerMsg::Object { object: handed }) = object_msg(shared, source, remove()).1
        else {
            panic!()
        };
        assert_eq!(
            (handed.id, handed.owner, handed.owner_epoch),
            (id, nearby, 1)
        );
        assert!(!hub(shared).dispatch.contains(&id));
        assert!(object_msg(shared, source, remove()).1.is_none());
        assert_eq!(hub(shared).objects[&id].owner, nearby);
        // A fresh tag from the departed owner cannot recreate a second
        // crowd at the old location through normal ambient sharing.
        let retry = ClientMsg::Share {
            kind: ObjectKind::Ped,
            model: object.model,
            pos: [6., 0., 0.],
            heading: 0.,
            tag: 2,
        };
        assert!(object_msg(shared, source, retry).1.is_none());
        assert_eq!(hub(shared).objects.len(), 1);
    }
}
