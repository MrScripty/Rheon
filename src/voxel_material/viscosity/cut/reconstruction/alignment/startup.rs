//! Impulsive startup in the wall frame (Stokes' first problem).
//! A half-space initially moving at U acquires a no-slip condition at
//! t=0. Impulse is finite even though the initial traction is singular.
use super::{
    AREA, Axis, LIMIT, MU, MaterialViscosityWorkspace, PI, RHO, VoxelMaterialState, central_square,
    empty_plate,
};

const U: f64 = 1.;
const END: f64 = 0.0125;

// Impose tangential translation symmetry before each explicit update.
// Only the central column is carried forward. This keeps the side and
// bottom patches of the finite solid out of the half-space experiment.
fn impose_profile(state: &mut VoxelMaterialState, profile: &[f64]) {
    let grid = &state.grid;
    let [nx, ny, nz] = grid.face_counts(Axis::X);
    state.velocity[1].fill(0.);
    state.velocity[2].fill(0.);
    for z in 0..nz {
        for (layer, &speed) in profile.iter().enumerate() {
            for x in 0..nx {
                let p = [x, ny / 2 + layer, z];
                if state.face_active(Axis::X, p) {
                    state.velocity[0][grid.face_unchecked(Axis::X, p)] = speed;
                }
            }
        }
    }
    state
        .periodic
        .copy_seam(grid, Axis::X, &mut state.velocity[0]);
}

fn traction(state: &VoxelMaterialState) -> f64 {
    let mut total = 0.;
    let mut area = 0.;
    for item in state.cut_wall_shear_pa() {
        let (wall, stress) = item.unwrap();
        if central_square(wall.centroid_m) {
            let a = wall.area_vector_m2[1];
            area += a;
            total += stress[0] * a;
        }
    }
    assert!((area - AREA).abs() < 1e-13);
    total / AREA
}

fn evolve(n: usize, shift: f64, planar: bool, steps: usize) -> [f64; 2] {
    let mut state = empty_plate(n, shift);
    state.planar_wall_traction = planar;
    let grid = state.geometry().clone();
    let mut ws = MaterialViscosityWorkspace::new(&grid, LIMIT).unwrap();
    let mut profile = vec![U; n / 2];
    let mut impulse = 0.;
    let dt = END / steps as f64;
    for _ in 0..steps {
        impose_profile(&mut state, &profile);
        let shear = traction(&state);
        impulse += dt * shear;
        let report = ws.apply(&mut state, dt, || false).unwrap();
        assert!(report.work_error <= report.work_budget);
        let mut lost = 0.;
        let mut energy = 0.;
        for (layer, speed) in profile.iter_mut().enumerate() {
            let p = [8, n / 2 + layer, 8];
            let after = state.velocity[0][grid.face_unchecked(Axis::X, p)];
            // Per unit area, derived from the prescribed plane translation.
            let mass = RHO * if layer == 0 { 1. - shift } else { 1. } / n as f64;
            lost += mass * (*speed - after);
            energy += mass * (after * after - *speed * *speed);
            *speed = after;
        }
        assert!(energy < 0. && (lost - dt * shear).abs() < 1e-13);
    }
    impose_profile(&mut state, &profile);
    // u(s,t) = U erf(s / (2 sqrt(nu t))). Integrate its wall
    // derivative analytically, including the first instant.
    let exact = MU * U / (PI * MU / RHO * END).sqrt();
    let impulse_error = impulse / (2. * END * exact) - 1.;
    let endpoint_error = traction(&state) / exact - 1.;
    eprintln!(
        "STARTUP n={n} shift={shift} planar={planar} steps={steps} impulse={impulse_error:.8e} shear={endpoint_error:.8e}"
    );
    [impulse_error, endpoint_error]
}

fn sweep(n: usize, steps: usize, limits: [[f64; 2]; 2]) {
    // Bound both observables independently. A large overshoot at the
    // endpoint can coexist with an underestimated accumulated impulse.
    for (planar, [impulse_limit, shear_limit]) in [false, true].into_iter().zip(limits) {
        for shift in [0., 1. / 64., 0.5, 7. / 8.] {
            let [impulse, shear] = evolve(n, shift, planar, steps);
            assert!(
                impulse.abs() < impulse_limit && shear.abs() < shear_limit,
                "n={n} shift={shift} planar={planar} errors=({impulse}, {shear})"
            );
        }
    }
}

#[test]
fn impulsive_plate_column_balance() {
    sweep(16, 4, [[0.90, 0.80], [0.63, 0.30]]);
}

#[test]
#[ignore = "extended transient shear and impulse comparison"]
fn impulsive_plate_grid_sensitivity() {
    sweep(32, 4, [[0.80, 0.62], [0.33, 0.42]]);
    sweep(64, 12, [[0.63, 0.33], [0.16, 0.09]]);
    sweep(128, 48, [[0.38, 0.13], [0.05, 0.07]]);
}

mod ramp;
