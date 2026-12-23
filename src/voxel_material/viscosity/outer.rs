//! Two full slab averages determine a no-slip quadratic at the outer wall.
//! On a cubic grid, let k = μV/h², a = near speed, δ = next speed − a.
//! This adds k(3a − δ/2) to the first row only. The action on the fluid
//! is the negative of the load reported on the wall.
//!
//! Denote all non-outer dissipation by B, A = Σka², H = Σkδ², C = Σkaδ.
//! Write δ as the mixed strain times h minus the tangential difference
//! of first interior normal speeds (up to reflections). Each mixed edge
//! occurs at most twice. Each such normal speed touches at most four
//! tangential differences and contributes 2k v² to normal dissipation.
//! Thus H ≤ 4 B_mixed + 8 B_normal ≤ 8 B, using (x−y)² ≤ 2(x²+y²).
//!
//! Keep the original half-cell strain transpose for the bound. Replacing
//! a by 1.5a − δ/4 on its input reproduces the nonsymmetric force.
//! The squared strain input norm is B + 4.5 A − 1.5 C + H/8, at most
//! 3 times D = B + 3A − C/2, the actual dissipation. If L bounds the
//! original mass-normalized symmetric operator, ||K u||²_(M⁻¹) ≤ 3 L D.
//! This proof includes all three components, corners and periodic seams.
use super::{
    Axis, MaterialViscosityWorkspace as Workspace, VoxelMaterialError as Error,
    VoxelMaterialState as State, checked, divide, face_mass, lower_plane, multiply,
    panel_stiffness, upper,
};

impl Workspace {
    /// The forcing wrapper fixes the geometry, phase and stationary walls.
    /// Check the support of every mixed edge used in the bound once.
    pub(in crate::voxel_material) fn enable_quadratic_outer_walls(
        &mut self,
        state: &State,
    ) -> Result<(), Error> {
        let grid = state.geometry();
        let h = grid.spacing();
        let n = grid.counts();
        if state.generation() != 0
            || h != [h[0]; 3]
            || !state.no_slip_walls.0.iter().flatten().any(|&w| w)
        {
            return Err(Error::InvalidSettings);
        }
        for normal in Axis::ALL {
            let d = normal.index();
            for (side, enabled) in state.no_slip_walls.0[d].into_iter().enumerate() {
                if !enabled {
                    continue;
                }
                for mut p in lower_plane(grid, d) {
                    p[d] = if side == 0 { 1 } else { n[d] - 1 };
                    if !state.face_active(normal, p) {
                        return Err(Error::InvalidSettings);
                    }
                    for layer in 0..2 {
                        p[d] = if side == 0 { layer } else { n[d] - 1 - layer };
                        if state.wet_volume(grid.cell_unchecked(p)) != grid.cell_volume() {
                            return Err(Error::InvalidSettings);
                        }
                        for axis in Axis::ALL {
                            let a = axis.index();
                            if a != d
                                && state.periodic.active_face(a, p[a], n[a])
                                && !state.face_active(axis, p)
                            {
                                return Err(Error::InvalidSettings);
                            }
                        }
                    }
                }
            }
        }
        self.quadratic_outer = true;
        Ok(())
    }

    pub(super) fn assemble_quadratic_outer(
        &mut self,
        state: &State,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let grid = state.geometry();
        let n = grid.counts();
        // Recheck the coefficient after transport. The mixed-edge proof
        // uses the same viscosity on both layers and both sides of a face.
        let mu = |p| {
            state
                .materials
                .viscosity(state.liquid_fraction[grid.cell_unchecked(p)])
        };
        let reference = mu([0; 3]);
        for normal in Axis::ALL {
            let d = normal.index();
            for (side, enabled) in state.no_slip_walls.0[d].into_iter().enumerate() {
                if !enabled {
                    continue;
                }
                for mut p in lower_plane(grid, d) {
                    if cancelled() {
                        return Err(Error::Cancelled);
                    }
                    p[d] = side * (n[d] - 1);
                    let mut q = p;
                    q[d] = if side == 0 { 1 } else { n[d] - 2 };
                    if mu(p) != reference || mu(q) != reference {
                        return Err(Error::InvalidSettings);
                    }
                    let k = panel_stiffness(state, normal, p)?;
                    if k == 0. {
                        continue;
                    }
                    // One free face owns two adjoining half-panels. Omit
                    // fixed zero tangents and count a periodic seam once.
                    for axis in Axis::ALL {
                        let a = axis.index();
                        if d == a || !state.periodic.active_face(a, p[a], n[a]) {
                            continue;
                        }
                        let i = grid.face_unchecked(axis, p);
                        let near = state.velocity[a][i];
                        let next = state.velocity[a][grid.face_unchecked(axis, q)];
                        let first = multiply(3.5, near)?;
                        let second = multiply(0.5, next)?;
                        let slope = checked(first - second)?;
                        let force = multiply(k, slope)?;
                        self.ku[a][i] = checked(self.ku[a][i] + force)?;
                        let total = &mut self.domain_wall_force_n[d][side][a];
                        *total = checked(*total + force)?;
                        // The wall term can have either sign. Its sum with
                        // bulk strain is dissipative. Retain the cross term.
                        let power = self.power_roundoff.weighted_product(k, near, slope)?;
                        self.dissipation = checked(self.dissipation + power)?;
                        let absolute = upper(first.abs() + second.abs())?;
                        let scale = self.power_roundoff.square(k, absolute, true)?;
                        self.strain_work_scale = upper(self.strain_work_scale + scale)?;
                        let mass = face_mass(state, state.liquid_fraction(), axis, p)?;
                        let rate = upper(divide(multiply(2., k)?, mass)?)?;
                        self.row_bound[a][i] = upper(self.row_bound[a][i] + rate)?;
                    }
                }
            }
        }
        if self.dissipation < 0. {
            return Err(Error::ArithmeticFailure);
        }
        Ok(())
    }
}
