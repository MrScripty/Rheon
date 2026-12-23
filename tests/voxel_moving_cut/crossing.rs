//! A plate separates two streams of different water content. Both
//! endpoint geometries have a single connected wet portion at (3,3,3),
//! on opposite sides of the solid. The analytic overlaps are in
//! cell volumes. Pressure boundary exchanges are in cubic metres.
use super::*;

#[derive(Clone, Copy, Debug)]
struct Plate {
    // In local coordinates the lower face is
    // y = bottom + slope * (x - 3) over 1.5 < x,z < 6.5.
    // Place local y along this world axis by a cyclic permutation.
    axis: usize,
    bottom: f64,
    width: f64,
    slope: f64,
}

#[derive(Clone, Copy, Debug)]
enum Geometry {
    Shell,
    Prism,
    Closed,
    // The strict constructor must handle inward-wound surface triangles.
    Reversed,
}

#[derive(Clone, Copy)]
enum Filling {
    // Constant composition on each side of the plate.
    Sides([f64; 2]),
    // A second water layer at the low pressure end, gas at the high end.
    // Both end cells have an interior planar interface.
    EndLayers,
}

impl Filling {
    fn reservoir(self) -> [f64; 2] {
        match self {
            Self::Sides(f) => f,
            Self::EndLayers => [1., 0.],
        }
    }
}

const PURE: Filling = Filling::Sides([0., 1.]);

impl Plate {
    fn mesh(self, geometry: Geometry) -> CollisionMesh {
        let vertices = (0..8)
            .map(|i| {
                let x = [1.5, 6.5][i & 1];
                let z = [1.5, 6.5][i >> 2];
                let y = self.bottom + self.slope * (x - 3.) + self.width * ((i >> 1) & 1) as f64;
                let mut position = [x * H, y * H, z * H];
                position.rotate_right((self.axis + 2) % 3);
                position
            })
            .collect();
        let mut triangles = vec![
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
        ];
        let policy = if matches!(geometry, Geometry::Reversed) {
            for face in &mut triangles {
                face.swap(1, 2);
            }
            MeshPolicy::TwoSidedSurface
        } else {
            MeshPolicy::ConvexSolid
        };
        CollisionMesh::new(vertices, triangles, policy).unwrap()
    }

    fn local(self, cell: usize) -> [usize; 3] {
        let mut p = [cell % 8, cell / 8 % 8, cell / 64];
        p.rotate_left((self.axis + 2) % 3);
        p
    }

    // Independent analytic overlap. Integrate clamp(y_face(x)-j,0,1)
    // along x, then extrude over the physical span in z. Outside the
    // plate footprint the phase interface continues on its midplane.
    fn volumes(self, cell: usize, fill: Filling) -> [f64; 2] {
        let [x, y, z] = self.local(cell).map(|n| n as f64);
        let below = |a: f64, b: f64, height: f64| {
            if b <= a {
                return 0.;
            }
            let value = |r: f64| self.bottom + self.slope * (r - 3.) + height - y;
            if self.slope == 0. {
                return (b - a) * value(a).clamp(0., 1.);
            }
            let integral = |u: f64| 0.5 * (u.max(0.).powi(2) - (u - 1.).max(0.).powi(2));
            (integral(value(b)) - integral(value(a))) / self.slope
        };
        let span = ((z + 1.).min(6.5) - z.max(1.5)).max(0.);
        let cut = |h| span * below(x.max(1.5), (x + 1.).min(6.5), h);
        let mid = self.width / 2.;
        let fluid = 1. - (cut(self.width) - cut(0.));
        let high = 1. - below(x, x + 1., mid) - (cut(self.width) - cut(mid));
        let water = match fill {
            Filling::Sides([a, b]) => a * (fluid - high) + b * high,
            Filling::EndLayers => {
                // Translate both fronts with the plate. At the reference
                // pose water occupies y<0.375 and gas occupies y>7.625.
                let delta = self.bottom - BASE.bottom;
                let low_water = (0.375 + delta - y).clamp(0., 1.);
                let high_gas = (y + 1. - (7.625 + delta)).clamp(0., 1.);
                high + low_water - high_gas
            }
        };
        [fluid, water]
    }

