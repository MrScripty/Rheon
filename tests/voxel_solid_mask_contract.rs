use rheon::{
    Axis, CollisionMesh, GridGeometry, MeshPolicy, PressureSettings, SolidBox, SolidMask,
    SolidMaskError,
    voxel_material::{
        Inflow, MaterialPair, MaterialProperties, OpenBoundaries, OpenFace, PressureBackend,
        SolidMotion, ThermalConfig, ThermalInput, VoxelConstituents, VoxelMaterialConfig,
        VoxelMaterialError, VoxelMaterialPhysics, VoxelMaterialSimulation,
    },
};

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

fn settings(gravity: [f64; 3]) -> VoxelMaterialConfig {
    VoxelMaterialConfig {
        pressure: PressureSettings {
            relative_residual: 1e-12,
            absolute_residual: 1e-13,
            divergence_limit: 1e-8,
            max_iterations: 4000,
        },
        gravity,
        memory_limit: 64 << 20,
    }
}

fn octahedron(center: [f64; 3], radius: f64, policy: MeshPolicy) -> CollisionMesh {
    let mut vertices = Vec::new();
    for d in 0..3 {
        for sign in [-1.0, 1.0] {
            let mut v = center;
            v[d] += sign * radius;
            vertices.push(v);
        }
    }
    let mut triangles = Vec::new();
    for x in 0..2 {
        for y in 0..2 {
            for z in 0..2 {
                let mut t = [x, 2 + y, 4 + z];
                if (x + y + z) % 2 == 0 {
                    t.swap(1, 2);
                }
                triangles.push(t);
            }
        }
    }
    CollisionMesh::new(vertices, triangles, policy).unwrap()
}

fn cylinder(sides: usize) -> CollisionMesh {
    let mut vertices = vec![[0.5, 0.5, 0.25], [0.5, 0.5, 0.75]];
    let mut triangles = Vec::new();
    for i in 0..sides {
        let (sin, cos) = (std::f64::consts::TAU * i as f64 / sides as f64).sin_cos();
        for z in [0.25, 0.75] {
            vertices.push([0.5 + 0.3125 * cos, 0.5 + 0.3125 * sin, z]);
        }
        let a = 2 + 2 * i;
        let b = 2 + 2 * ((i + 1) % sides);
        triangles.extend([
            [0, b, a],
            [1, a + 1, b + 1],
            [a, b, b + 1],
            [a, b + 1, a + 1],
        ]);
    }
    CollisionMesh::new(vertices, triangles, MeshPolicy::ConvexSolid).unwrap()
}

#[test]
fn convex_rows_match_point_queries_on_anisotropic_cells_near_contact() {
    let grid = GridGeometry::new(
        [21, 17, 15],
        [0.125, 0.25, 0.375],
        [-1.3125, -2.125, -2.8125],
    )
    .unwrap();
    // The origin, vertices and oblique faces all pass through cell centres
    // at radius 0.75. Shrink by less and then more than the contact tolerance.
    for radius in [0.75, 0.75 - 1e-10, 0.75 - 4e-10] {
        let mesh = octahedron([0.0; 3], radius, MeshPolicy::ConvexSolid);
        let mask = SolidMask::from_convex_mesh(&grid, &mesh).unwrap();
        let [nx, ny, nz] = grid.counts();
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    let cell = [x, y, z];
                    assert_eq!(
                        mask.contains_cell(cell),
                        mesh.contains_or_touches(grid.cell_position(cell).unwrap()),
                        "at {cell:?} with radius {radius}"
                    );
                }
            }
        }
        assert_eq!(mask.contains_cell([16, 8, 7]), radius >= 0.75 - 1e-10);
    }
}

#[test]
fn convex_rows_preserve_domain_clearance_and_empty_mesh_diagnostics() {
    let grid = GridGeometry::new([8; 3], [0.125; 3], [0.0; 3]).unwrap();
    let sample = |centre, radius| {
        SolidMask::from_convex_mesh(
            &grid,
            &octahedron([centre; 3], radius, MeshPolicy::ConvexSolid),
        )
    };
    assert_eq!(sample(0.5, 0.5), Err(SolidMaskError::MeshOutsideDomain));
    // All three low sides touch an outer cell. Report the first in X-fast order.
    assert_eq!(
        sample(0.3125, 0.25),
        Err(SolidMaskError::InvalidCell([2, 2, 0]))
    );
    assert_eq!(sample(0.5, 0.01), Err(SolidMaskError::Empty));
}

