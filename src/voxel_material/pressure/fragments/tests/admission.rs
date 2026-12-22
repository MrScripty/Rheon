use super::*;

#[test]
fn averaged_fields_and_another_pose_cannot_stand_in_for_fragment_data() {
    let connected = blade(19);
    let split = blade(20);
    let st = state(&split);
    let mut ws = MaterialProjectionWorkspace::new(&st, LIMIT).unwrap();
    let predictor = st.velocity.each_ref().map(Vec::as_slice);
    assert!(matches!(
        ws.project(&st, predictor, DT, SETTINGS, || false),
        Err(Error::UnsupportedCutCellPhysics)
    ));
    assert!(matches!(
        ws.project_rigid_wall(&st, predictor, STILL, DT, SETTINGS, || false),
        Err(Error::UnsupportedCutCellPhysics)
    ));
    let from = state(&connected);
    assert!(matches!(
        ws.project_sweep(
            &from,
            &split,
            crate::voxel_material::moving::Walls(&[STILL]),
            DT,
            (SETTINGS, LIMIT),
            || false
        ),
        Err(Error::UnsupportedCutCellPhysics)
    ));
    let layout = FragmentLayout::new(&[&connected, &split], LIMIT).unwrap();
    let a = layout.at(&connected, LIMIT).unwrap();
    let b = layout.at(&split, LIMIT).unwrap();
    let fractions = vec![blade_values([0.5; 2]); b.cells().len()];
    let speed = vec![0.; b.faces().len() + b.links().len()];
    // Both geometries have identical sizes, axes, region and face indices.
    let data = input(&a, &b, &fractions, &speed);
    assert!(matches!(
        ws.project_fragment_wall(&st, data, Walls(&[STILL]), DT, SETTINGS, || false),
        Err(Error::GeometryMismatch)
    ));
    let data = input(&a, &a, &fractions, &speed);
    assert!(matches!(
        ws.project_fragment_sweep(&from, &split, data, Walls(&[STILL]), (DT, SETTINGS), || {
            false
        }),
        Err(Error::GeometryMismatch)
    ));
    let predictor = from.velocity.each_ref().map(Vec::as_slice);
    assert!(ws.project(&from, predictor, DT, SETTINGS, || false).is_ok());
}

pub(super) fn wall_scratch(
    ws: &mut MaterialProjectionWorkspace,
    st: &State,
    mut data: FragmentInput<'_>,
) -> usize {
    data.scratch_limit = 0;
    // Follow the required capacities until the first successful admission.
    // Even block factorization scratch must be covered before publishing.
    loop {
        match ws.project_fragment_wall(st, data, Walls(&[STILL]), DT, SETTINGS, || false) {
            Err(Error::BufferLimit { required, limit }) => {
                assert_eq!(limit, data.scratch_limit);
                assert!(required > limit && required <= LIMIT);
                data.scratch_limit = required;
            }
            Ok(out) => {
                let bytes = out.pressure.capacity() * size_of::<Parts>()
                    + out.patches.capacity() * size_of::<FragmentFlow>();
                assert_eq!(out.allocated_bytes, bytes);
                assert!(bytes > 0 && bytes < data.scratch_limit);
                return data.scratch_limit;
            }
            Err(err) => panic!("unexpected projection error {err:?}"),
        }
    }
}

#[test]
fn split_pressure_admits_all_scratch_and_returns_only_retained_bytes() {
    let cut = blade(20);
    let layout = FragmentLayout::new(&[&cut], LIMIT).unwrap();
    let geo = layout.at(&cut, LIMIT).unwrap();
    let st = state(&cut);
    let fractions = vec![blade_values([0.5; 2]); geo.cells().len()];
    let speed = vec![0.; geo.faces().len() + geo.links().len()];
    let mut data = input(&geo, &geo, &fractions, &speed);
    let mut ws = MaterialProjectionWorkspace::new(&st, LIMIT).unwrap();
    let retained = ws.allocated_bytes();
    let mut polls = 0;
    assert!(matches!(
        ws.project_fragment_wall(&st, data, Walls(&[STILL]), DT, SETTINGS, || {
            polls += 1;
            polls == 5
        }),
        Err(Error::Cancelled)
    ));
    let truncated = FragmentInput {
        velocity_m_s: &speed[1..],
        ..data
    };
    assert!(matches!(
        ws.project_fragment_wall(&st, truncated, Walls(&[STILL]), DT, SETTINGS, || false),
        Err(Error::LengthMismatch)
    ));
    let mut nonfinite = speed.clone();
    nonfinite[0] = f64::NAN;
    let invalid = FragmentInput {
        velocity_m_s: &nonfinite,
        ..data
    };
    assert!(matches!(
        ws.project_fragment_wall(&st, invalid, Walls(&[STILL]), DT, SETTINGS, || false),
        Err(Error::ArithmeticFailure)
    ));
    let mut invalid = fractions.clone();
    invalid[0][1] = 1.01;
    let invalid = FragmentInput {
        fractions: &invalid,
        ..data
    };
    assert!(matches!(
        ws.project_fragment_wall(&st, invalid, Walls(&[STILL]), DT, SETTINGS, || false),
        Err(Error::InvalidFraction { .. })
    ));
    data.scratch_limit = wall_scratch(&mut ws, &st, data);
    data.scratch_limit -= 1;
    assert!(matches!(
        ws.project_fragment_wall(&st, data, Walls(&[STILL]), DT, SETTINGS, || false),
        Err(Error::BufferLimit { required, limit }) if required == limit + 1
    ));
    assert_eq!(ws.allocated_bytes(), retained);
    assert_eq!(st.generation(), 0);
    assert!(st.velocity.iter().flatten().all(|&x| x == 0.));
}

#[test]
#[ignore = "requires the cuda feature and a CUDA device"]
fn cuda_rejects_split_projection_without_falling_back_to_a_merged_cell() {
    let cut = blade(20);
    let layout = FragmentLayout::new(&[&cut], LIMIT).unwrap();
    let geo = layout.at(&cut, LIMIT).unwrap();
    let st = state(&cut);
    let fractions = vec![blade_values([0.5; 2]); geo.cells().len()];
    let speed = vec![0.; geo.faces().len() + geo.links().len()];
    let data = input(&geo, &geo, &fractions, &speed);
    for backend in [PressureBackend::Cuda, PressureBackend::CudaMultigrid] {
        let mut ws = MaterialProjectionWorkspace::new_with_backend(&st, LIMIT, backend).unwrap();
        assert!(matches!(
            ws.project_fragment_wall(&st, data, Walls(&[STILL]), DT, SETTINGS, || false),
            Err(Error::UnsupportedCutCellPhysics)
        ));
        assert!(matches!(
            ws.project_fragment_sweep(&st, &cut, data, Walls(&[STILL]), (DT, SETTINGS), || false),
            Err(Error::UnsupportedCutCellPhysics)
        ));
    }
}
