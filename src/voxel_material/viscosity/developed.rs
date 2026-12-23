//! For developed pressure ends, use μ (|grad u|² + (div u)²). With
//! constant μ this gives the same interior force as symmetric strain
//! by summation by parts. The natural end condition is zero normal
//! derivative for solenoidal flow. An axial profile can therefore
//! carry transverse shear through the ends without driving crossflow.

use super::{
    Axis, Dof, EMPTY, MaterialViscosityWorkspace as Workspace, VoxelMaterialError as Error,
    VoxelMaterialState as State, divide, multiply,
};

impl Workspace {
    // The selected mode guarantees a whole regular grid and a single phase.
    // Exterior no-slip panel rows are shared with the ordinary operator.
    pub(super) fn assemble_developed(
        &mut self,
        state: &State,
        end_axis: usize,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let grid = state.geometry();
        let mu = state.materials.viscosity(state.liquid_fraction[0]);
        let weight = multiply(mu, grid.cell_volume())?;
        let half = multiply(0.5, weight)?;
        let [dx, dy, dz] = grid.spacing();
        let inv = [divide(1., dx)?, divide(1., dy)?, divide(1., dz)?];
        let n = grid.counts();
        for k in 0..n[2] {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            for j in 0..n[1] {
                for i in 0..n[0] {
                    let cell = [i, j, k];
                    let mut normals = [[EMPTY; 2]; 3];
                    for d in 0..3 {
                        let mut high = cell;
                        high[d] += 1;
                        normals[d] = [
                            Dof::sample(state, d, cell, -inv[d])?,
                            Dof::sample(state, d, high, inv[d])?,
                        ];
                    }
                    // For s_d = ∂d u_d, the three squares (s_a + s_b)²
                    // sum to Σ s_d² + (div u)². Each row has four samples.
                    for (a, b) in [(0, 1), (0, 2), (1, 2)] {
                        let [lo, hi] = normals[a];
                        let [left, right] = normals[b];
                        self.strain(state, &[lo, hi, left, right], weight)?;
                    }
                }
            }
        }

        // Each off-diagonal derivative has its own row. A normal
        // velocity on an end plane owns just half the usual volume.
        for component in Axis::ALL {
            let d = component.index();
            let [nx, ny, nz] = grid.face_counts(component);
            for k in 0..nz {
                if cancelled() {
                    return Err(Error::Cancelled);
                }
                for j in 0..ny {
                    for i in 0..nx {
                        let p = [i, j, k];
                        if !state.face_active(component, p) {
                            continue;
                        }
                        let end = d == end_axis && (p[d] == 0 || p[d] == n[d]);
                        for b in 0..3 {
                            if b == d || !state.periodic.active_face(b, p[b], n[b]) {
                                continue;
                            }
                            let mut low = p;
                            low[b] = state.periodic.previous(b, p[b], n[b]);
                            let row = [
                                Dof::sample(state, d, low, -inv[b])?,
                                Dof::sample(state, d, p, inv[b])?,
                            ];
                            self.strain(state, &row, if end { half } else { weight })?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GridGeometry;
    use crate::voxel_material::{Inflow, MaterialPair, MaterialProperties, OpenFace};

    const RHO: f64 = 2.;
    const MU: f64 = 0.5;
    const LIMIT: usize = 1 << 20;

    fn channel(axis: usize) -> State {
        let grid = GridGeometry::new([4, 8, 4], [0.125, 0.25, 0.5], [0.; 3]).unwrap();
        let fluid = MaterialProperties::new(RHO, MU).unwrap();
        let mut periodic = [true; 3];
        periodic[axis] = false;
        let mut state = State::new_with_periodic_axes(
            grid.clone(),
            MaterialPair::new(fluid, fluid),
            &vec![1.; grid.cell_len()],
            periodic,
            LIMIT,
        )
        .unwrap();
        let end = OpenFace::Pressure {
            pressure_pa: 0.,
            inflow: Inflow {
                liquid_fraction: 1.,
                temperature_kelvin: 300.,
            },
        };
        state.open.0[axis] = [Some(end); 2];
        state.developed_axis = Some(axis);
        state
    }

    fn fill_component(state: &mut State, axis: Axis, value: impl Fn([usize; 3]) -> f64) {
        let d = axis.index();
        let [nx, ny, nz] = state.grid.face_counts(axis);
        for k in 0..nz {
            for j in 0..ny {
                for i in 0..nx {
                    let p = [i, j, k];
                    state.velocity[d][state.grid.face_unchecked(axis, p)] = value(p);
                }
            }
        }
        state
            .periodic
            .copy_seam(&state.grid, axis, &mut state.velocity[d]);
    }

    #[test]
    fn transverse_wave_decays_at_the_same_rate_on_both_ends_and_interior() {
        for axis in Axis::ALL {
            let d = axis.index();
            let b = (d + 1) % 3;
            let mut state = channel(d);
            let grid = state.grid.clone();
            fill_component(&mut state, axis, |p| [0., 1., 0., -1.][p[b] % 4]);
            let initial = state.velocity.clone();
            // A four-cell wavelength has discrete Laplacian eigenvalue -2/h².
            let rate = 2. * MU / (RHO * grid.spacing()[b].powi(2));
            let initial_energy = 0.25 * RHO * grid.cell_volume() * grid.cell_len() as f64;
            let mut workspace = Workspace::new(&grid, LIMIT).unwrap();
            let bound = workspace.assemble(&state, || false).unwrap();
            assert!(bound >= rate);
            assert!(matches!(
                workspace.apply(&mut state, 1.01 / bound, || false),
                Err(Error::ViscousStability { .. })
            ));
            assert_eq!(initial, state.velocity);
            let dt = 0.99 / bound;
            let factor = 1. - dt * rate;
            let report = workspace.apply(&mut state, dt, || false).unwrap();
            for (before, after) in initial
                .iter()
                .flatten()
                .zip(state.velocity.iter().flatten())
            {
                assert!((after - factor * before).abs() < 1e-14);
            }
            assert_eq!(report.kinetic_before, initial_energy);
            assert!((report.kinetic_after - initial_energy * factor * factor).abs() < 1e-12);
            assert!((report.dissipation - 2. * rate * initial_energy).abs() < 1e-12);
            assert_eq!(report.prescribed_work_j, 0.);
        }
    }

    #[test]
    fn both_operators_reproduce_the_interior_force_on_quadratic_fields() {
        // u_d = x_d sum(x) + q_d |x|² has Laplacian 2 + 6 q_d and
        // gradient of divergence 4 + 2 q_d. All differences on this
        // interior stencil are exact for quadratics.
        let mut state = channel(0);
        let grid = state.grid.clone();
        let q = [1., 2., 3.];
        for axis in Axis::ALL {
            let d = axis.index();
            fill_component(&mut state, axis, |p| {
                let x = grid.face_position(axis, p).unwrap();
                x[d] * x.iter().sum::<f64>() + q[d] * x.map(|v| v * v).iter().sum::<f64>()
            });
        }
        let mut workspace = Workspace::new(&grid, LIMIT).unwrap();
        for selected in [Some(0), None] {
            state.developed_axis = selected;
            workspace.assemble(&state, || false).unwrap();
            for axis in Axis::ALL {
                let d = axis.index();
                let force = -workspace.ku[d][grid.face_unchecked(axis, [2; 3])];
                let expected = MU * grid.cell_volume() * (6. + 8. * q[d]);
                assert!((force - expected).abs() < 1e-13);
            }
        }
    }
}
