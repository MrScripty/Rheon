use super::*;
use crate::cut_cell::fragments::{FragmentLayout, FragmentOwner};
use crate::solid_mask::OccupiedSolid;
use crate::voxel_material::RigidWallVelocity;
use crate::voxel_material::{Inflow, MaterialPair, OpenFace, PressureBackend, coordinate};
use crate::{Axis, CollisionMesh, GridGeometry, MeshPolicy};
use std::f64::consts::{FRAC_PI_4, TAU};

mod admission;
mod birth;
mod controls;
mod wall;

const DT: f64 = 1. / 240.;
const H: f64 = 1. / 60.;
const LIMIT: usize = 64 << 20;
const SETTINGS: PressureSettings = PressureSettings {
    relative_residual: 1e-12,
    absolute_residual: 1e-14,
    divergence_limit: 1e-7,
    max_iterations: 1600,
};
const STILL: RigidWallVelocity = RigidWallVelocity {
    translation_m_s: [0.; 3],
    angular_velocity_rad_s: [0.; 3],
    pivot_m: [0.4, 0., 0.4],
};
fn angle(k: usize) -> f64 {
    FRAC_PI_4 * (1. - (k as f64 * DT * TAU).cos())
}

// The live blade crosses a voxel near its outer tip. In pose 20 the tip
// cuts two distinct wet regions in each of seven vertically adjacent rows.
fn blade(k: usize) -> CutCellGeometry {
    let grid = GridGeometry::at_cell_density([18, 12, 10], 60, [0.4, 0., 20. * H]).unwrap();
    blade_on(&grid, k)
}

fn blade_on(grid: &GridGeometry, k: usize) -> CutCellGeometry {
    blade_at(grid, angle(k))
}

fn blade_at(grid: &GridGeometry, radians: f64) -> CutCellGeometry {
    let (s, c) = radians.sin_cos();
    let xyz = (0usize..8)
        .map(|i| {
            let r = [0.04, 0.24][i & 1];
            let a = [-0.025, 0.025][(i >> 2) & 1];
            [
                0.4 + c * r - s * a,
                [0.02, 0.16][(i >> 1) & 1],
                0.4 + s * r + c * a,
            ]
        })
        .collect();
    let mesh = CollisionMesh::new(
        xyz,
        vec![
            [0, 4, 6],
            [0, 6, 2],
            [1, 3, 7],
            [1, 7, 5],
            [0, 1, 5],
            [0, 5, 4],
            [2, 6, 7],
            [2, 7, 3],
            [0, 2, 3],
            [0, 3, 1],
            [4, 5, 7],
            [4, 7, 6],
        ],
        MeshPolicy::ConvexSolid,
    )
    .unwrap();
    CutCellGeometry::from_fragmented_prism(grid, &mesh, LIMIT).unwrap()
}

fn state(cut: &CutCellGeometry) -> State {
    let grid = cut.geometry();
    let f: Vec<_> = (0..grid.cell_len())
        .map(|i| (0.095 / H - coordinate(grid, i)[1] as f64).clamp(0., 1.))
        .collect();
    State::new_with_solid(
        grid.clone(),
        MaterialPair::water_air(),
        &f,
        [false; 3],
        Some(OccupiedSolid::Cut(cut.clone())),
        LIMIT,
    )
    .unwrap()
}

// The blade geometry has exactly two slots. Other entries are inactive.
fn blade_values(pair: [f64; 2]) -> Parts {
    let mut values = [0.; MAX_PARTS];
    values[..pair.len()].copy_from_slice(&pair);
    values
}

fn input<'a>(
    a: &'a FragmentGeometry,
    b: &'a FragmentGeometry,
    fractions: &'a [Parts],
    speed: &'a [f64],
) -> FragmentInput<'a> {
    FragmentInput {
        old: a,
        next: b,
        fractions,
        velocity_m_s: speed,
        homogeneous: true,
        moving_frame: false,
        scratch_limit: LIMIT,
    }
}

fn row(geo: &FragmentGeometry, p: FragmentOwner) -> Option<usize> {
    geo.cells().iter().position(|r| r.cell == p.cell)
}