#[test]
fn convex_cylinder_with_256_triangles_fits_a_128_cubed_domain() {
    let mesh = cylinder(64);
    assert_eq!(mesh.triangles().len(), 256);
    for n in [64, 128] {
        let grid = GridGeometry::new([n; 3], [1.0 / n as f64; 3], [0.0; 3]).unwrap();
        let start = std::time::Instant::now();
        let mask = SolidMask::from_convex_mesh(&grid, &mesh).unwrap();
        eprintln!(
            "{n}³ cylinder occupied {} cells in {:?}",
            mask.occupied_count(),
            start.elapsed()
        );
        assert_eq!(mask.center(), [0.5; 3]);
        let [nx, ny, nz] = grid.counts();
        let mut section = 0;
        for y in 0..ny {
            for x in 0..nx {
                let cell = [x, y, nz / 2];
                let inside = mesh.contains_or_touches(grid.cell_position(cell).unwrap());
                assert_eq!(mask.contains_cell(cell), inside);
                section += usize::from(inside);
            }
        }
        assert!(section > 0);
        assert_eq!(mask.occupied_count(), section * (nz / 2));
    }
}

#[test]
fn convex_rasterization_limits_the_rows_near_the_body() {
    let mesh = cylinder(512);
    let grid = |nx: u64, lo: [f64; 3], size: [f64; 3]| {
        let counts = [nx, 1000, 1000];
        let h = std::array::from_fn(|d| size[d] / counts[d] as f64);
        GridGeometry::new(counts, h, lo).unwrap()
    };
    // Nearly every row crosses the bounds, giving over 2.1 billion tests.
    let close = grid(200, [0.0, 0.18, 0.24], [1.0, 0.64, 0.52]);
    assert_eq!(
        SolidMask::from_convex_mesh(&close, &mesh),
        Err(SolidMaskError::RasterizationLimit)
    );
    // All million rows would also exceed the limit here. The body needs few.
    let far = grid(16, [-0.5, -12.0, -12.0], [2.0, 25.0, 25.0]);
    let mask = SolidMask::from_convex_mesh(&far, &mesh).unwrap();
    let inside = |cell| mesh.contains_or_touches(far.cell_position(cell).unwrap());
    let mut count = 0;
    for z in 485..515 {
        for y in 480..520 {
            for x in 0..16 {
                assert_eq!(mask.contains_cell([x, y, z]), inside([x, y, z]));
                count += usize::from(inside([x, y, z]));
            }
        }
    }
    assert!(count > 0);
    assert_eq!(mask.occupied_count(), count);
}

fn assert_impermeable(sim: &VoxelMaterialSimulation, mask: &SolidMask) {
    let grid = mask.geometry();
    let state = sim.state();
    for cell in mask.cells() {
        let i = grid.cell_index(cell).unwrap();
        assert!(state.density(i).is_none());
        assert_eq!(state.liquid_fraction()[i].to_bits(), 0);
        assert_eq!(state.pressure().unwrap()[i].to_bits(), 0);
        if let Some(t) = sim.temperature_kelvin() {
            assert_eq!(t[i].to_bits(), 0);
        }
        for (d, axis) in AXES.into_iter().enumerate() {
            let mut high = cell;
            high[d] += 1;
            for face in [cell, high] {
                assert_eq!(
                    state.velocity(axis)[grid.face_index(axis, face).unwrap()].to_bits(),
                    0
                );
            }
        }
    }
}

#[test]
fn voxelized_octahedron_matches_halfspace_geometry_and_hydrostatic_load() {
    let grid = GridGeometry::new([12, 10, 12], [0.125; 3], [0.0; 3]).unwrap();
    let center = [0.75, 0.625, 0.75];
    let radius = 0.36;
    let mesh = octahedron(center, radius, MeshPolicy::ConvexSolid);
    let mask = SolidMask::from_convex_mesh(&grid, &mesh).unwrap();
    let n = grid.counts();
    let mut count = 0;
    for x in 0..n[0] {
        for y in 0..n[1] {
            for z in 0..n[2] {
                let p = [x, y, z];
                let distance: f64 = grid
                    .cell_position(p)
                    .unwrap()
                    .into_iter()
                    .zip(center)
                    .map(|(a, b)| (a - b).abs())
                    .sum();
                let inside = distance <= radius;
                assert_eq!(mask.contains_cell(p), inside);
                count += usize::from(inside);
            }
        }
    }
    assert_eq!(count, mask.occupied_count());
    assert_eq!(mask.center(), center);
    let voxel_volume = count as f64 * grid.cell_volume();
    let material = MaterialProperties::new(4.0, 0.04).unwrap();
    let mut sim = VoxelMaterialSimulation::new_with_solid_mask(
        grid.clone(),
        MaterialPair::new(material, material),
        &vec![1.0; grid.cell_len()],
        settings([0.0, -9.81, 0.0]),
        VoxelMaterialPhysics {
            periodic_axes: [true, false, true],
            ..Default::default()
        },
        PressureBackend::Cpu,
        &mask,
    )
    .unwrap();
    let report = sim.step(0.01, |_| false).unwrap();
    let load = report.solid_load.unwrap();
    let expected = 4.0 * voxel_volume * 9.81;
    let error = (load.pressure.force_n[1] - expected).abs();
    eprintln!(
        "octahedron, {count} voxels, volume {voxel_volume:.8} m³, hydrostatic force error {error:e} N"
    );
    assert_eq!(load.center_m, center);
    assert!(error < 1e-9);
    assert!(load.pressure.torque_n_m.iter().all(|t| t.abs() < 1e-9));
    let solid_mass = 4.0 * voxel_volume;
    assert_eq!(
        report.phase_masses,
        [
            4.0 * grid.cell_len() as f64 * grid.cell_volume() - solid_mass,
            0.0
        ]
    );
    assert_impermeable(&sim, &mask);
}