    fn tank(
        self,
        geometry: Geometry,
        backend: PressureBackend,
        fill: Filling,
        mut physics: Physics<'_>,
    ) -> MovingCutTank {
        let initial: Vec<_> = (0..512)
            .map(|cell| {
                let [v, w] = self.volumes(cell, fill);
                if v > 0. { w / v } else { 0. }
            })
            .collect();
        physics.open_boundaries.0[self.axis] = fill.reservoir().map(pressure_end);
        let mesh = self.mesh(geometry);
        let make = match geometry {
            Geometry::Closed | Geometry::Reversed => {
                let cut = CutCellGeometry::from_closed_mesh(&grid(), &mesh, LIMIT).unwrap();
                return setup(&cut, &initial, physics, config(), backend);
            }
            Geometry::Prism => MovingCutTank::new_with_fragmented_prism,
            Geometry::Shell => MovingCutTank::new_with_fragmented_shell,
        };
        make(
            grid(),
            MaterialPair::water_air(),
            &initial,
            config(),
            physics,
            backend,
            &mesh,
        )
        .unwrap()
    }
}

fn pressure_end(liquid_fraction: f64) -> Option<OpenFace> {
    Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow: Inflow {
            liquid_fraction,
            temperature_kelvin: 293.15,
        },
    })
}

fn translate(plate: Plate, dy: f64, steps: usize) {
    through(
        plate,
        dy,
        steps,
        Geometry::Shell,
        PressureBackend::Cpu,
        PURE,
    );
}

fn through(
    plate: Plate,
    shift: f64,
    steps: usize,
    geometry: Geometry,
    backend: PressureBackend,
    fill: Filling,
) {
    let d = plate.axis;
    let mut tank = plate.tank(geometry, backend, fill, Physics::default());
    let fixed_bytes = |tank: &MovingCutTank| {
        tank.allocated_bytes() - tank.state().cut_cell_geometry().unwrap().allocated_bytes()
    };
    let before = fixed_bytes(&tank);
    let u = H * shift.signum();
    let mut wall = REST;
    wall.translation_m_s[d] = u;
    tank.initialize_velocity(wall, |a, _| if a == AXES[d] { u } else { 0. })
        .unwrap();
    assert!(tank.fragments().all(|p| p.cell != 219));
    let dt = shift.abs() / steps as f64;
    for _ in 0..steps {
        let r = tank.step(dt, wall, |_| false).unwrap();
        wall.pivot_m[d] += u * dt;
        assert!(
            r.cumulative_phase_errors_m3
                .into_iter()
                .all(|e| e.abs() < 1e-12)
        );
        let next = Plate {
            bottom: plate.bottom + u * r.time / H,
            ..plate
        };
        check_stream(&tank, next, u, fill);
        if matches!(geometry, Geometry::Closed | Geometry::Reversed) {
            // Temporary pressure controls do not outlive the crossing.
            assert_eq!(before, fixed_bytes(&tank));
        }
        // The sign of the stream selects the supplying pressure reservoir.
        // Each end has the full domain area, with no solid on its face.
        let volume = (8. * H).powi(2) * u.abs() * dt;
        for (side, f) in fill.reservoir().into_iter().enumerate() {
            let exchange = r.transport.open_exchange[d][side];
            let incoming = side == usize::from(u < 0.);
            for (phase, ratio) in [f, 1. - f].into_iter().enumerate() {
                let expected = volume * ratio;
                let [enter, leave] = if incoming {
                    [expected, 0.]
                } else {
                    [0., expected]
                };
                assert!((exchange.volume_in_m3[phase] - enter).abs() < 1e-12);
                assert!((exchange.volume_out_m3[phase] - leave).abs() < 1e-12);
            }
        }
    }
    assert!(tank.fragments().all(|p| p.cell != 219));
}