fn outgoing(geo: &FragmentGeometry, flows: &[FragmentFlow], owner: FragmentOwner) -> f64 {
    let (faces, links) = flows.split_at(geo.faces().len());
    let mut net = 0.;
    for (panel, flow) in geo.faces().iter().zip(faces) {
        if panel.low == owner {
            net += flow.rate_m3_s;
        }
        if panel.high == owner {
            net -= flow.rate_m3_s;
        }
    }
    for (panel, flow) in geo.links().iter().zip(links) {
        if panel.cell == owner.cell {
            if panel.parts[0] == owner.part {
                net += flow.rate_m3_s;
            }
            if panel.parts[1] == owner.part {
                net -= flow.rate_m3_s;
            }
        }
    }
    net
}

// Manufacture the entire gradient, including two different pressures
// and densities at one MAC index. A single velocity there cannot pass.
fn gradient(pose: usize, backend: PressureBackend) {
    let a = blade(19);
    let b = blade(20);
    let layout = FragmentLayout::new(&[&a, &b], LIMIT).unwrap();
    let cut = if pose == 19 { &a } else { &b };
    let geo = layout.at(cut, LIMIT).unwrap();
    assert_eq!(geo.cells().len(), 7);
    assert_eq!(geo.links().iter().any(|s| s.area_m2 > 0.), pose == 19);
    assert!(geo.cells().iter().all(|r| r.parts == 2));
    let composition = blade_values(if pose == 20 { [1., 0.] } else { [0.97, 0.03] });
    verify_gradient(cut, &geo, backend, composition);
}

fn verify_gradient(
    cut: &CutCellGeometry,
    geo: &FragmentGeometry,
    backend: PressureBackend,
    composition: Parts,
) {
    let mut st = state(cut);
    let [left, right] = [-0.23, 0.37];
    st.open.0[0] = [left, right].map(|pressure_pa| {
        Some(OpenFace::Pressure {
            pressure_pa,
            inflow: Inflow {
                liquid_fraction: 0.,
                temperature_kelvin: 293.15,
            },
        })
    });
    let grid = cut.geometry();
    let jumps = [-0.68, 0.83, 0.61, -0.19];
    let fractions = vec![composition; geo.cells().len()];
    for region in geo.cells() {
        let mass: f64 = region
            .volume_m3
            .iter()
            .zip(composition)
            .map(|(v, f)| v * f)
            .sum();
        st.liquid_fraction[region.cell] = mass / region.volume_m3.iter().sum::<f64>();
    }
    let material = st.materials();
    let pressure = |i: usize| 0.003 * (i % 47) as f64 - 0.05;
    let value = |p: FragmentOwner| {
        let f = if let Some(i) = row(geo, p) {
            fractions[i][p.part]
        } else {
            st.liquid_fraction[p.cell]
        };
        let jump = if row(geo, p).is_some() {
            jumps[p.part]
        } else {
            0.
        };
        (pressure(p.cell) + jump, material.density(f))
    };
    let expected = |lo: FragmentOwner, hi: FragmentOwner, h: f64| {
        let (p, rho) = value(lo);
        let (q, sigma) = value(hi);
        DT * (q - p) / (h * 0.5 * (rho + sigma))
    };
    let mut speed = vec![0.; geo.faces().len() + geo.links().len()];
    for (f, v) in geo.faces().iter().zip(&mut speed) {
        if f.area_m2 > 0. {
            *v = expected(f.low, f.high, H);
        }
    }
    for (f, v) in geo.links().iter().zip(&mut speed[geo.faces().len()..]) {
        if f.area_m2 > 0. {
            let [lo, hi] = f.parts.map(|part| FragmentOwner { cell: f.cell, part });
            *v = expected(lo, hi, f.distance_m);
        }
    }
    for axis in Axis::ALL {
        let d = axis.index();
        let [nx, ny, _] = grid.face_counts(axis);
        for (f, &area) in cut.open_areas(axis).iter().enumerate() {
            if area == 0. {
                continue;
            }
            let mut p = [f % nx, f / nx % ny, f / nx / ny];
            let n = p[d];
            if n == 0 || n == grid.counts()[d] {
                if d == 0 {
                    p[d] = n.saturating_sub(1);
                    let i = grid.cell_unchecked(p);
                    let jump = if n == 0 {
                        pressure(i) - left
                    } else {
                        right - pressure(i)
                    };
                    st.velocity[d][f] = 2. * DT * jump / (H * st.density(i).unwrap());
                }
            } else {
                let hi = grid.cell_unchecked(p);
                p[d] -= 1;
                let lo = grid.cell_unchecked(p);
                let rho = 0.5 * (st.density(lo).unwrap() + st.density(hi).unwrap());
                st.velocity[d][f] = DT * (pressure(hi) - pressure(lo)) / (H * rho);
            }
        }
    }
    let mut data = input(geo, geo, &fractions, &speed);
    data.homogeneous = false;
    let mut workspace = MaterialProjectionWorkspace::new_with_backend(&st, LIMIT, backend).unwrap();
    let result = workspace
        .project_fragment_wall(&st, data, Walls(&[STILL]), DT, SETTINGS, || false)
        .unwrap();
    let peak = result
        .patches
        .iter()
        .map(|f| f.velocity_m_s.abs())
        .fold(0., f64::max);
    eprintln!(
        "{backend:?} max patch speed {peak:e}, {:?}",
        result.base.report
    );
    assert!(peak < 1e-8);
    assert!(
        result
            .base
            .velocity
            .iter()
            .flatten()
            .all(|u| u.abs() < 1e-8)
    );
    for (i, r) in geo.cells().iter().enumerate() {
        let mut average = 0.;
        for (part, &jump) in jumps.iter().enumerate().take(r.parts) {
            if r.volume_m3[part] == 0. {
                continue;
            }
            let p = pressure(r.cell) + jump;
            assert!((result.pressure[i][part] - p).abs() < 1e-7);
            average += p * r.volume_m3[part];
        }
        assert!(
            (result.base.pressure[r.cell] - average / r.volume_m3.iter().sum::<f64>()).abs() < 1e-7
        );
    }
}