#[test]
fn voxelized_volume_refines_toward_the_analytical_octahedron_volume() {
    let radius: f64 = 0.31;
    let mesh = octahedron([0.51, 0.53, 0.49], radius, MeshPolicy::ConvexSolid);
    let exact = 4.0 * radius.powi(3) / 3.0;
    let errors = [16, 32, 64].map(|edge| {
        let grid = GridGeometry::new([edge; 3], [1.0 / edge as f64; 3], [0.0; 3]).unwrap();
        let mask = SolidMask::from_convex_mesh(&grid, &mesh).unwrap();
        (mask.occupied_count() as f64 * grid.cell_volume() - exact).abs()
    });
    eprintln!("octahedron absolute volume errors at 16³, 32³, 64³: {errors:?} m³");
    assert!(errors[1] < errors[0] / 2.0 && errors[2] < errors[1] / 2.0);
    assert!(errors[2] / exact < 0.006);
}

#[test]
fn concave_solid_routes_through_fluid_detours_and_conserves_open_exchange() {
    run_concave_solid(PressureBackend::Cpu);
}

#[test]
#[ignore = "requires an NVIDIA CUDA device and the cuda Cargo feature"]
fn cuda_pressure_supports_concave_solid_and_mixed_boundaries() {
    run_concave_solid(PressureBackend::Cuda);
}

#[test]
fn multigrid_supports_concave_solids_and_mixed_boundaries() {
    run_concave_solid(PressureBackend::Multigrid);
}

fn run_concave_solid(backend: PressureBackend) {
    let grid = GridGeometry::new([8; 3], [0.125; 3], [0.0; 3]).unwrap();
    // Cell [3,3,3] can only move toward the root by increasing Y or Z first.
    let mask = SolidMask::from_cells(
        &grid,
        [
            [4, 3, 3],
            [3, 2, 3],
            [3, 3, 2],
            [4, 2, 3],
            [4, 3, 2],
            [3, 2, 2],
        ],
    )
    .unwrap();
    let primary = MaterialProperties::new(4.0, 0.02).unwrap();
    let secondary = MaterialProperties::new(2.0, 0.01).unwrap();
    let fraction: Vec<_> = (0..grid.cell_len())
        .map(|i| f64::from(i / 64 < 4))
        .collect();
    let temperatures: Vec<_> = fraction.iter().map(|f| 280.0 + f * 18.0).collect();
    let inflow = Inflow {
        liquid_fraction: 0.35,
        temperature_kelvin: 300.0,
    };
    let mut open = OpenBoundaries::default();
    open.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: 0.1,
            inflow,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.5,
            inflow,
        }),
    ];
    let mut sim = VoxelMaterialSimulation::new_with_solid_mask(
        grid.clone(),
        MaterialPair::new(primary, secondary),
        &fraction,
        settings([0.0; 3]),
        VoxelMaterialPhysics {
            periodic_axes: [false, true, false],
            constituents: VoxelConstituents::MiscibleLiquids {
                diffusivity_m2_s: 0.01,
            },
            open_boundaries: open,
            thermal: Some(ThermalInput {
                config: ThermalConfig {
                    specific_heat_j_kg_k: [5.0, 2.0],
                    conductivity_w_m_k: [0.05, 0.01],
                    wall_temperature_kelvin: [[None; 2]; 3],
                },
                temperature_kelvin: &temperatures,
            }),
            ..Default::default()
        },
        backend,
        &mask,
    )
    .unwrap();
    let mut phase_mass = [
        4.0 * (256 - 6) as f64 * grid.cell_volume(),
        2.0 * 256.0 * grid.cell_volume(),
    ];
    let mut max_mass_error = 0.0_f64;
    let mut min_drag = f64::INFINITY;
    for _ in 0..10 {
        let report = sim.step(0.005, |_| false).unwrap();
        assert!(report.projection.actual_divergence_max <= 1e-8);
        let thermal = report.thermal.unwrap();
        assert!(thermal.energy_residual_j.abs() <= thermal.energy_roundoff_budget_j);
        let load = report.solid_load.unwrap();
        min_drag = min_drag.min(load.viscosity.force_n[0]);
        for (phase, density) in [4.0, 2.0].into_iter().enumerate() {
            let net: f64 = report
                .transport
                .open_exchange
                .iter()
                .flatten()
                .map(|f| f.volume_in_m3[phase] - f.volume_out_m3[phase])
                .sum();
            phase_mass[phase] += density * net;
            max_mass_error =
                max_mass_error.max((report.phase_masses[phase] - phase_mass[phase]).abs());
        }
        assert_impermeable(&sim, &mask);
    }
    eprintln!(
        "concave solid, maximum phase mass error {max_mass_error:e} kg, minimum viscous drag {min_drag:e} N"
    );
    assert!(max_mass_error < 1e-12);
    assert!(min_drag > 0.0);
}