fn check_stream(tank: &MovingCutTank, next: Plate, u: f64, fill: Filling) {
    let st = tank.state();
    let cut = st.cut_cell_geometry().unwrap();
    for axis in AXES {
        let expected = if axis == AXES[next.axis] { u } else { 0. };
        for (&v, &area) in st.velocity(axis).iter().zip(cut.open_areas(axis)) {
            if area > 0. {
                assert!((v - expected).abs() < 1e-10);
            }
        }
    }
    // Check every column wholly inside the footprint, including cells
    // ahead of and behind the plate. A globally balanced exchange can
    // still deposit one fluid on the wrong side of an impermeable wall.
    for cell in 0..512 {
        let [x, _, z] = next.local(cell);
        if !(2..6).contains(&x) || !(2..6).contains(&z) {
            continue;
        }
        let [v, w] = next.volumes(cell, fill);
        let volume = cut.fluid_volumes()[cell] / H.powi(3);
        assert!((volume - v).abs() < 1e-12);
        let got = st.liquid_fraction()[cell];
        let want = if v > 0. { w / v } else { 0. };
        assert!(
            (got - want).abs() < 1e-10,
            "{next:?}, speed={u}, cell={cell}: expected {want}, got {got}"
        );
    }
}

const BASE: Plate = Plate {
    axis: 1,
    bottom: 2.9375,
    width: 0.875,
    slope: 0.,
};
const TILTED: Plate = Plate {
    axis: 1,
    bottom: 2.4375,
    width: 1.375,
    slope: 0.5,
};
const OFFSET: Plate = Plate {
    axis: 1,
    bottom: 2.9375,
    width: 0.9375,
    slope: 0.,
};

fn thin(plate: Plate, geometry: Geometry, rejected: Option<f64>, steps: &[f64]) {
    let d = plate.axis;
    let mut tank = plate.tank(geometry, PressureBackend::Cpu, PURE, Physics::default());
    let level = plate.bottom + 0.5 * plate.width;
    tank.initialize_fragment_fractions(|p| f64::from(p.centroid_m[d] > level * H))
        .unwrap();
    let mut wall = REST;
    wall.translation_m_s[d] = H;
    tank.initialize_velocity(wall, |a, _| if a == AXES[d] { H } else { 0. })
        .unwrap();
    if let Some(dt) = rejected {
        let parts = tank.fragments().collect::<Vec<_>>();
        let before = tank.allocated_bytes();
        let field = tank.state().liquid_fraction().to_vec();
        let err = tank.step(dt, wall, |_| false).unwrap_err();
        assert!(
            matches!(
                err,
                Error::MovingGeometry(rheon::CutCellError::UnresolvedCell { .. })
            ),
            "{err:?}"
        );
        assert_eq!(tank.state().generation(), 0);
        assert!(tank.last_report().is_none());
        assert_eq!(tank.allocated_bytes(), before);
        assert_eq!(tank.state().liquid_fraction(), field);
        assert!(tank.fragments().eq(parts));
    }
    for &dt in steps {
        let r = tank.step(dt, wall, |_| false).unwrap();
        wall.pivot_m[d] += H * dt;
        assert!(
            r.cumulative_phase_errors_m3
                .into_iter()
                .all(|e| e.abs() < 1e-12)
        );
        let next = Plate {
            bottom: plate.bottom + r.time,
            ..plate
        };
        check_stream(&tank, next, H, PURE);
        let mut wet = [0.; 2];
        for part in tank.fragments().filter(|p| p.cell == 219) {
            let side = usize::from(part.centroid_m[d] > (level + r.time) * H);
            wet[side] += part.volume_m3 / H.powi(3);
            assert!(
                (part.liquid_fraction - side as f64).abs() < 1e-11,
                "{part:?}"
            );
        }
        assert!((wet[0] - (next.bottom - 3.)).abs() < 1e-12);
        assert!((wet[1] - (4. - next.bottom - plate.width)).abs() < 1e-12);
    }
}

