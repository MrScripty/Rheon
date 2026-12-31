//! Immutable staggered trace on a single stationary velocity inlet.
//! One set of planes is shared by trial and accepted states.
use super::{
    VoxelMaterialError as Error, VoxelMaterialState as State, allocate, capacity, check_limit,
    checked,
};
use crate::{
    Axis, GridGeometry,
    operator::{PrescribedPlane, plane_index},
};

pub(super) struct Profile {
    axis: Axis,
    side: usize,
    values: [Vec<f64>; 3],
    /// Liquid fraction of the fluid outside, if it differs from the opening.
    fraction: Option<Vec<f64>>,
    pub(super) bytes: usize,
}

impl Profile {
    /// Speeds and liquid fractions that hold for one time. Fluid may leave
    /// through a part of the inlet, as below the trough of a wave.
    pub(super) fn changing(
        (axis, side): (Axis, usize),
        values: [Vec<f64>; 3],
        fraction: Vec<f64>,
    ) -> Result<Self, Error> {
        let bytes = capacity(values.iter().chain([&fraction]))?;
        Ok(Self {
            axis,
            side,
            values,
            fraction: Some(fraction),
            bytes,
        })
    }

    pub(super) fn new(
        field: &State,
        axis: Axis,
        side: usize,
        mut tangent: impl FnMut(Axis, [usize; 3]) -> f64,
        allocated: usize,
        limit: usize,
    ) -> Result<Self, Error> {
        let grid = field.geometry();
        let d = axis.index();
        let a = (d + 1) % 3;
        let b = (d + 2) % 3;
        let n = grid.counts();
        let lengths = Axis::ALL.map(|component| {
            let dims = grid.face_counts(component);
            dims[a] * dims[b]
        });
        let check = |bytes| {
            check_limit(
                allocated
                    .checked_add(bytes)
                    .ok_or(Error::CapacityOverflow)?,
                limit,
            )
        };
        check(lengths.iter().sum::<usize>() * size_of::<f64>())?;
        let mut values = [
            allocate(lengths[0])?,
            allocate(lengths[1])?,
            allocate(lengths[2])?,
        ];
        let bytes = capacity(values.iter())?;
        check(bytes)?;
        let mut positive_flux = false;
        for component in Axis::ALL {
            let c = component.index();
            let dims = grid.face_counts(component);
            let mut p = [0; 3];
            p[d] = side * n[d];
            for j in 0..dims[b] {
                p[b] = j;
                for i in 0..dims[a] {
                    p[a] = i;
                    let index = plane_index(d, p, dims);
                    values[c][index] = if c == d {
                        let u = field.velocity(axis)[grid.face_unchecked(axis, p)];
                        if (side == 0 && u < 0.) || (side == 1 && u > 0.) {
                            return Err(Error::InvalidSettings);
                        }
                        positive_flux |= u != 0.;
                        u
                    } else if field.periodic.0[c] && p[c] == n[c] {
                        let mut q = p;
                        q[c] = 0;
                        values[c][plane_index(d, q, dims)]
                    } else {
                        let u = checked(tangent(component, p))?;
                        let mut panel = p;
                        panel[d] = side * (n[d] - 1);
                        if u != 0.
                            && field
                                .solid()
                                .is_some_and(|solid| solid.blocks_face(component, panel))
                        {
                            return Err(Error::InvalidSettings);
                        }
                        if !field.periodic.0[c]
                            && let Some(edge) = super::boundary::face_side(p[c], n[c])
                            && field.open.0[c][edge].is_none()
                            && u != 0.
                        {
                            return Err(Error::InvalidSettings);
                        }
                        u
                    };
                }
            }
        }
        if !positive_flux {
            return Err(Error::InvalidSettings);
        }
        Ok(Self {
            axis,
            side,
            values,
            fraction: None,
            bytes,
        })
    }

    pub(super) fn normal_plane(&self) -> PrescribedPlane<'_> {
        PrescribedPlane {
            axis: self.axis,
            side: self.side,
            values: &self.values[self.axis.index()],
        }
    }

    fn speed(&self, grid: &GridGeometry, component: Axis, p: [usize; 3]) -> f64 {
        self.values[component.index()]
            [plane_index(self.axis.index(), p, grid.face_counts(component))]
    }
}

impl State {
    /// Liquid fraction outside of a face on an open end of axis `d`, if it
    /// differs from that of the opening.
    pub(crate) fn fraction_outside(&self, d: usize, high: bool, p: [usize; 3]) -> Option<f64> {
        if let Some(profile) = &self.inlet
            && profile.axis.index() == d
            && (profile.side == 1) == high
            && let Some(fraction) = &profile.fraction
        {
            return Some(fraction[plane_index(d, p, self.grid.counts())]);
        }
        let outside = self.outside[d][usize::from(high)].as_ref()?;
        Some(outside.at(d, high, p).0)
    }

    /// Inlet with a fixed spatial velocity profile, as (axis, high side).
    pub fn profiled_inlet(&self) -> Option<(Axis, bool)> {
        self.inlet
            .as_ref()
            .map(|profile| (profile.axis, profile.side == 1))
    }

    pub(super) fn prescribed_normal(&self, axis: Axis, side: usize, p: [usize; 3]) -> Option<f64> {
        if let Some(profile) = &self.inlet
            && profile.axis == axis
            && profile.side == side
        {
            return Some(profile.speed(&self.grid, axis, p));
        }
        let speed = self.open.0[axis.index()][side]?.prescribed_speed(side)?;
        Some(
            if self.solid().is_some_and(|solid| solid.blocks_face(axis, p)) {
                0.
            } else {
                speed
            },
        )
    }

    pub(super) fn inlet_tangent(
        &self,
        axis: Axis,
        side: usize,
        component: Axis,
        p: [usize; 3],
    ) -> f64 {
        self.inlet
            .as_ref()
            .filter(|profile| profile.axis == axis && profile.side == side)
            .map_or(0., |profile| profile.speed(&self.grid, component, p))
    }
}