#[test]
fn mask_admission_rejects_ambiguous_occupancy_and_a_disconnected_fluid() {
    let grid = GridGeometry::new([8; 3], [0.125; 3], [0.0; 3]).unwrap();
    assert_eq!(
        SolidMask::from_cells(&grid, [[0, 2, 2]]),
        Err(SolidMaskError::InvalidCell([0, 2, 2]))
    );
    let odd_grid = GridGeometry::new([5; 3], [0.125; 3], [0.0; 3]).unwrap();
    let mask = SolidMask::from_cells(&odd_grid, [[2; 3]]).unwrap();
    let mut packed = mask.packed_bytes().unwrap();
    assert_eq!(SolidMask::from_packed_bytes(&odd_grid, &packed), Ok(mask));
    *packed.last_mut().unwrap() |= 0x80;
    assert_eq!(
        SolidMask::from_packed_bytes(&odd_grid, &packed),
        Err(SolidMaskError::PackedPadding)
    );
    assert_eq!(
        SolidMask::from_cells(&grid, [[2; 3]; 2]),
        Err(SolidMaskError::DuplicateCell([2; 3]))
    );
    let surface = octahedron([0.5; 3], 0.2, MeshPolicy::TwoSidedSurface);
    assert_eq!(
        SolidMask::from_convex_mesh(&grid, &surface),
        Err(SolidMaskError::NonConvexMesh)
    );
    let shell = SolidMask::from_cells(
        &grid,
        [
            [2, 3, 3],
            [4, 3, 3],
            [3, 2, 3],
            [3, 4, 3],
            [3, 3, 2],
            [3, 3, 4],
        ],
    )
    .unwrap();
    let initial = vec![1.0; grid.cell_len()];
    let create = |physics| {
        VoxelMaterialSimulation::new_with_solid_mask(
            grid.clone(),
            MaterialPair::water_air(),
            &initial,
            settings([0.0; 3]),
            physics,
            PressureBackend::Cpu,
            &shell,
        )
    };
    assert!(matches!(
        create(VoxelMaterialPhysics::default()),
        Err(VoxelMaterialError::DisconnectedFluid)
    ));
    assert!(matches!(
        create(VoxelMaterialPhysics {
            solid_box: Some(SolidBox::new(&grid, [2; 3], [3; 3]).unwrap()),
            ..Default::default()
        }),
        Err(VoxelMaterialError::IncompatibleSolidGeometry)
    ));
}