#[test]
fn a_pocket_opening_behind_a_plate_starts_with_the_upstream_phase() {
    for (geometry, axis) in [(Geometry::Shell, 1), (Geometry::Prism, 0)] {
        let plate = Plate {
            axis,
            width: 0.25,
            ..BASE
        };
        thin(plate, geometry, None, &[0.1875]);
        thin(plate, geometry, Some(0.3125), &[0.25, 0.0625]);
    }
}

#[test]
fn motion_beyond_a_thin_shells_width_retries_without_changing_sides() {
    let plate = Plate {
        bottom: 3.25,
        width: 0.125,
        ..BASE
    };
    // The same point is wet ahead of the wall and later wet behind
    // it. Shared wet space alone cannot authorize a material transfer.
    thin(plate, Geometry::Shell, Some(0.25), &[0.125; 2]);
    thin(plate, Geometry::Shell, None, &[0.0625; 4]);
}

#[test]
fn intermediate_split_reference() {
    // Each motion samples a pose with two genuinely distinct controls.
    translate(BASE, 0.25, 2);
    translate(TILTED, 0.25, 2);
    translate(OFFSET, 0.375, 4);
}

#[test]
fn single_step_changes_wet_side_without_transmitting_water() {
    translate(BASE, 0.25, 1);
}

#[test]
fn reversing_a_plate_cannot_send_gas_upstream() {
    translate(
        Plate {
            bottom: 3.1875,
            ..BASE
        },
        -0.25,
        1,
    );
}

#[test]
fn opening_before_midpoint_cannot_be_missed_by_halving_once() {
    // Two wet portions exist for 1/6 < t/dt < 1/3 only.
    translate(OFFSET, 0.375, 2);
}

#[test]
fn a_solid_intermediate_pose_blocks_transfer_without_ever_splitting() {
    translate(
        Plate {
            bottom: 2.8125,
            width: 1.125,
            ..BASE
        },
        0.25,
        1,
    );
}

#[test]
fn flush_plate_at_maximum_travel_blocks_half_a_cell() {
    translate(
        Plate {
            bottom: 3.,
            width: 0.5,
            ..BASE
        },
        0.5,
        1,
    );
}

#[test]
fn inclined_plate_sweeps_two_opposite_triangles() {
    translate(TILTED, 0.25, 1);
}

#[test]
fn strict_closed_plates_keep_their_two_sides_separate_in_all_six_directions() {
    // Forward runs continue one ordinary step beyond the crossing.
    // Reverse the surface winding and sample backflow at the high end.
    for axis in 0..3 {
        let plate = Plate { axis, ..BASE };
        through(plate, 0.5, 2, Geometry::Closed, PressureBackend::Cpu, PURE);
        through(
            Plate {
                bottom: plate.bottom + 0.25,
                ..plate
            },
            -0.25,
            1,
            Geometry::Reversed,
            PressureBackend::Multigrid,
            Filling::EndLayers,
        );
    }
}

#[test]
fn upright_prisms_do_not_exchange_mixed_water_between_pressure_ends() {
    through(
        Plate { axis: 0, ..BASE },
        0.25,
        1,
        Geometry::Prism,
        PressureBackend::Multigrid,
        Filling::Sides([0.125, 0.875]),
    );
    through(
        Plate {
            axis: 2,
            bottom: 3.1875,
            ..BASE
        },
        -0.25,
        1,
        Geometry::Prism,
        PressureBackend::Cpu,
        Filling::Sides([1., 0.]),
    );
}

