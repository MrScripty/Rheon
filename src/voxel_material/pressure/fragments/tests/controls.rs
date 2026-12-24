//! A short extruded shell surrounds three or four disconnected wet
//! corners. The same control planes continue over the retracting end cap.
use super::*;

const THREE: [[f64; 2]; 7] = [
    [3.875, 4.375],
    [4.375, 3.875],
    [4.625, 3.875],
    [5.125, 4.375],
    [5.125, 5.125],
    [4.375, 5.125],
    [3.875, 4.625],
];
const FOUR: [[f64; 2]; 4] = [[4.5, 3.9], [5.1, 4.5], [4.5, 5.1], [3.9, 4.5]];

fn extrusion(ring: &[[f64; 2]], dz: f64) -> CutCellGeometry {
    shell(ring, 5, dz)
}

fn shell(ring: &[[f64; 2]], tip: u64, dz: f64) -> CutCellGeometry {
    let grid = GridGeometry::at_cell_density([9, 9, tip + 4], 60, [0.; 3]).unwrap();
    let n = ring.len();
    let vertices = [2.31, tip as f64 + 0.875]
        .into_iter()
        .flat_map(|z| ring.iter().map(move |&[x, y]| [x * H, y * H, (z + dz) * H]))
        .collect();
    let mut triangles = Vec::new();
    for i in 0..n {
        let j = (i + 1) % n;
        triangles.extend([[i, j, j + n], [i, j + n, i + n]]);
    }
    for i in 1..n - 1 {
        triangles.extend([[0, i + 1, i], [n, n + i, n + i + 1]]);
    }
    let mesh = CollisionMesh::new(vertices, triangles, MeshPolicy::TwoSidedSurface).unwrap();
    CutCellGeometry::from_fragmented_shell(&grid, &mesh, Default::default(), LIMIT).unwrap()
}

#[test]
fn three_and_four_pressures_are_distinct_even_where_the_cap_links_them() {
    for (n, ring) in [(3, THREE.as_slice()), (4, FOUR.as_slice())] {
        let covered = extrusion(ring, 0.25);
        let uncovered = extrusion(ring, 0.);
        let layout = FragmentLayout::new(&[&covered, &uncovered], LIMIT).unwrap();
        let tip = covered.geometry().cell_unchecked([4, 4, 5]);
        for (cut, linked) in [(&covered, false), (&uncovered, true)] {
            let geo = layout.at(cut, LIMIT).unwrap();
            let controls = geo.cells().iter().find(|r| r.cell == tip).unwrap();
            assert_eq!(controls.parts, n);
            assert!(controls.volume_m3[..n].iter().all(|&v| v > 0.));
            let connections = geo
                .links()
                .iter()
                .filter(|p| p.cell == tip && p.area_m2 > 0.)
                .count();
            if linked {
                assert!(connections >= n - 1);
            } else {
                assert_eq!(connections, 0);
            }
            for backend in [PressureBackend::Cpu, PressureBackend::Multigrid] {
                verify_gradient(cut, &geo, backend, [1., 0., 0.31, 0.79]);
            }
        }
    }
}

#[test]
fn four_pockets_balance_their_individual_fluxes_while_cap_links_open_and_close() {
    let covered = extrusion(&FOUR, 0.25);
    let uncovered = extrusion(&FOUR, 0.);
    let layout = FragmentLayout::new(&[&covered, &uncovered], LIMIT).unwrap();
    let tip = covered.geometry().cell_unchecked([4, 4, 5]);
    for (old, next, dz) in [(&covered, &uncovered, -0.25), (&uncovered, &covered, 0.25)] {
        let a = layout.at(old, LIMIT).unwrap();
        let b = layout.at(next, LIMIT).unwrap();
        let st = state(old);
        let wall = RigidWallVelocity {
            translation_m_s: [0., 0., dz * H / DT],
            ..STILL
        };
        let mut ws = MaterialProjectionWorkspace::new(&st, LIMIT).unwrap();
        let fractions: Vec<_> = a
            .cells()
            .iter()
            .map(|r| [st.liquid_fraction[r.cell]; MAX_PARTS])
            .collect();
        let speed = vec![0.; a.faces().len() + a.links().len()];
        let out = ws
            .project_fragment_sweep(
                &st,
                next,
                input(&a, &b, &fractions, &speed),
                Walls(&[wall]),
                (DT, SETTINGS),
                || false,
            )
            .unwrap();
        let mut tip_flux = 0.;
        for (start, end) in a.cells().iter().zip(b.cells()) {
            for part in 0..start.parts {
                let owner = FragmentOwner {
                    cell: start.cell,
                    part,
                };
                let net = outgoing(&a, &out.patches, owner) * DT;
                let expected = start.volume_m3[part] - end.volume_m3[part];
                let scale = start.volume_m3[part].max(end.volume_m3[part]);
                assert!((net - expected).abs() <= scale * DT * SETTINGS.divergence_limit);
                if owner.cell == tip {
                    tip_flux += net;
                }
            }
        }
        // The diamond covers everything in the voxel except four
        // triangular corners of area (0.4 h)² / 2 each. Half the motion
        // of the cap lies inside this voxel.
        let analytic = 0.5 * dz * H.powi(3) * (1. - 4. * 0.4_f64.powi(2) / 2.);
        assert!((tip_flux - analytic).abs() < 1e-9 * H.powi(3));
    }
}

#[test]
fn swept_openings_remain_charged_while_the_pressure_blocks_are_live() {
    // A short axial motion changes aperture moments but keeps the graph
    // topology fixed. A long stack makes the pressure solve the peak.
    let start = shell(&FOUR, 10, 0.25);
    let end = shell(&FOUR, 10, 0.20);
    let layout = FragmentLayout::new(&[&start, &end], LIMIT).unwrap();
    let a = layout.at(&start, LIMIT).unwrap();
    let b = layout.at(&end, LIMIT).unwrap();
    let wall = RigidWallVelocity {
        translation_m_s: [0., 0., -0.05 * H / DT],
        ..STILL
    };
    let walls = Walls(&[wall]);
    let Some(Openings::Mesh(mesh)) =
        Openings::new(&start, &end, walls, DT, LIMIT, true, &mut || false).unwrap()
    else {
        panic!("expected the triangle sweep")
    };
    let st = state(&start);
    let mut ws = MaterialProjectionWorkspace::new(&st, LIMIT).unwrap();
    let fractions: Vec<_> = a
        .cells()
        .iter()
        .map(|r| [st.liquid_fraction[r.cell]; MAX_PARTS])
        .collect();
    let speed = vec![0.; a.faces().len() + a.links().len()];
    let fixed = admission::wall_scratch(&mut ws, &st, input(&a, &a, &fractions, &speed));
    let peak = fixed + mesh.allocated_bytes();
    assert!(peak > mesh.construction_bytes() && peak > fixed);
    let mut data = input(&a, &b, &fractions, &speed);
    data.scratch_limit = peak - 1;
    assert!(matches!(
        ws.project_fragment_sweep(&st, &end, data, walls, (DT, SETTINGS), || false),
        Err(Error::BufferLimit { required, limit }) if required == peak && limit == peak - 1
    ));
    data.scratch_limit = peak;
    let out = ws
        .project_fragment_sweep(&st, &end, data, walls, (DT, SETTINGS), || false)
        .unwrap();
    let returned = out.pressure.capacity() * size_of::<Parts>()
        + out.patches.capacity() * size_of::<FragmentFlow>();
    assert_eq!(out.allocated_bytes, returned);
}
