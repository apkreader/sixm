//! Render a remote officer between real movement samples. Keep separate
//! walking orders out of a close paired animation.
use super::*;

fn prediction(a: &PlayerState, b: &PlayerState) -> f64 {
    let v = b.velocity;
    let forward = (b.pos[0] - a.pos[0]) * v[0] + (b.pos[1] - a.pos[1]) * v[1];
    if same_motion(a, b)
        && crate::npcs::effects::on_foot(a)
        && crate::npcs::effects::on_foot(b)
        && (0.25..=10.).contains(&b.speed)
        && (0.25..=10.).contains(&v[0].hypot(v[1]))
        && forward > 0.
    {
        0.05
    } else {
        0.
    }
}

pub(super) fn sample(
    clock: &mut Option<f64>,
    delay: &mut Option<(Instant, Duration)>,
    history: &VecDeque<(PlayerState, Instant)>,
    now: Instant,
) -> Option<PlayerState> {
    let (latest, received) = history.back()?;
    let cut = (1..history.len())
        .rev()
        .find(|&i| {
            let (a, b) = (&history[i - 1].0, &history[i].0);
            !same_motion(a, b)
                || !crate::npcs::effects::on_foot(a)
                || !(1..=500).contains(&b.time.saturating_sub(a.time))
                || v3(a.pos).distance(v3(b.pos)) > 6.
        })
        .unwrap_or(0);
    if history.len() - cut < 2 || !crate::npcs::effects::on_foot(latest) {
        *clock = None;
        *delay = None;
        return Some(*latest);
    }
    let recent;
    let history = if cut == 0 {
        history
    } else {
        recent = history.iter().skip(cut).copied().collect();
        &recent
    };
    // Leave room for one interval plus delivery jitter. A player RTT lead
    // would regularly put a 5 Hz officer beyond its last known step.
    let ms = Duration::from_millis;
    let wanted = (slow_sender(history) + ms(80)).clamp(ms(130), ms(245));
    let lag = steady_lead(delay, wanted, now);
    let trim = steady(clock, history, now) + lag.as_secs_f64() - DELAY.as_secs_f64();
    let t = -offset_of(history, now) - trim - DELAY.as_secs_f64();
    let ahead = t - f64::from(latest.time) / 1000.;
    let mut result = if ahead < 0. {
        sample_at(history, now, Duration::ZERO, trim)?
    } else {
        let mut s = *latest;
        let dt = ahead.min(prediction(&history[history.len() - 2].0, latest)) as f32;
        if dt > 0. {
            for i in 0..2 {
                s.pos[i] += s.velocity[i] * dt;
            }
        }
        if now.saturating_duration_since(*received) > ms(300) {
            s.velocity = [0.; 3];
            s.speed = 0.;
            s.flags &= !(flags::WALKING | flags::RUNNING | flags::SPRINTING);
        }
        s
    };
    // Movement buffering must not replay an earlier muzzle flash.
    result.flags = (result.flags & !flags::SHOOTING) | (latest.flags & flags::SHOOTING);
    if latest.flags & flags::SHOOTING != 0 {
        result.aim = latest.aim;
        result.weapon = latest.weapon;
    }
    Some(result)
}

pub(super) fn paired(view: &View, entity: EntityRef, ped: Guid, now: Instant) -> bool {
    use crate::pose::dispatch;
    match entity {
        EntityRef::Player(owner) => dispatch::partner(view, owner, now).is_some_and(|id| {
            clone_of(id).is_some_and(|officer| crate::pose::paired(owner, ped, id, officer))
        }),
        EntityRef::Object(id) => {
            let dispatch::Officer::Contact(owner) = dispatch::officer(view, id, now) else {
                return false;
            };
            ped_of(owner).is_some_and(|body| crate::pose::paired(owner, body, id, ped))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn officer_stops_without_a_phantom_step_or_a_turn_backwards() {
        let start = Instant::now();
        let walking = PlayerState {
            pos: [1., 0., 0.],
            velocity: [2., 0., 0.],
            speed: 2.,
            health: 100,
            flags: flags::WALKING,
            time: 100,
            ..Default::default()
        };
        let stopped = PlayerState {
            pos: [1.15, 0., 0.],
            time: 200,
            velocity: [0.; 3],
            speed: 0.,
            flags: 0,
            ..walking
        };
        let history = VecDeque::from([
            (walking, start),
            (stopped, start + Duration::from_millis(100)),
        ]);
        let s = sample(
            &mut None,
            &mut None,
            &history,
            start + Duration::from_millis(370),
        )
        .unwrap();
        assert_eq!(s.pos, stopped.pos);
        assert_eq!(s.velocity, [0.; 3]);
        let reverse = PlayerState {
            velocity: [-1., 0., 0.],
            speed: 1.,
            ..stopped
        };
        assert_eq!(prediction(&walking, &reverse), 0.);
        assert!(
            prediction(
                &walking,
                &PlayerState {
                    pos: [1.2, 0., 0.],
                    ..walking
                }
            ) <= 0.05
        );
    }

    #[test]
    fn officer_sampling_never_carries_a_car_into_the_walk() {
        let start = Instant::now();
        let car = PlayerState {
            vehicle: 7,
            flags: flags::IN_VEHICLE | flags::DRIVER,
            time: 100,
            ..Default::default()
        };
        let foot = PlayerState {
            vehicle: 0,
            flags: 0,
            time: 200,
            health: 100,
            ..Default::default()
        };
        let q = VecDeque::from([(car, start), (foot, start + Duration::from_millis(100))]);
        assert_eq!(
            sample(&mut None, &mut None, &q, start + Duration::from_millis(110)).unwrap(),
            foot
        );
    }
}
