use super::surface_tests::{tank, water};
use super::tests::{MEMORY, sphere};
use super::*;

/// A tank with water up to zero and a box around its middle.
fn pool() -> FlowGrid {
    let mut grid = tank([4.; 3], 0.125);
    grid.refine(0, [[-0.8, 0.8]; 3]).unwrap();
    grid
}

fn place(place_m: [f64; 3]) -> FlowPose {
    FlowPose {
        place_m,
        ..FlowPose::default()
    }
}

#[test]
fn a_filled_sphere_has_its_mass() {
    let mass = FlowMass::solid(&sphere(), 2.);
    let volume = std::f64::consts::PI / 6.;
    assert!((mass.mass_kg / (2. * volume) - 1.).abs() < 0.03);
    for d in 0..3 {
        assert!(mass.center_m[d].abs() < 1e-3);
        for e in 0..3 {
            let exact = if d == e { 0.1 * mass.mass_kg } else { 0. };
            assert!((mass.inertia_kg_m2[d][e] - exact).abs() < 0.05 * 0.1 * mass.mass_kg);
        }
    }
}

#[test]
fn a_light_sphere_rises_with_the_mass_of_the_water_around_it() {
    // Half of its volume of water moves along with a sphere. A body that is
    // much lighter than that needs its speed in the equation of the pressure.
    for density in [20., 500., 3000.] {
        let mesh = sphere();
        let mut flow = VoxelFlow::with_moving(&pool(), &[], &[&mesh], water(1.5), MEMORY).unwrap();
        flow.set_pose(0, place([0.01, 0.02, 0.03])).unwrap();
        flow.release(0, FlowMass::solid(&mesh, density)).unwrap();
        while flow.time_s() < 0.03 {
            flow.step(0.003).unwrap();
        }
        let gain = flow.motion(0).unwrap().velocity_m_s[2] / flow.time_s();
        let exact = 9.81 * (1000. - density) / (density + 500.);
        assert!((gain / exact - 1.).abs() < 0.05, "{gain} for {exact}");
    }
}

#[test]
fn a_sphere_of_half_the_density_floats_half_way() {
    let mesh = sphere();
    let mut flow = VoxelFlow::with_moving(&pool(), &[], &[&mesh], water(0.), MEMORY).unwrap();
    flow.set_pose(0, place([0.01, 0.02, 0.05])).unwrap();
    flow.release(0, FlowMass::solid(&mesh, 500.)).unwrap();
    let (mut sum, mut time) = (0., 0.);
    while flow.time_s() < 4. {
        let step = flow.step(0.02).unwrap();
        if flow.time_s() > 2. {
            let z = flow.pose(0).unwrap().place_m[2];
            sum += step.dt_s * z;
            time += step.dt_s;
        }
    }
    assert!((sum / time).abs() < 0.02, "{}", sum / time);
}