// The wall is initially horizontal and every cell under its interior
// has only one wet side. Rotation through 1/32 rad about a remote pivot
// completely exchanges the wet side at (3,3,3). The nearest plate edge
// is over a cell away, outside the travel of the flow during this step.
#[test]
fn rotation_cannot_carry_water_through_a_plate() {
    let angle = 1. / 32.;
    let dt = 0.25;
    let omega = angle / dt;
    let pivot = [-4.5, 3.5, 3.5];
    let wall = RigidWallVelocity {
        pivot_m: pivot.map(|x| x * H),
        angular_velocity_rad_s: [0., 0., omega],
        ..REST
    };
    let mut physics = Physics::default();
    physics.open_boundaries.0[0] = [pressure_end(0.); 2];
    let mut tank = BASE.tank(Geometry::Shell, PressureBackend::Cpu, PURE, physics);
    tank.initialize_velocity(wall, |axis, p| match axis {
        Axis::X => -omega * H * (p[1] as f64 + 0.5 - pivot[1]),
        Axis::Y => omega * H * (p[0] as f64 + 0.5 - pivot[0]),
        Axis::Z => 0.,
    })
    .unwrap();
    assert!(tank.fragments().all(|p| p.cell != 219));
    tank.step(dt, wall, |_| false).unwrap();
    assert!(tank.fragments().all(|p| p.cell != 219));
    let st = tank.state();
    for axis in AXES {
        assert!(st.velocity(axis).iter().all(|u| u.abs() * dt < 0.5 * H));
    }
    let lower =
        |x: f64| pivot[1] + (BASE.bottom - pivot[1]) / angle.cos() + (x - pivot[0]) * angle.tan();
    assert!(lower(3.) > 3. && lower(4.) < 4. && lower(3.) + BASE.width / angle.cos() > 4.);
    let wet = st.cut_cell_geometry().unwrap().fluid_volumes()[219] / H.powi(3);
    assert!((wet - (lower(3.5) - 3.)).abs() < 1e-11);
    let water = st.liquid_fraction()[219];
    assert!(water < 1e-10, "water below the plate: {water}");
    assert!(1. - st.liquid_fraction()[227] < 1e-10);
}