#[test]
fn shaped_solid_exchanges_momentum_in_free_translation() {
    let grid = GridGeometry::new([8; 3], [0.125; 3], [0.0; 3]).unwrap();
    let mask =
        SolidMask::from_convex_mesh(&grid, &octahedron([0.5; 3], 0.33, MeshPolicy::ConvexSolid))
            .unwrap();
    let material = MaterialProperties::new(20.0, 0.2).unwrap();
    let mut sim = VoxelMaterialSimulation::new_with_solid_mask(
        grid.clone(),
        MaterialPair::new(material, material),
        &vec![1.0; grid.cell_len()],
        settings([0.0; 3]),
        VoxelMaterialPhysics {
            periodic_axes: [true, false, false],
            solid_motion: SolidMotion::FreeTranslation {
                axes: [true, false, false],
                mass_kg: 5.0,
                initial_velocity_m_s: [0.3, 0.0, 0.0],
                applied_force_n: [0.0; 3],
            },
            ..Default::default()
        },
        PressureBackend::Cpu,
        &mask,
    )
    .unwrap();
    let first = sim.step(0.01, |_| false).unwrap();
    let transfer = first.translation.unwrap();
    let frame = sim.state().solid_frame().unwrap();
    let change = 5.0 * (frame.velocity_m_s[0] - 0.3);
    assert!(transfer.fluid_impulse_on_solid_n_s[0] < 0.0);
    assert!((change - transfer.fluid_impulse_on_solid_n_s[0]).abs() < 1e-10);
    assert!(transfer.combined_momentum_residual_kg_m_s[0].abs() < 1e-10);
    assert!(frame.translation_m[0] > 0.0);
    assert_impermeable(&sim, &mask);
}

#[test]
#[ignore = "128³ release qualification, about 700 MiB of numerical arrays"]
fn multigrid_128_water_air_cylinder_matches_displaced_voxel_buoyancy() {
    let grid = GridGeometry::new([128; 3], [1.0 / 128.0; 3], [0.0; 3]).unwrap();
    let mask = SolidMask::from_convex_mesh(&grid, &cylinder(64)).unwrap();
    assert_eq!(mask.occupied_count(), 321_536);
    let pair = MaterialPair::water_air();
    let backend = PressureBackend::Multigrid;
    let mut config = settings([0.0, 0.0, -9.81]);
    config.pressure = PressureSettings {
        relative_residual: 1e-11,
        absolute_residual: 1e-12,
        divergence_limit: 1e-8,
        max_iterations: 2000,
    };
    config.memory_limit = VoxelMaterialSimulation::minimum_payload_with_solid_mask(
        &mask,
        0.0,
        false,
        SolidMotion::Fixed,
        backend,
    )
    .unwrap();
    let mut fraction = vec![0.0; grid.cell_len()];
    fraction[..grid.cell_len() / 2].fill(1.0);
    let mut sim = VoxelMaterialSimulation::new_with_solid_mask(
        grid.clone(),
        pair,
        &fraction,
        config,
        VoxelMaterialPhysics::default(),
        backend,
        &mask,
    )
    .unwrap();
    assert_eq!(sim.allocated_bytes(), config.memory_limit);
    let report = sim.step(0.002, |_| false).unwrap();
    assert_impermeable(&sim, &mask);
    let max_speed = AXES
        .iter()
        .flat_map(|&axis| sim.state().velocity(axis))
        .map(|u| u.abs())
        .fold(0.0_f64, f64::max);
    // The cylinder displaces the same number of water and air cells.
    let expected = 9.81
        * grid.cell_volume()
        * mask.occupied_count() as f64
        * 0.5
        * (pair.liquid().density() + pair.gas().density());
    let force = report.solid_load.unwrap().pressure.force_n;
    eprintln!(
        "128³ cylinder, {} bytes, {:?}, peak speed {max_speed:e} m/s, force {force:?} N, expected {expected} N",
        sim.allocated_bytes(),
        report.projection
    );
    assert!((force[2] - expected).abs() < 1e-7);
    assert!(force[0].abs().max(force[1].abs()) < 1e-7);
    assert!(max_speed < 1e-8);
    assert!(report.projection.actual_divergence_max <= config.pressure.divergence_limit);
}

#[test]
fn convex_mask_is_unchanged_at_the_far_end_of_the_largest_axis() {
    let n = rheon::voxel_material::MAX_VOXEL_AXIS_CELLS;
    let mesh = octahedron([0.0; 3], 0.75, MeshPolicy::ConvexSolid);
    let h = 0.125;
    for d in 0..3 {
        let mut counts = [16; 3];
        counts[d] = n as u64;
        let mut origin = [-8.0 * h; 3];
        origin[d] = -(n as f64 - 8.0) * h;
        let grid = GridGeometry::new(counts, [h; 3], origin).unwrap();
        let mask = SolidMask::from_convex_mesh(&grid, &mesh).unwrap();
        let small = GridGeometry::new([16; 3], [h; 3], [-8.0 * h; 3]).unwrap();
        let expected = SolidMask::from_convex_mesh(&small, &mesh).unwrap();
        assert_eq!(mask.occupied_count(), expected.occupied_count());
        for mut cell in expected.cells() {
            cell[d] += n - 16;
            assert!(mask.contains_cell(cell));
        }
    }
}
