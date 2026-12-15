//! Initial placement only. X points right and Y forward in model space.
use crate::{ride, world};
use larp_mod_api::{Args, Guid, Mod, Vector3, game, natives as n};

struct Bounds {
    lo: [f32; 8],
    hi: [f32; 8],
}

impl Bounds {
    fn read(m: &Mod, model: u64) -> Option<Self> {
        let (lo, hi) = ride::bounds(m, model)?;
        Some(Self { lo, hi })
    }

    // Covers the occupied car even on a bank or at a different heading.
    fn radius(&self) -> f32 {
        (0..3).map(|i| self.lo[i].abs().max(self.hi[i].abs()).powi(2)).sum::<f32>().sqrt()
    }

    fn initial(
        &self, requested: Vector3, degrees: f32, player: Vector3, car: Option<(Vector3, f32)>,
        mut surface: impl FnMut(Vector3) -> Option<f32>,
    ) -> Option<Vector3> {
        let finite = |v: Vector3| v.x.is_finite() && v.y.is_finite() && v.z.is_finite();
        if !finite(requested) || !finite(player) || !degrees.is_finite() { return None; }
        let (s, c) = degrees.to_radians().sin_cos();
        let forward = |v: Vector3| v.y * c - v.x * s;
        let right = |v: Vector3| v.x * c + v.y * s;
        let mut shift = 0.0_f32;
        let mut overlaps = false;
        // Clear both with a single separating plane; do not assume a centred pivot.
        for (centre, radius) in [Some((player, 1.0)), car].into_iter().flatten() {
            if !finite(centre) || !radius.is_finite() { return None; }
            let lateral = right(centre) - right(requested);
            if lateral + radius >= self.lo[0] && lateral - radius <= self.hi[0] {
                let along = forward(centre) - forward(requested);
                overlaps |= along - radius <= self.hi[1] && along + radius >= self.lo[1];
                shift = shift.max(along + radius - self.lo[1]);
            }
        }
        if !overlaps { shift = 0.; }
        let mut at = Vector3::new(requested.x - s * shift, requested.y + c * shift, requested.z);
        if !finite(at) || shift > 300. { return None; }
        // On a slope a centre sample alone can put a wing or tail underground.
        let mut highest = f32::NEG_INFINITY;
        for (x, y) in [(0., 0.), (self.lo[0], self.lo[1]), (self.lo[0], self.hi[1]),
            (self.hi[0], self.lo[1]), (self.hi[0], self.hi[1])] {
            let z = surface(Vector3::new(at.x + c*x - s*y, at.y + s*x + c*y, at.z))?;
            if !z.is_finite() { return None; }
            highest = highest.max(z);
        }
        // Retain the exact ordinary spawn height when already clear and close.
        let floor = highest - self.lo[2];
        if at.z < floor || at.z > floor + 1.5 { at.z = floor + 0.05; }
        Some(at)
    }
}

fn surface(m: &Mod, at: Vector3, boat: bool) -> Option<f32> {
    let from = Vector3::new(at.x, at.y, at.z + 5.);
    let mut z = [f32::NAN; 8];
    let mut normal = [0.0f32; 8];
    let found = m.call(n::GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD,
        &Args::new().vector(from).ptr(z.as_mut_ptr()).ptr(normal.as_mut_ptr()))?.bool();
    let land = (found && z[0].is_finite()).then_some(z[0]);
    // Over deep water do not aim for the seabed. At the shore use the higher surface.
    let water = if boat {
        let mut height = [f32::NAN; 8];
        let wet = m.call(n::GET_WATER_HEIGHT_NO_WAVES,
            &Args::new().vector(from).ptr(height.as_mut_ptr()))?.bool();
        (wet && height[0].is_finite()).then_some(height[0])
    } else { None };
    let result = land.into_iter().chain(water).reduce(f32::max)
        .filter(|h| (*h - at.z).abs() <= 8.);
    if result.is_none() {
        m.call(n::REQUEST_COLLISION_AT_COORD, &Args::new().vector(at));
    }
    result
}

pub(super) fn place(m: &Mod, ped: Guid, model: u64, requested: Vector3, heading: f32) -> Option<Vector3> {
    let bounds = Bounds::read(m, model)?;
    let occupied = if game::in_any_vehicle(m, ped)? {
        let car = world::vehicle_of(m, ped)?;
        let size = Bounds::read(m, world::model_of(m, car)?)?;
        Some((game::coords(m, car)?, size.radius() + 0.5))
    } else { None };
    let boat = m.call(n::IS_THIS_MODEL_A_BOAT, &Args::new().u64(model))?.bool();
    bounds.initial(requested, heading, game::coords(m, ped)?, occupied, |p| surface(m, p, boat))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(width: f32, rear: f32, nose: f32, bottom: f32) -> Bounds {
        Bounds { lo: [-width, -rear, -bottom, 0., 0., 0., 0., 0.],
            hi: [width, nose, 1., 0., 0., 0., 0., 0.] }
    }

    #[test]
    fn ordinary_car_keeps_both_default_origins() {
        let car = bounds(1., 2.5, 2., 0.65);
        for ahead in [5., 6.] {
            let requested = Vector3::new(12., ahead, 10.9);
            let at = car.initial(requested, 0., Vector3::new(12., 0., 10.9), None, |_| Some(10.)).unwrap();
            assert_eq!((at.x, at.y, at.z), (requested.x, requested.y, requested.z));
        }
    }

    #[test]
    fn asymmetric_jet_clears_tail_and_highest_rotated_corner() {
        let jet = bounds(14., 12., 8., 3.);
        let at = jet.initial(Vector3::new(-5., 0., 1.), 90., Vector3::new(0., 0., 1.),
            None, |p| Some(p.y * 0.1)).unwrap();
        assert!((at.x + 13.).abs() < 0.001);
        assert!((at.z - 4.45).abs() < 0.001);
    }

    #[test]
    fn occupied_car_clears_actual_centre_not_just_seat() {
        let other = bounds(2., 4., 3., 1.);
        let car = bounds(1., 2., 2., 0.65);
        let at = car.initial(Vector3::new(0., 5., 1.), 0., Vector3::new(0., 0., 1.),
            Some((Vector3::new(0., 1., 1.), other.radius() + 0.5)), |_| Some(0.)).unwrap();
        assert!(at.y - 2. >= 1. + other.radius() + 0.49);
    }

    #[test]
    fn missing_corner_or_invalid_height_waits() {
        let jet = bounds(14., 12., 8., 3.);
        let here = Vector3::new(0., 0., 1.);
        for missing in [None, Some(f32::NAN)] {
            assert!(jet.initial(here, 0., here, None, |p| if p.x > 10. { missing } else { Some(0.) }).is_none());
        }
    }
}
