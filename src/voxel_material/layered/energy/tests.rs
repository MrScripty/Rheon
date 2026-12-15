//! Manufactured impulses isolate the sign, mass, observation time and
//! pressure reference used by the kinetic ledger. All values are dyadic.
use super::*;
use crate::GridGeometry;
use crate::voxel_material::{SstInflow, faces, layered::TopOpening};

fn mesh() -> Mesh {
    Mesh {
        grid: GridGeometry::new([4, 4, 1], [1., 1., 0.5], [0.; 3]).unwrap(),
        y: vec![0., 0.25, 1., 2., 4.],
        h: vec![0.25, 0.75, 1., 2.],
        nx: 4,
        ny: 4,
        nz: 1,
        dx: 1.,
        dz: 0.5,
        nu: 1e-5,
        rho: 2.,
        free_lid: true,
        developed: false,
        step: None,
        top: Some(TopOpening {
            backflow: SstInflow { k: 0., omega: 1. },
            tangential: None,
        }),
    }
}

const ZERO: StressReport = StressReport {
    wall_force_n: [[0.; 3]; 2],
    free_impulse_ns: [0.; 3],
    wall_loss_j: 0.,
    bulk_loss_j: 0.,
    molecular_bulk_loss_j: 0.,
    end_work_j: 0.,
};

fn closed(b: &KineticBalance) {
    assert_eq!(b.final_j - b.initial_j, b.change_j);
    assert_eq!(b.advection_residual_j, 0.);
    assert_eq!(b.predictor_residual_j, 0.);
    assert_eq!(b.stress_residual_j, 0.);
    assert_eq!(b.projection_residual_j, 0.);
    assert_eq!(b.residual_j, 0.);
}

#[test]
fn opposite_pressure_pulses_on_both_half_cell_outlets() -> Result<(), Error> {
    let m = mesh();
    let mut old = Fields::new(&m.grid)?;
    old.velocity[0].fill(0.5);
    old.p.fill(1.);
    let mut trial = Fields::new(&m.grid)?;
    // Prescribe the velocities on the two discharging boundaries.
    let outlets = |v: &mut Velocity, x, y| {
        for n in 0..4 {
            v[0][m.grid.face_index(Axis::X, [4, n, 0]).unwrap()] = x;
            v[1][m.grid.face_index(Axis::Y, [n, 4, 0]).unwrap()] = y;
        }
    };
    let mut scratch = faces(&m.grid)?;
    let dt = 0.125;
    let mut audit = Audit::new(&m, &old, dt, &mut scratch);
    let v = &mut trial.velocity;
    v[0].fill(0.5);
    outlets(v, 1., 0.25);
    audit.advected(v, &mut || false)?;
    // The pressure drops to zero in 0.5 m at X+, 1 m at Y+. Their
    // respective outlet velocities gain dt and half of dt.
    outlets(v, 1. + dt, 0.25 + 0.5 * dt);
    audit.predicted(v, &mut || false)?;
    audit.horizontal(v, &mut || false)?;
    audit.transverse(v, &mut || false)?;
    audit.stressed(v, &mut || false)?;
    outlets(v, 1., 0.25);
    trial.p.fill(-1.);
    // Each opening has area 2 m². Its half cells weigh 2 and 4 kg.
    let advection = AdvectionReport {
        kinetic_transport_j: 0.5 * (2. * (1. - 0.25) + 4. * 0.25_f64.powi(2)),
        ..Default::default()
    };
    let b = audit.finish(&trial, &advection, &ZERO, 0., 0., &mut || false)?;
    closed(&b);
    assert_eq!(b.initial_j, 0.5 * 14. * 0.5_f64.powi(2));
    assert_eq!(b.predictor_inlet_j, dt);
    assert_eq!(b.predictor_divergence_j, 1.5 * dt);
    assert_eq!(b.predictor_increment_j, 1.5 * dt * dt);
    assert_eq!(b.projection_inlet_j, -dt);
    assert_eq!(b.projection_divergence_j, -1.5 * dt);
    assert_eq!(b.projection_loss_j, b.predictor_increment_j);
    Ok(())
}

