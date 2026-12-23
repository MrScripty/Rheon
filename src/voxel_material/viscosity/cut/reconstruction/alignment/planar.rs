//! Prescribed velocity on the plate tests the applied traction before
//! numerical evolution changes the velocity profile.
use super::{
    AREA, LIMIT, MU, MaterialViscosityWorkspace, OFFSETS, Profile, central_square, fixture,
    force_and_loss,
};

fn measure(n: usize, phase: f64, velocity: impl Fn(f64) -> f64) -> [f64; 2] {
    let mut state = fixture(n, phase, velocity);
    state.planar_wall_traction = true;
    let cut = state.cut_cell_geometry().unwrap();
    let mut workspace = MaterialViscosityWorkspace::new(state.geometry(), LIMIT).unwrap();
    let mut area = 0.;
    let mut reaction = 0.;
    for row in state.cut_wall_shear_pa() {
        let (wall, traction) = row.unwrap();
        if central_square(wall.centroid_m) {
            area += wall.area_vector_m2[1];
            reaction += wall.area_vector_m2[1] * traction[0];
            workspace.cut_shear(&state, cut, wall).unwrap();
        }
    }
    assert!((area - AREA).abs() < 1e-13);
    let [force, loss] = force_and_loss(&state, &workspace);
    assert!((force - reaction).abs() < 1e-13);
    [force, loss]
}

// Compute the dissipative layer thickness directly from the translation.
// The first full sample lies f + 1/2 cells from the wall for a wet
// fraction f. Cut centres inside the plate have zero reference speed.
fn thickness(n: usize, phase: f64) -> f64 {
    let h = 1. / n as f64;
    if phase == 0. {
        return 0.5 * h;
    }
    let f = 1. - phase;
    let full = f + 0.5;
    h * (full - 2. * f * full.min(1.).powi(2) / (1. + f))
}

#[test]
fn planar_wall_alignment_linear_shear() {
    // Reverse the flow to distinguish the signed traction from its magnitude.
    let slope = -3.;
    for phase in OFFSETS {
        let [force, power] = measure(32, phase, |s| slope * s.max(0.));
        let exact_force = AREA * MU * slope;
        let exact_power = exact_force * slope * thickness(32, phase);
        assert!(
            (force - exact_force).abs() < 1e-13,
            "phase={phase} force={force}"
        );
        assert!(
            (power - exact_power).abs() < 1e-13,
            "phase={phase} power={power}"
        );
    }
}

#[test]
fn planar_wall_alignment_quadratic_shear() {
    // Curvature changes every sample speed while leaving the wall slope fixed.
    let slope = 4.;
    for phase in OFFSETS {
        let [force, _] = measure(32, phase, |s| slope * s.max(0.) * (1. - 2. * s));
        assert!(
            (force - AREA * MU * slope).abs() < 1e-13,
            "phase={phase} force={force}"
        );
    }
}

#[test]
fn planar_wall_alignment_unsteady_traction() {
    for t in [0.125, 2.] {
        let profile = Profile::at(t);
        let mut previous = [f64::INFINITY; 2];
        for n in [16, 32, 64, 128] {
            let mut worst = [0_f64; 2];
            for phase in OFFSETS {
                let [force, power] = measure(n, phase, |s| profile.velocity(s));
                let shear = force / (AREA * profile.shear()) - 1.;
                let loss = power / (AREA * profile.loss(thickness(n, phase))) - 1.;
                assert!(shear.is_finite() && loss.is_finite());
                eprintln!("PLANAR t={t} n={n} phase={phase} shear={shear:.7e} loss={loss:.7e}");
                worst[0] = worst[0].max(shear.abs());
                worst[1] = worst[1].max(loss.abs());
            }
            eprintln!("PLANAR WORST t={t} n={n} {worst:?}");
            // The wall gradient is second order. The power cross term
            // between the slope and curvature still has a first-order
            // relative error in the blended layer on the finer grids.
            assert!(worst[0] < 0.30 * previous[0]);
            let loss_factor = if n >= 64 { 0.60 } else { 1. };
            assert!(worst[1] < loss_factor * previous[1]);
            previous = worst;
        }
        assert!(previous[0] < 4e-4 && previous[1] < 0.016);
    }
}