#[test]
fn a_passive_gas_label_stays_on_its_side_of_the_moving_plate() {
    // The plate is immersed in a uniform 25% water stream. Only gas
    // above the plate has a label. The pressure reservoirs reverse.
    let fill = Filling::Sides([0.25; 2]);
    for (axis, geometry) in [(1, Geometry::Prism), (2, Geometry::Shell)] {
        let plate = Plate {
            axis,
            bottom: 3.25,
            width: 0.25,
            slope: 0.,
        };
        for sign in [1., -1.] {
            let make = || plate.tank(geometry, PressureBackend::Cpu, fill, Physics::default());
            let mut control = make();
            let mut tank = make();
            let initial: Vec<_> = (0..512)
                .map(|cell| {
                    let [v, high] = plate.volumes(cell, PURE);
                    if v > 0. { 0.75 * high / v } else { 0. }
                })
                .collect();
            let mut inflow = [[0.; 2]; 3];
            inflow[axis] = [0., 1.];
            let bytes = tank.allocated_bytes();
            let payload = MovingCutTank::gas_tag_payload(tank.state()).unwrap();
            assert!(payload > 16 * 512);
            tank.enable_gas_tag(&initial, inflow).unwrap();
            assert_eq!(tank.allocated_bytes(), bytes + payload);
            assert_eq!(
                tank.initialize_fragment_fractions(|_| 1.),
                Err(Error::InvalidSettings)
            );
            let tag = |part: rheon::voxel_material::FluidFragment| {
                if part.centroid_m[axis] > 3.375 * H {
                    1. - part.liquid_fraction
                } else {
                    0.
                }
            };
            tank.initialize_fragment_gas_tags(tag).unwrap();
            let before = tank.fragments().collect::<Vec<_>>();
            assert!(!before.is_empty());
            let field = tank.tagged_gas_fraction().unwrap().to_vec();
            let last = before.last().unwrap();
            assert_eq!(
                tank.initialize_fragment_gas_tags(|p| {
                    if p.cell == last.cell && p.part == last.part {
                        1.
                    } else {
                        0.
                    }
                }),
                Err(Error::InvalidFraction { cell: last.cell })
            );
            assert_eq!(tank.tagged_gas_fraction().unwrap(), field);
            assert!(tank.fragments().eq(before));
            let mut offset = 0.;

            let mut wall = REST;
            wall.translation_m_s[axis] = H * sign;
            for t in [&mut tank, &mut control] {
                t.initialize_velocity(wall, |a, _| if a == AXES[axis] { H * sign } else { 0. })
                    .unwrap();
            }
            for _ in 0..8 {
                let dt = 0.125;
                let saved = tank.fragments().collect::<Vec<_>>();
                let prior = tank.gas_tag_report();
                let tags = tank.tagged_gas_fraction().unwrap().to_vec();
                assert_eq!(
                    tank.step(dt, wall, |s| s == Stage::BeforeCommit)
                        .unwrap_err(),
                    Error::Cancelled
                );
                assert_eq!(tank.gas_tag_report(), prior);
                assert_eq!(tank.tagged_gas_fraction().unwrap(), tags);
                assert!(tank.fragments().eq(saved));
                let step = tank.step(dt, wall, |_| false).unwrap();
                let expected = control.step(dt, wall, |_| false).unwrap();
                assert_eq!(
                    step.cumulative_phase_errors_m3,
                    expected.cumulative_phase_errors_m3
                );
                assert_eq!(step.sweep_pressure_work_j, expected.sweep_pressure_work_j);
                assert_eq!(tank.state().pressure(), control.state().pressure());
                assert_eq!(
                    tank.state().liquid_fraction(),
                    control.state().liquid_fraction()
                );
                for a in AXES {
                    assert_eq!(tank.state().velocity(a), control.state().velocity(a));
                }
                let report = tank.gas_tag_report().unwrap();
                let high_in = sign < 0.;
                let swept = dt * H * (8. * H).powi(2) * 0.75;
                for side in [0, 1] {
                    let inlet = if side == 1 && high_in { swept } else { 0. };
                    // Outside the footprint both gases are in contact.
                    // The passive label there has a concentration gradient.
                    // Integrate the measured upstream values over the
                    // pressure outlet at the known uniform carrier speed.
                    let outlet = if side == usize::from(!high_in) {
                        (0..512)
                            .filter(|&i| plate.local(i)[1] == 7 * side)
                            .map(|i| tags[i] * dt * H.powi(3))
                            .sum()
                    } else {
                        0.
                    };
                    assert!((report.volume_in_m3[axis][side] - inlet).abs() < 1e-13);
                    assert!(
                        (report.volume_out_m3[axis][side] - outlet).abs() < 1e-13,
                        "{geometry:?} sign {sign} offset {offset} side {side} {report:?}, expected {outlet}"
                    );
                }
                assert!(report.balance_error_m3 < 1e-13);
                offset += sign * dt;
                let pose = Plate {
                    bottom: plate.bottom + offset,
                    ..plate
                };
                for (cell, &value) in tank.tagged_gas_fraction().unwrap().iter().enumerate() {
                    let [x, _, z] = plate.local(cell);
                    if !(2..6).contains(&x) || !(2..6).contains(&z) {
                        continue;
                    }
                    let [v, high] = pose.volumes(cell, PURE);
                    let want = if v > 0. { 0.75 * high / v } else { 0. };
                    assert!(
                        (value - want).abs() < 1e-10,
                        "{geometry:?} cell {cell} offset {offset} want {want}, got {value}"
                    );
                }
                for part in tank.fragments() {
                    let want = if part.centroid_m[axis] > (3.375 + offset) * H {
                        0.75
                    } else {
                        0.
                    };
                    assert!(
                        (part.tagged_gas_fraction.unwrap() - want).abs() < 1e-10,
                        "{geometry:?} {offset} {part:?}"
                    );
                }
            }
        }
    }
}