#[test]
fn each_component_switches_from_explicit_to_implicit_at_its_own_stage() -> Result<(), Error> {
    let m = mesh();
    let mut old = Fields::new(&m.grid)?;
    let mut trial = Fields::new(&m.grid)?;
    // A full X mass (1 kg), an interior Y dual (1.5 kg) and the sole
    // periodic Z unknown (2 kg, regardless of the duplicate plane).
    let face = [
        m.grid.face_index(Axis::X, [1, 2, 0]).unwrap(),
        m.grid.face_index(Axis::Y, [1, 3, 0]).unwrap(),
        m.grid.face_index(Axis::Z, [1, 3, 0]).unwrap(),
    ];
    let set = |v: &mut Velocity, [tangent, normal]: [f64; 2]| {
        v[0][face[0]] = tangent;
        v[1][face[1]] = normal;
        v[2][face[2]] = tangent;
        m.restore_span(v);
    };
    set(&mut old.velocity, [1., 1.]);
    let mut scratch = faces(&m.grid)?;
    let mut audit = Audit::new(&m, &old, 0.125, &mut scratch);
    let v = &mut trial.velocity;
    set(v, [1.25, 1.25]);
    audit.advected(v, &mut || false)?;
    audit.predicted(v, &mut || false)?;
    set(v, [1.125, 1.25]);
    audit.horizontal(v, &mut || false)?;
    set(v, [0.875, 1.375]);
    audit.transverse(v, &mut || false)?;
    set(v, [0.875, 1.]);
    audit.stressed(v, &mut || false)?;
    let advection = AdvectionReport {
        kinetic_transport_j: 0.5 * 4.5 * (1.25_f64.powi(2) - 1.),
        ..Default::default()
    };
    // Work of each explicit impulse at speed 1, and each implicit
    // impulse at its resulting component speed. Losses enter positively.
    let stress = StressReport {
        bulk_loss_j: 3. * (0.125 + 0.25 * 0.875) + 1.5 * (-0.125 + 0.375),
        ..ZERO
    };
    let b = audit.finish(&trial, &advection, &stress, 0., 0., &mut || false)?;
    closed(&b);
    assert_eq!(b.initial_j, 2.25);
    assert_eq!(
        b.stress_explicit_j,
        -3. * 0.125 * 0.1875 + 1.5 * 0.125 * 0.3125
    );
    assert_eq!(
        b.stress_implicit_loss_j,
        0.5 * (3. * 0.25_f64.powi(2) + 1.5 * 0.375_f64.powi(2))
    );
    Ok(())
}

#[test]
fn unaccounted_correction_is_localized_to_the_stress_stage() -> Result<(), Error> {
    let m = mesh();
    let mut old = Fields::new(&m.grid)?;
    old.velocity[0].fill(0.5);
    let mut scratch = faces(&m.grid)?;
    let mut check = |extra| {
        let mut audit = Audit::new(&m, &old, 0.125, &mut scratch);
        let v = &old.velocity;
        audit.advected(v, &mut || false)?;
        audit.predicted(v, &mut || false)?;
        audit.horizontal(v, &mut || false)?;
        audit.transverse(v, &mut || false)?;
        audit.stressed(v, &mut || false)?;
        // All loss occurs on the fixed half-panel. Its reaction cancels
        // the prescribed work exactly. No free velocity changes.
        let wall = StressReport {
            wall_loss_j: 0.125,
            ..ZERO
        };
        audit.finish(
            &old,
            &AdvectionReport::default(),
            &wall,
            0.125,
            extra,
            &mut || false,
        )
    };
    closed(&check(0.)?);
    let bad = check(-0.25)?;
    assert_eq!(bad.advection_residual_j, 0.);
    assert_eq!(bad.predictor_residual_j, 0.);
    assert_eq!(bad.projection_residual_j, 0.);
    assert_eq!(bad.stress_residual_j, -0.25);
    assert_eq!(bad.residual_j, -0.25);
    Ok(())
}