#[test]
#[ignore = "requires the cuda feature and a CUDA device"]
fn cuda_split_pressure_resolves_both_fluid_potentials() {
    for pose in [19, 20] {
        gradient(pose, PressureBackend::CudaMultigrid);
    }
}

#[test]
fn split_pressure_resolves_both_fluid_potentials_and_the_open_partition_link() {
    for backend in [PressureBackend::Cpu, PressureBackend::Multigrid] {
        gradient(20, backend);
        gradient(19, backend);
    }
}

#[test]
fn blade_sweeps_in_and_out_of_a_split_without_unaccounted_exchange() {
    for (from, to) in [(19, 20), (20, 19), (26, 27)] {
        let start = blade(from);
        let end = blade(to);
        let layout = FragmentLayout::new(&[&start, &end], LIMIT).unwrap();
        let a = layout.at(&start, LIMIT).unwrap();
        let b = layout.at(&end, LIMIT).unwrap();
        let st = state(&start);
        let mut wall = STILL;
        wall.angular_velocity_rad_s[1] = (angle(from) - angle(to)) / DT;
        let fractions: Vec<_> = a
            .cells()
            .iter()
            .map(|r| blade_values([st.liquid_fraction[r.cell]; 2]))
            .collect();
        let speed = vec![0.; a.faces().len() + a.links().len()];
        let data = input(&a, &b, &fractions, &speed);
        let mut ws =
            MaterialProjectionWorkspace::new_with_backend(&st, LIMIT, PressureBackend::Multigrid)
                .unwrap();
        let out = ws
            .project_fragment_sweep(&st, &end, data, Walls(&[wall]), (DT, SETTINGS), || false)
            .unwrap();
        let mut error = 0f64;
        for (i, (old, new)) in a.cells().iter().zip(b.cells()).enumerate() {
            for part in 0..old.parts {
                let owner = FragmentOwner {
                    cell: old.cell,
                    part,
                };
                let net = outgoing(&a, &out.patches, owner);
                let link = &out.patches[a.faces().len() + i];
                if a.links()[i].area_m2 == 0. && b.links()[i].area_m2 == 0. {
                    assert_eq!(link.rate_m3_s, 0.);
                }
                let change = old.volume_m3[part] - new.volume_m3[part];
                error = error.max((change - net * DT).abs());
            }
        }
        eprintln!(
            "{from} to {to}, max fragment discrepancy {error:e} m³, {:?}",
            out.base.report
        );
        assert!(
            error < 1e-14 && out.base.report.actual_divergence_max <= SETTINGS.divergence_limit
        );
        assert!(out.pressure.iter().any(|[a, b, ..]| (a - b).abs() > 1e-4));
    }
}
