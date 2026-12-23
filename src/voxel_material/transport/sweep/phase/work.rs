//! Sparse scratch beside the MAC fields already reserved for the trial.
use super::{Budget, Error, Face, Graph, State, TransportWorkspace, checked, scalar};
use crate::cut_cell::MAX_PARTS;

type Result<T> = std::result::Result<T, Error>;
#[derive(Default, Clone, Copy)]
struct Child {
    fraction: f64,
    marker: f64,
}

pub(in crate::voxel_material::transport::sweep) struct Work {
    n: usize,
    extra: Vec<Child>,
    traces: Vec<f64>,
}

impl Graph<'_> {
    pub(super) fn volumes(&self, state: &State, next: &State, i: usize) -> (f64, f64) {
        if i < self.n {
            if self.separated.binary_search(&i).is_ok() {
                return (0., 0.);
            }
            return (state.wet_volume(i), next.wet_volume(i));
        }
        let k = i - self.n;
        let parts = self.parts.as_ref().expect("fragment row has geometry");
        (
            parts.old.geometry.cells()[k / MAX_PARTS].volume_m3[k % MAX_PARTS],
            parts.end.cells()[k / MAX_PARTS].volume_m3[k % MAX_PARTS],
        )
    }
    pub(super) fn initial(&self, state: &State, i: usize) -> f64 {
        if i < self.n {
            return state.liquid_fraction()[i];
        }
        let k = i - self.n;
        self.parts
            .as_ref()
            .expect("fragment row has geometry")
            .old
            .fraction[k / MAX_PARTS][k % MAX_PARTS]
    }
}

impl Work {
    pub(in crate::voxel_material::transport::sweep) fn new(
        graph: &Graph<'_>,
        budget: &mut Budget,
    ) -> Result<Self> {
        Ok(Self {
            n: graph.n,
            extra: budget.filled(graph.len() - graph.n, Child::default())?,
            traces: budget.filled(graph.panels.len(), 0.)?,
        })
    }

    pub(super) fn mark(&mut self, flags: &mut [f64], i: usize, b: bool) {
        self.set_marker(flags, i, f64::from(b));
    }
    pub(super) fn set_marker(&mut self, flags: &mut [f64], i: usize, value: f64) {
        if i < self.n {
            flags[i] = value
        } else {
            self.extra[i - self.n].marker = value
        }
    }
    pub(super) fn implicit(&self, flags: &[f64], i: usize) -> bool {
        self.marker(flags, i) != 0.
    }
    pub(super) fn marker(&self, flags: &[f64], i: usize) -> f64 {
        if i < self.n {
            flags[i]
        } else {
            self.extra[i - self.n].marker
        }
    }
    pub(super) fn get(&self, next: &State, i: usize) -> f64 {
        if i < self.n {
            next.liquid_fraction[i]
        } else {
            self.extra[i - self.n].fraction
        }
    }
    pub(super) fn set(&mut self, next: &mut State, i: usize, value: f64) {
        if i < self.n {
            next.liquid_fraction[i] = value;
        } else {
            self.extra[i - self.n].fraction = value;
        }
    }
    pub(super) fn trace(&self, next: &State, a: Face) -> f64 {
        if let Some(k) = a.patch {
            self.traces[k]
        } else {
            next.velocity[a.axis.index()][a.index]
        }
    }
    pub(super) fn store(&mut self, next: &mut State, a: Face, value: f64) {
        if let Some(k) = a.patch {
            self.traces[k] = value;
        } else {
            next.velocity[a.axis.index()][a.index] = value;
        }
    }

    // Opposite velocities on the two pieces of a face can produce
    // zero net volume and nonzero liquid transfer. Merge the conserved
    // rates only after advecting each side with its own donor.
    pub(super) fn merge(
        self,
        graph: &mut Graph<'_>,
        state: &State,
        next: &mut State,
        w: &mut TransportWorkspace,
    ) -> Result<()> {
        let Some(parts) = &mut graph.parts else {
            return Ok(());
        };
        for (i, c) in parts.end.cells().iter().enumerate() {
            let values = std::array::from_fn(|p| self.extra[i * MAX_PARTS + p].fraction);
            parts.fraction[i] = values;
            next.liquid_fraction[c.cell] =
                crate::voxel_material::moving::fragments::mean_fraction(c, values)?;
            if let Some(rows) = parts.tag.as_deref() {
                let (_, output) = w.gas_tag.as_mut().ok_or(Error::GeometryMismatch)?.levels();
                output[c.cell] = crate::voxel_material::moving::fragments::mean_tag(
                    c,
                    values,
                    rows[i],
                    next.liquid_fraction[c.cell],
                );
            }
        }
        graph.merge_rates(&mut w.q)?;
        graph.reset_affected(&mut w.h);
        graph.reset_affected(&mut w.j);
        for (p, trace) in graph.panels.iter().zip(self.traces) {
            if let Some(i) = p.face {
                let d = p.axis.index();
                w.h[d][i] = scalar(w.h[d][i] + p.rate * trace)?;
                w.j[d][i] = checked(w.j[d][i] + p.rate * state.materials.density(trace))?;
            }
        }
        Ok(())
    }
}
