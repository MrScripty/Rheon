//! A square pipe and its water slug translate together in open coflow.
//! The trailing end uncovers a passage around the lip, but the velocity
//! relative to the pipe is zero. Water cannot enter the exterior stream.
use super::*;

fn square_pipe() -> CollisionMesh {
    let mut vertices = Vec::new();
    for r in [2., 1.5] {
        for x in [2., 8.] {
            for [y, z] in [[-r, -r], [r, -r], [r, r], [-r, r]] {
                vertices.push([x * H, (5. + y) * H, (5.125 + z) * H]);
            }
        }
    }
    let mut triangles = Vec::new();
    let mut quad = |a, b, c, d| triangles.extend([[a, b, c], [a, c, d]]);
    for i in 0..4 {
        let j = (i + 1) % 4;
        quad(i, j, j + 4, i + 4);
        quad(i + 8, i + 12, j + 12, j + 8);
        quad(i, i + 8, j + 8, j);
        quad(i + 4, j + 4, j + 12, i + 12);
    }
    CollisionMesh::new(vertices, triangles, MeshPolicy::TwoSidedSurface).unwrap()
}

// The exact water volume in a voxel is its overlap with the translating
// rectangular slug. Include both lips, even when the two streams share
// an opening there and the cell has no persistent fragments.
fn slug_error(tank: &MovingCutTank, shift: f64, gas: bool) -> f64 {
    let state = tank.state();
    let cut = state.cut_cell_geometry().unwrap();
    let overlap =
        |i: usize, lo: f64, hi: f64| ((i as f64 + 1.).min(hi) - (i as f64).max(lo)).max(0.);
    state
        .liquid_fraction()
        .iter()
        .zip(cut.fluid_volumes())
        .enumerate()
        .map(|(i, (&f, &v))| {
            let exact = overlap(i % 10, 2. + shift, 8. + shift)
                * overlap(i / 10 % 10, 3.5, 6.5)
                * overlap(i / 100, 3.625, 6.625);
            let amount = if gas { 1. - f } else { f };
            (amount * v / H.powi(3) - exact).abs()
        })
        .sum()
}

fn translate(sign: f64, gas: bool, steps: i32) {
    let phase = |f: f64| if gas { 1. - f } else { f };
    let grid = GridGeometry::new([10; 3], [H; 3], [0.; 3]).unwrap();
    let mut physics = Physics::default();
    let inflow = Inflow {
        liquid_fraction: phase(0.),
        temperature_kelvin: 293.15,
    };
    physics.open_boundaries.0[0] = [Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow,
    }); 2];
    if gas {
        physics.open_boundaries.0[0][usize::from(sign < 0.)] = Some(OpenFace::VelocityInlet {
            speed_m_s: H,
            inflow,
        });
    }
    // The bore spans [3.5,6.5] × [3.625,6.625] in YZ. Its only
    // shared voxels with the exterior lie in the z=3 layer.
    let mut water = [phase(0.); 1000];
    for z in 4..7 {
        for y in 3..7 {
            for x in 2..8 {
                water[grid.cell_index([x, y, z]).unwrap()] = phase(1.);
            }
        }
    }
    let voxel = grid.cell_volume();
    let mut tank = MovingCutTank::new_with_fragmented_shell(
        grid,
        MaterialPair::water_air(),
        &water,
        config(),
        physics,
        PressureBackend::Cpu,
        &square_pipe(),
    )
    .unwrap();
    tank.initialize_fragment_fractions(|p| phase(f64::from(p.centroid_m[2] > 3.625 * H)))
        .unwrap();
    let mut wall = RigidWallVelocity {
        translation_m_s: [sign * H, 0., 0.],
        ..REST
    };
    let flow = |axis| if axis == Axis::X { sign * H } else { 0. };
    tank.initialize_velocity(wall, |axis, _| flow(axis))
        .unwrap();

    let dt = 1. / f64::from(steps);
    for step in 0..=steps {
        if step > 0 {
            let r = tank.step(dt, wall, |_| false).unwrap();
            wall.pivot_m[0] += sign * H * dt;
            assert!((r.transport.phase_volumes[usize::from(gas)] / voxel - 54.).abs() < 1e-10);
        }
        let shift = sign * dt * f64::from(step);
        let error = slug_error(&tank, shift, gas);
        let full_sections = (2. + shift).ceil() as usize..(8. + shift).floor() as usize;
        let count = full_sections.len() as f64;
        for aperture in tank.fragment_apertures() {
            assert!((aperture.velocity_m_s - flow(aperture.axis)).abs() < 1e-10);
        }
        // Each complete section has four split cells with an exterior
        // strip of height 1/8 below the wall. Count the wet volume too,
        // so a missing partition cannot make the transfer check pass.
        let mut outside = 0.;
        let mut leaked = 0.;
        let mut inner_slug = 0.;
        for p in tank.fragments() {
            if full_sections.contains(&(p.cell % 10)) && p.cell / 100 == 3 {
                let amount = phase(p.liquid_fraction) * p.volume_m3 / voxel;
                if p.centroid_m[2] < 3.125 * H {
                    outside += p.volume_m3 / voxel;
                    leaked += amount;
                } else {
                    inner_slug += amount;
                }
            }
        }
        assert!(
            (outside - 0.5 * count).abs() < 1e-11,
            "exterior strip volume {outside}"
        );
        // The bore is three cells wide and 3/8 high in this layer.
        assert!(
            error < 1e-10 && leaked < 1e-11 && (inner_slug - 1.125 * count).abs() < 1e-11,
            "step {step}, flow {sign}, slug L1 {error:e}, exterior transfer {leaked:e}, inner strip {inner_slug:e} voxels"
        );
    }
}

#[test]
fn opening_the_trailing_pipe_lip_preserves_dry_exterior_flow() {
    translate(1., false, 8);
}

#[test]
fn reversing_pipe_coflow_preserves_dry_exterior_flow() {
    translate(-1., false, 8);
}

#[test]
fn reversing_the_phases_at_a_prescribed_inlet_preserves_the_air_slug() {
    for sign in [1., -1.] {
        translate(sign, true, 16);
    }
}
