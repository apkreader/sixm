//! The former pursuit's driver walks back to its own car after handoff.
use super::*;
use crate::{objects, parked};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Wait,
    Board,
    Drive,
    Leave,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_walk_to_the_door_is_one_task_and_a_verified_seat_starts_the_next() {
        let now = Instant::now();
        let mut trip = Trip::new(8, now);
        assert_eq!(trip.action(None, now), Action::Wait);
        assert_eq!(trip.action(Some(12.), now), Action::Board);
        for i in 1..=10 {
            assert_eq!(
                trip.action(Some(12. - i as f32), now + Duration::from_secs(i)),
                Action::Wait
            );
        }
        assert_eq!(trip.seated(now, || true), Action::Drive);
        assert_eq!(trip.seated(now, || true), Action::Wait);
        assert_eq!(trip.action(Some(1.), now), Action::Leave);
    }

    #[test]
    fn one_missing_seat_read_after_a_long_drive_does_not_break_the_pair() {
        let start = Instant::now();
        let mut trip = Trip::new(8, start);
        assert_eq!(trip.action(Some(2.), start), Action::Board);
        assert_eq!(trip.seated(start, || false), Action::Wait);
        assert!(!trip.driving);
        assert_eq!(trip.seated(start, || true), Action::Drive);
        let later = start + Duration::from_secs(30);
        assert_eq!(trip.action(None, later), Action::Wait);
        assert_eq!(
            trip.seated(later, || panic!("duplicate drive task")),
            Action::Wait
        );
        assert_eq!(
            trip.action(None, later + Duration::from_secs(4)),
            Action::Wait
        );
        assert_eq!(
            trip.action(None, later + Duration::from_secs(7)),
            Action::Leave
        );
    }

    #[test]
    fn a_missing_car_or_a_blocked_door_does_not_hold_the_driver_forever() {
        let now = Instant::now();
        let mut trip = Trip::new(8, now);
        assert_eq!(
            trip.action(None, now + Duration::from_secs(3)),
            Action::Leave
        );
        for distance in [f32::NAN, 46.] {
            assert_eq!(Trip::new(8, now).action(Some(distance), now), Action::Leave);
        }
        let mut trip = Trip::new(8, now);
        assert_eq!(trip.action(Some(3.), now), Action::Board);
        assert_eq!(
            trip.action(Some(3.), now + Duration::from_secs(7)),
            Action::Leave
        );
    }
}

#[derive(Clone, Copy)]
pub(super) struct Trip {
    pub(super) car: u32,
    handle: Option<Guid>,
    pub(super) driving: bool,
    closest: f32,
    progress: Instant,
    uncertain: Option<Instant>,
}

impl Trip {
    pub(super) fn new(car: u32, now: Instant) -> Self {
        Self {
            car,
            handle: None,
            driving: false,
            closest: f32::INFINITY,
            progress: now,
            uncertain: Some(now),
        }
    }

    fn seated(&mut self, now: Instant, drive: impl FnOnce() -> bool) -> Action {
        if self.driving {
            self.uncertain = None;
            return Action::Wait;
        }
        if !drive() {
            return self.action(None, now);
        }
        self.driving = true;
        self.uncertain = None;
        Action::Drive
    }

    fn action(&mut self, distance: Option<f32>, now: Instant) -> Action {
        let Some(d) = distance else {
            // A missing seat read can occur long after the walk ended.
            let since = *self.uncertain.get_or_insert(now);
            return if now.saturating_duration_since(since) < Duration::from_secs(2) {
                Action::Wait
            } else {
                Action::Leave
            };
        };
        self.uncertain = None;
        if self.driving || !(0.0..=45.).contains(&d) {
            return Action::Leave;
        }
        let first = self.closest.is_infinite();
        if d + 0.4 < self.closest {
            self.closest = d;
            self.progress = now;
        } else if now.saturating_duration_since(self.progress) >= Duration::from_secs(6) {
            // The door may be against a wall. Never warp a driver through it.
            return Action::Leave;
        }
        if first { Action::Board } else { Action::Wait }
    }

    pub(super) fn parent(self, car: Option<Guid>) -> Option<u32> {
        (self.handle.is_some() && self.handle == car).then_some(self.car)
    }

    fn update(&mut self, m: &Mod, view: &View, id: u32, ped: Guid, now: Instant) -> Action {
        let Some((_, vehicle)) = objects::return_grants(view, id, self.car) else {
            return Action::Leave;
        };
        let Some(car) =
            objects::seat_vehicle(self.car).filter(|&g| objects::grant_ready(vehicle, g))
        else {
            return self.action(None, now);
        };
        if self.handle.is_some_and(|old| old != car)
            || objects::object_id_for_vehicle(car) != Some(self.car)
            || world::model_of(m, car) != Some(vehicle.model)
            || parked::protected_car(car)
        {
            return Action::Leave;
        }
        let riding = game::in_any_vehicle(m, ped);
        if riding == Some(true) {
            let Some(current) = world::vehicle_of(m, ped) else {
                return self.action(None, now);
            };
            if current != car {
                return Action::Leave;
            }
            if world::seat_occupant(m, car, -1) == Some(Some(ped))
                && parked::patrol_driver(m, car, ped)
            {
                if !self.driving && !world::can_take_task(m, ped) {
                    return self.action(None, now);
                }
                self.handle = Some(car);
                return self.seated(now, || drive_on(m, ped, car));
            }
            return self.action(None, now);
        }
        // The seat can report this driver before the door animation ends.
        // Let the game finish the entry before switching tasks.
        if riding.is_none() || world::seat_occupant(m, car, -1) == Some(Some(ped)) {
            return self.action(None, now);
        }
        if !parked::available_patrol(m, car) || world::combat_read(m, ped) != Some(false) {
            return Action::Leave;
        }
        let Some((at, to)) = game::coords(m, ped).zip(game::coords(m, car)) else {
            return self.action(None, now);
        };
        if (at.z - to.z).abs() >= 6. {
            return Action::Leave;
        }
        self.handle = Some(car);
        self.action(Some(at.distance(to)), now)
    }

    pub(super) fn tick(
        mut self,
        m: &Mod,
        view: &View,
        id: u32,
        ped: Guid,
        now: Instant,
    ) -> Option<Self> {
        // Check the handle again after any time spent walking to the car.
        let (Some(model), Some(player), Some(health)) = (
            world::model_of(m, ped),
            game::player_ped(m),
            world::health(m, ped),
        ) else {
            return (self.action(None, now) == Action::Wait).then_some(self);
        };
        if model != view.objects.get(&id)?.model
            || crate::skin::is_own(ped)
            || player == ped
            || health <= 0
        {
            return None;
        }
        match self.update(m, view, id, ped, now) {
            Action::Wait => {}
            Action::Board
                if world::can_take_task(m, ped) && world::board(m, ped, self.handle?, -1) =>
            {
                m.log(&format!(
                    "ev=patrol_return officer={id} car={} task=board",
                    self.car
                ));
            }
            Action::Drive => {
                m.log(&format!(
                    "ev=patrol_return officer={id} car={} task=drive",
                    self.car
                ));
            }
            _ => {
                if game::in_any_vehicle(m, ped) == Some(false)
                    && world::can_take_task(m, ped)
                    && world::combat_read(m, ped) == Some(false)
                {
                    if self.handle.is_some() {
                        world::end_tasks(m, ped);
                    }
                    wander(m, ped);
                }
                m.log(&format!(
                    "ev=patrol_return officer={id} car={} task=leave",
                    self.car
                ));
                return None;
            }
        }
        Some(self)
    }
}
