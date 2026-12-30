//! Speeds of the last step, which center the transport of momentum in time.
//!
//! The speed that a face passes on belongs to the middle of the step. Taking
//! the fluid to drift with its own speed alone damps every vortex, because
//! there the pressure turns the fluid and nothing changes at a fixed place.
//! The change over the last step holds both effects.
use super::{Axis, Error, State, checked};
use crate::voxel_material::{
    allocate,
    ordered::{fill, in_blocks},
};

pub(in crate::voxel_material) struct History {
    /// Speeds in the last accepted step and in the present attempt. NaN for
    /// a face without fluid.
    speeds: [[Vec<f64>; 3]; 2],
    /// Their time steps. Zero before the first step.
    steps: [f64; 2],
    /// Expected change of the faces of one axis over half of a step.
    pub shift: Vec<f64>,
}

impl History {
    pub fn new(state: &State) -> Result<Self, Error> {
        let grid = state.geometry();
        let faces = || -> Result<[Vec<f64>; 3], Error> {
            let [x, y, z] = Axis::ALL.map(|axis| allocate(grid.face_len(axis)));
            Ok([x?, y?, z?])
        };
        let lengths = Axis::ALL.map(|axis| grid.face_len(axis));
        Ok(Self {
            speeds: [faces()?, faces()?],
            steps: [0.; 2],
            shift: allocate(lengths.into_iter().max().unwrap_or(0))?,
        })
    }

    /// Memory that [Self::new] asks for.
    pub fn bytes(state: &State) -> usize {
        let grid = state.geometry();
        let lengths = Axis::ALL.map(|axis| grid.face_len(axis));
        let widest = lengths.into_iter().max().unwrap_or(0);
        (2 * lengths.iter().sum::<usize>() + widest) * size_of::<f64>()
    }

    pub fn allocated_bytes(&self) -> usize {
        let fields = self.speeds.iter().flatten().chain([&self.shift]);
        fields.map(Vec::capacity).sum::<usize>() * size_of::<f64>()
    }

    /// The present attempt becomes the last step.
    pub fn accept(&mut self) {
        self.speeds.swap(0, 1);
        self.steps.swap(0, 1);
    }

    pub fn record(
        &mut self,
        state: &State,
        velocity: &[Vec<f64>; 3],
        dt: f64,
        mut cancel: impl FnMut() -> bool,
    ) -> Result<(), Error> {
        self.steps[1] = dt;
        for (axis, (out, speeds)) in Axis::ALL
            .into_iter()
            .zip(self.speeds[1].iter_mut().zip(velocity))
        {
            let [nx, ny, _] = state.geometry().face_counts(axis);
            fill(out, &mut cancel, |i| {
                let open = state.face_active(axis, [i % nx, i / nx % ny, i / (nx * ny)]);
                Ok(if open { speeds[i] } else { f64::NAN })
            })?;
        }
        Ok(())
    }

    /// Write the changes for the faces of an axis to `shift`. A face that had
    /// no fluid has none.
    pub fn center(
        &self,
        axis: Axis,
        shift: &mut Vec<f64>,
        mut cancel: impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let [old, new] = self.speeds.each_ref().map(|v| v[axis.index()].as_slice());
        shift.resize(new.len(), 0.); // within its capacity
        let [last, dt] = self.steps;
        if last == 0. {
            shift.fill(0.);
            return Ok(());
        }
        let half = checked(0.5 * (dt / last))?;
        in_blocks(
            shift,
            &mut vec![(); new.len()], // takes no memory
            &mut cancel,
            || (),
            |(), i, shift, ()| {
                let change = half * (new[i] - old[i]);
                *shift = if change.is_finite() { change } else { 0. };
                Ok(())
            },
            |()| Ok(()),
        )
    }
}
