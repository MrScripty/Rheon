use super::*;
use crate::voxel_material::viscosity::cut::reconstruction::alignment::empty_plate;
use std::collections::BTreeMap;

const LIMIT: usize = 32 << 20;

// Evaluate the fine transverse strain energy directly. Primary velocities
// are zero. A normal face contributes once to the mass norm, regardless of
// how many columns use it or which tangential derivative they represent.
fn quotient(
    s: &State,
    strips: &mut WallStrips,
    resolution: Resolution,
    field: impl Fn(usize, [usize; 3]) -> f64,
) -> f64 {
    let grid = s.geometry();
    let h = grid.spacing();
    let volumes = s.cut_cell_geometry().unwrap().fluid_volumes();
    let fluid = s.materials().liquid();
    let mut samples = BTreeMap::new();
    let mut norm = 0.;
    let mut power = 0.;
    for line in &strips.layout.lines {
        let n = line.n;
        let [nx, ny, _] = grid.face_counts(Axis::ALL[n]);
        let mut slopes = [0.; 4];
        for (j, pair) in line.normal.iter().enumerate() {
            let [left, right] = pair.map(|i| {
                let (speed, uses) = samples.entry((n, i)).or_insert_with(|| {
                    let high = [i % nx, i / nx % ny, i / (nx * ny)];
                    let mut low = high;
                    low[n] -= 1;
                    let [a, b] = [low, high].map(|p| volumes[grid.cell_index(p).unwrap()]);
                    let v = field(n, high);
                    norm += 0.5 * fluid.density() * (a + b) * v * v;
                    (v, [0; 3])
                });
                uses[line.t] += 1;
                *speed
            });
            slopes[j + 1] = (right - left) / h[line.t];
        }
        let area = grid.cell_volume() / h[n];
        strips
            .scratch
            .reset(resolution.parents(line, h, fluid.density()).unwrap())
            .unwrap();
        for layer in &strips.scratch.layers {
            let gradient: f64 = layer
                .transverse
                .iter()
                .zip(slopes)
                .map(|(w, v)| w * v)
                .sum();
            power += fluid.viscosity() * area * layer.distance * gradient.powi(2);
        }
    }
    let inside = grid
        .face_index(Axis::Y, [8, grid.counts()[1] / 2 + 1, 8])
        .unwrap();
    assert_eq!(samples[&(1, inside)].1, [2, 0, 2]);
    assert!(power > 0. && norm > 0.);
    power / norm
}

#[test]
fn transverse_bound_covers_shared_faces_on_aligned_and_cut_plates() {
    for (ny, offset, split, depth_m) in [
        (16, 0., 1, None),
        (16, 0.375, 8, None),
        (32, 0.5, 4, None),
        (32, 63. / 64., 32, None),
        (16, 0.375, 8, Some(0.013)),
        (32, 0.5, 4, Some(0.022)),
        (32, 63. / 64., 32, Some(0.06275)),
    ] {
        let s = empty_plate(ny, offset);
        let resolution = Resolution {
            tapered: false,
            split,
            depth_m,
            minimum: 1,
        };
        let (mut strips, _, _, _) = WallStrips::build(&s, false, resolution, LIMIT).unwrap();
        let mut ws = Workspace::new(s.geometry(), LIMIT).unwrap();
        let bound = strips.transverse_bound(&s, &mut ws).unwrap();
        // Reusing the workspace must not count shared samples twice.
        assert_eq!(strips.transverse_bound(&s, &mut ws).unwrap(), bound);
        let alternating = quotient(&s, &mut strips, resolution, |n, [x, y, z]| {
            if n != 1 || y <= ny / 2 {
                0.
            } else if (x + z) % 2 == 0 {
                1.
            } else {
                -1.
            }
        });
        let wave = quotient(&s, &mut strips, resolution, |n, [x, y, z]| {
            (0.71 * (x + 2 * y + 3 * z + n) as f64).sin()
        });
        assert!(
            alternating <= bound && wave <= bound,
            "ny={ny} offset={offset} split={split} bound={bound} alternating={alternating} wave={wave}"
        );
        if split == 1 {
            // Each interface on the upper plate has 36 moving normal
            // velocities and 60 edges with a jump of two. This quotient
            // exceeds a bound that drops even one of four incident edges.
            let exact = (60. * 4. / 36.) * (0.02 / 2.) * 16_f64.powi(2);
            assert!((alternating / exact - 1.).abs() < 1e-12);
            assert!((alternating / bound - 5. / 6.).abs() < 1e-12);
        }
    }
}

#[test]
fn excessive_transverse_timestep_is_rejected_before_velocity_updates() {
    let mut start = empty_plate(16, 0.375);
    let mut trial = empty_plate(16, 0.375);
    let (mut strips, accepted, candidate, _) = WallStrips::new(&start, false, 8, LIMIT).unwrap();
    start.strips = Some(accepted);
    trial.strips = Some(candidate);
    trial.planar_wall_traction = true;
    let mut ws = Workspace::new(start.geometry(), LIMIT).unwrap();
    let bound = strips.transverse_bound(&trial, &mut ws).unwrap();
    let face = trial.geometry().face_index(Axis::Y, [8, 9, 8]).unwrap();
    trial.velocity[1][face] = 1.;
    let before = trial.velocity.clone();
    // The combined step may be stricter because of its explicit bulk rows.
    assert!(matches!(
        strips.apply(&mut ws, &start, &mut trial, 1.25/bound, || false, |_,_,_,_|{}),
        Err(Error::ViscousStability { number }) if number > 1.
    ));
    assert_eq!(trial.velocity, before);
}

#[test]
fn subnormal_impulse_can_still_do_representable_reset_work() {
    for du in [-1e-306, 1e-306] {
        let mut energy = Energy::default();
        assert_eq!(energy.translate(1e-3, 1e6, du).unwrap(), 1e6);
        assert_eq!(energy.reset, 1e3 * du);
        assert_eq!(energy.scale, energy.reset.abs());
        assert_eq!(energy.work.tiny, 0.);
    }
}
