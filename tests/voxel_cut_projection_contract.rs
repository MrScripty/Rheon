//! Project fixed face data while translating a rectangular solid. No
//! transport, viscosity, wall estimator or time integration enters the test.
use rheon::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        Inflow, MaterialPair, MaterialProjectionWorkspace, MaterialProperties, OpenBoundaries,
        OpenFace, PressureBackend, ProjectedVelocity, VoxelMaterialConfig, VoxelMaterialPhysics,
        VoxelMaterialSimulation,
    },
};

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const H: [f64; 3] = [0.0625, 0.125, 0.09375];
const DT: f64 = 1. / 64.;
const RHO: f64 = 2.;
const LIMIT: usize = 32 << 20;
const THIN: f64 = 1. / 4096.;
type Cell = [usize; 3];
type Faces = [Vec<f64>; 3];

fn coordinate(i: usize, [nx, ny, _]: Cell) -> Cell {
    [i % nx, i / nx % ny, i / nx / ny]
}

struct Case {
    n: usize,
    gradient: f64,
    // The box spans five grid intervals in each direction.
    low: [f64; 3],
}

impl Case {
    fn pressure(&self, lattice: f64) -> f64 {
        2. + self.gradient * H[self.n] * lattice
    }

    fn geometry(&self, grid: &GridGeometry) -> CutCellGeometry {
        let vertices = (0..8)
            .map(|i| {
                std::array::from_fn(|d| {
                    let x = self.low[d] + if i & (1 << d) == 0 { 0. } else { 5. };
                    grid.origin()[d] + H[d] * x
                })
            })
            .collect();
        let mesh = CollisionMesh::new(
            vertices,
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
        CutCellGeometry::from_convex_mesh(grid, &mesh, LIMIT).unwrap()
    }

    // Exact interval intersections, independent of the triangle clipper.
    fn wet(&self, q: Cell, face: Option<usize>) -> f64 {
        let mut solid = 1.;
        for (d, index) in q.into_iter().enumerate() {
            let x = index as f64;
            let a = self.low[d];
            if face == Some(d) {
                if x < a || x > a + 5. {
                    return 1.;
                }
            } else {
                solid *= ((x + 1.).min(a + 5.) - x.max(a)).max(0.);
            }
        }
        1. - solid
    }

    // A bypass stream and two circulation loops in the opposite cut
    // layers. On each loop the four aperture fluxes have equal magnitude
    // even on an anisotropic mesh. Speeds do not depend on the translation.
    fn solenoidal(&self, d: usize, q: Cell) -> f64 {
        let b = (self.n + 1) % 3;
        if d == self.n {
            return if q[b] < 2 { 0.125 } else { 0. };
        }
        if !matches!(q[self.n], 3 | 8) || q[d] != 5 {
            return 0.;
        }
        let u = if d == b { H[d] } else { -H[d] };
        match q[3 - self.n - d] {
            4 => u,
            5 => -u,
            _ => 0.,
        }
    }

    fn predictor(&self, grid: &GridGeometry) -> Faces {
        std::array::from_fn(|d| {
            let axis = AXES[d];
            (0..grid.face_len(axis))
                .map(|i| {
                    let q = coordinate(i, grid.face_counts(axis));
                    let mut u = self.solenoidal(d, q);
                    if d == self.n && self.wet(q, Some(d)) > 0. {
                        u += DT * self.gradient / RHO;
                    }
                    u
                })
                .collect()
        })
    }

    fn project(&self, grid: &GridGeometry, backend: PressureBackend, star: &Faces) -> [f64; 6] {
        let cut = self.geometry(grid);
        let mut open = OpenBoundaries::default();
        open.0[self.n] = [0., 12.].map(|x| {
            Some(OpenFace::Pressure {
                pressure_pa: self.pressure(x),
                inflow: Inflow {
                    liquid_fraction: 1.,
                    temperature_kelvin: 300.,
                },
            })
        });
        let settings = PressureSettings {
            relative_residual: 2e-13,
            absolute_residual: 1e-14,
            divergence_limit: 1e-8,
            max_iterations: 2000,
        };
        let fluid = MaterialProperties::new(RHO, 0.).unwrap();
        let sim = VoxelMaterialSimulation::new_with_cut_cells(
            grid.clone(),
            MaterialPair::new(fluid, fluid),
            &vec![1.; grid.cell_len()],
            VoxelMaterialConfig {
                gravity: [0.; 3],
                pressure: settings,
                memory_limit: LIMIT,
            },
            VoxelMaterialPhysics {
                open_boundaries: open,
                ..Default::default()
            },
            PressureBackend::Cpu,
            &cut,
        )
        .unwrap();
        let mut workspace =
            MaterialProjectionWorkspace::new_with_backend(sim.state(), LIMIT, backend).unwrap();
        let solved = workspace
            .project(
                sim.state(),
                star.each_ref().map(Vec::as_slice),
                DT,
                settings,
                || false,
            )
            .unwrap();
        let [p, u, row, divergence] = self.check_rows(&cut, star, &solved);
        let [load, momentum] = self.check_wall(&cut, star, &solved);
        assert!(sim.state().pressure().is_none());
        [p, u, row, divergence, load, momentum]
    }

    fn check_rows(
        &self,
        cut: &CutCellGeometry,
        star: &Faces,
        solved: &ProjectedVelocity<'_>,
    ) -> [f64; 4] {
        let grid = cut.geometry();
        let p = solved.pressure();
        let mut wall_area = vec![0.; grid.cell_len()];
        for w in cut.walls() {
            wall_area[w.cell] += w.area_vector_m2[self.n];
        }
        let mut errors = [0_f64; 4];
        for (i, &value) in p.iter().enumerate() {
            let q = coordinate(i, grid.counts());
            let volume = grid.cell_volume() * self.wet(q, None);
            close(cut.fluid_volumes()[i], volume, 1e-14);
            if volume == 0. {
                assert_eq!(value, 0.);
                continue;
            }
            errors[0] = errors[0].max((value - self.pressure(q[self.n] as f64 + 0.5)).abs());
            let (mut rhs, mut lhs, mut boundary, mut flux) = (0., 0., 0., 0.);
            for (d, axis) in AXES.into_iter().enumerate() {
                for (side, sign) in [(0, -1.), (1, 1.)] {
                    let mut f = q;
                    f[d] += side;
                    let k = grid.face_index(axis, f).unwrap();
                    let a = grid.cell_volume() / H[d] * self.wet(f, Some(d));
                    close(cut.open_areas(axis)[k], a, 1e-14);
                    let u = solved.velocity(axis)[k];
                    let external = matches!(f[d], 0 | 12);
                    if a == 0. || (external && d != self.n) {
                        assert_eq!(u, 0.);
                        continue;
                    }
                    let dist = if external { 0.5 * H[d] } else { H[d] };
                    let weight = a / (RHO * dist);
                    let other = if external {
                        let prescribed = self.pressure(f[d] as f64);
                        boundary += weight * prescribed;
                        lhs += weight * value;
                        prescribed
                    } else {
                        let mut neighbour = f;
                        neighbour[d] -= 1 - side;
                        let adjacent = p[grid.cell_index(neighbour).unwrap()];
                        lhs += weight * (value - adjacent);
                        adjacent
                    };
                    rhs -= sign * a * star[d][k] / DT;
                    flux += sign * a * u;
                    let gradient = sign * (other - value) / dist;
                    close(u, star[d][k] - DT * gradient / RHO, 1e-14);
                    errors[1] = errors[1].max((u - self.solenoidal(d, f)).abs());
                }
            }
            close(rhs, -wall_area[i] * self.gradient / RHO, 1e-14);
            errors[2] = errors[2].max((lhs - rhs - boundary).abs());
            errors[3] = errors[3].max((flux / volume).abs());
        }
        for (error, limit) in errors.into_iter().zip([1e-10, 1e-11, 1e-12, 1e-8]) {
            assert!(error < limit, "{error:e} >= {limit:e}");
        }
        errors
    }

    fn check_wall(
        &self,
        cut: &CutCellGeometry,
        star: &Faces,
        solved: &ProjectedVelocity<'_>,
    ) -> [f64; 2] {
        let grid = cut.geometry();
        let n = self.n;
        let p = solved.pressure();
        let mut pressure = [0.; 2];
        let mut area = [0.; 2];
        for wall in cut.walls() {
            let da = wall.area_vector_m2[n];
            if da == 0. {
                continue;
            }
            let side = usize::from(da > 0.);
            let mut q = coordinate(wall.cell, grid.counts());
            let center = grid.cell_position(q).unwrap()[n];
            q[n] = q[n] + 2 * side - 1;
            let gradient = (p[grid.cell_index(q).unwrap()] - p[wall.cell]) / (da.signum() * H[n]);
            let at_wall = p[wall.cell] + gradient * (wall.centroid_m[n] - center);
            pressure[side] += da.abs() * at_wall;
            area[side] += da.abs();
        }
        let panel = grid.cell_volume() / H[n];
        let mut momentum = 0_f64;
        for (side, sign) in [(0, -1.), (1, 1.)] {
            close(area[side], 25. * panel, 1e-13);
            pressure[side] /= area[side];
            close(
                pressure[side],
                self.pressure(self.low[n] + 5. * side as f64),
                1e-9,
            );
            // A central line ends on a blocked normal face. Sum both
            // half-face momenta in every wet cell up to that opening.
            let mut impulse = 0.;
            for i in if side == 0 { 0..4 } else { 8..12 } {
                let mut q = [4; 3];
                q[n] = i;
                let volume = cut.fluid_volumes()[grid.cell_index(q).unwrap()];
                for j in [i, i + 1] {
                    q[n] = j;
                    let f = grid.face_index(AXES[n], q).unwrap();
                    impulse += 0.5 * RHO * volume * (solved.velocity(AXES[n])[f] - star[n][f]);
                }
            }
            let inferred = self.pressure(12. * side as f64) + sign * impulse / (DT * panel);
            let mut q = [4; 3];
            q[n] = 3 + 5 * side;
            let wet = self.wet(q, None);
            let scale = sign * self.gradient * H[n];
            // The blocked endpoint carries no update. Its missing half
            // mass and the offset of the Cartesian pressure sample differ.
            let gap = inferred - pressure[side] - scale * wet / 2.;
            close(gap, 0., 1e-10);
            momentum = momentum.max(gap.abs());
            close(
                p[grid.cell_index(q).unwrap()] - pressure[side],
                scale * (wet - 0.5),
                1e-9,
            );
        }
        let load = pressure[0] - pressure[1] + self.gradient * 5. * H[n];
        close(load, 0., 1e-10);
        [load.abs(), momentum]
    }
}

fn close(a: f64, b: f64, tol: f64) {
    assert!((a - b).abs() < tol, "{a:e} vs {b:e}");
}

fn sweep(backend: PressureBackend) {
    let grid = GridGeometry::new([12; 3], H, [-0.5, 0.25, -0.75]).unwrap();
    let mut maxima = [0_f64; 6];
    for (n, gradient) in [2., -2., 2.].into_iter().enumerate() {
        let mut case = Case {
            n,
            gradient,
            low: [3.25; 3],
        };
        let fixed = case.predictor(&grid);
        for offset in [THIN, 0.25, 0.75, 1. - THIN] {
            case.low[n] = 3. + offset;
            for (peak, error) in maxima.iter_mut().zip(case.project(&grid, backend, &fixed)) {
                *peak = peak.max(error);
            }
        }
    }
    let [pressure, speed, row, div, load, momentum] = maxima;
    eprintln!(
        "{backend:?} worst errors across 12 projections, pressure {pressure:e} Pa, \
         speed {speed:e} m/s, row {row:e} m³/s², divergence {div:e} s⁻¹, \
         normal load {load:e} Pa, half-cell identity {momentum:e} Pa"
    );
}

#[test]
fn fixed_predictor_survives_opposing_slivers() {
    sweep(PressureBackend::Multigrid);
}

#[test]
#[ignore = "requires the cuda feature and a CUDA device"]
fn cuda_fixed_predictor_survives_opposing_slivers() {
    sweep(PressureBackend::CudaMultigrid);
}
