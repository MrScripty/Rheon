use super::*;

fn column() -> Strip<4> {
    Strip::new(
        &Column {
            origin: [0; 3],
            faces: [0, 1, 2, 3],
            mass_kg: [0.125, 1., 1., 1.],
            wet: 0.125,
            patches: Default::default(),
        },
        1.,
        1.,
        0.1,
        8,
    )
}

const OLD: [f64; 4] = [0.1, -0.2, 0.4, 0.3];
const DT: f64 = 0.01;

#[test]
fn zero_source_preserves_column_and_all_diagnostics_bit_for_bit() {
    let (mut one, mut two) = (column(), column());
    let a = one.radau(OLD, CROSS, DT).unwrap();
    let b = two
        .radau_forced(OLD, CROSS, DT, [[0.; 4], [-0.; 4]])
        .unwrap();
    assert_eq!(a.means.map(f64::to_bits), b.means.map(f64::to_bits));
    assert_eq!(
        a.transverse.map(f64::to_bits),
        b.transverse.map(f64::to_bits)
    );
    for (x, y) in [
        (a.impulse, b.impulse),
        (a.dissipation, b.dissipation),
        (a.damping, b.damping),
        (a.work.tiny, b.work.tiny),
    ] {
        assert_eq!(x.to_bits(), y.to_bits());
    }
    assert_eq!((b.source_work, b.source_scale), (0., 0.));
    for (x, y) in one.layers.iter().zip(two.layers) {
        assert_eq!(x.deviation.to_bits(), y.deviation.to_bits());
    }
}

#[test]
fn zero_net_body_impulse_still_changes_profile_and_wall_reaction_linearly() {
    // Every parent has zero integrated acceleration. The internal
    // velocity during the interval is nonzero and drives the wall.
    let increments = [[1., -0.5, 0.25, 0.], [-3., 1.5, -0.75, 0.]];
    let a = column().radau(OLD, CROSS, DT).unwrap();
    let b = column()
        .radau_forced([0.; 4], [0.; 4], DT, increments)
        .unwrap();
    let c = column().radau_forced(OLD, CROSS, DT, increments).unwrap();
    assert!(b.impulse.abs() > 1e-6 && b.source_work > 0.);
    assert!(b.source_scale >= b.source_work);
    close(b.impulse + dot(b.means, [0.125, 1., 1., 1.]), 0.);
    close(a.impulse + b.impulse, c.impulse);
    for i in 0..4 {
        close(a.means[i] + b.means[i], c.means[i]);
        close(a.transverse[i] + b.transverse[i], c.transverse[i]);
    }
}

#[test]
fn nonfinite_stage_increments_are_rejected_before_changing_the_column() {
    let mut strip = column();
    for stage in 0..2 {
        for bad in [f64::NEG_INFINITY, f64::INFINITY, f64::NAN] {
            let mut increments = [[0.; 4]; 2];
            increments[stage][3] = bad;
            assert!(matches!(
                strip.radau_forced(OLD, CROSS, DT, increments),
                Err(Error::ArithmeticFailure)
            ));
            assert!(
                strip
                    .layers
                    .iter()
                    .all(|l| l.speed == 0. && l.deviation == 0.)
            );
        }
    }
}

#[test]
fn tiny_source_work_is_bounded_without_losing_the_linear_response() {
    let run = |scale| {
        column()
            .radau_forced([0.; 4], [0.; 4], DT, [[scale; 4]; 2])
            .unwrap()
    };
    let regular = run(1.);
    let scale = 2_f64.powi(-515);
    let tiny = run(scale);
    let exact = regular.source_work * scale * scale;
    assert!(exact.is_subnormal() && exact > 0.);
    assert_eq!(tiny.source_work, 0.);
    assert!(tiny.work.tiny.is_normal() && tiny.work.tiny >= exact);
    assert_eq!(tiny.impulse / scale, regular.impulse);
    assert_eq!(tiny.means.map(|u| u / scale), regular.means);
}

#[test]
fn small_source_at_large_velocity_retains_representable_work() {
    let run = |du| {
        column()
            .radau_forced([1e6; 4], [0.; 4], DT, [[du; 4]; 2])
            .unwrap()
    };
    let scale = f64::MIN_POSITIVE;
    let tiny = run(scale);
    let regular = run(1e-8);
    // Both sources are negligible relative to the prescribed initial velocity.
    assert!(tiny.source_work.is_normal());
    close(tiny.source_work / scale, regular.source_work / 1e-8);
}
