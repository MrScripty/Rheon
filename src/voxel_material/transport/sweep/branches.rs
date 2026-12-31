//! The sparse part of the interval graph. IDs below N address real
//! Cartesian cells. Each partitioned cell has MAX_PARTS consecutive
//! slots. A Cartesian row with child controls is only a view.
use super::{Axis, Error, MovingTransportReport, State, checked, coordinate, roundoff};
use crate::{
    cut_cell::{
        MAX_PARTS,
        fragments::{FragmentGeometry, FragmentOwner},
    },
    voxel_material::{
        moving::fragments::{Budget, Fragments, Interval},
        pressure::FragmentFlow,
    },
};

type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy)]
pub(super) struct Panel {
    pub axis: Axis,
    pub face: Option<usize>,
    pub nodes: [usize; 2],
    pub rate: f64,
    pub speed: f64,
    area: f64,
}

#[derive(Clone, Copy, Default)]
struct Incident {
    owner: usize,
    patch: usize,
    high: bool,
}

#[derive(Clone, Copy, Default)]
struct Node {
    imbalance: f64,
    parent: Option<usize>,
    attached: bool,
    volume: f64,
}

pub(super) struct Parts<'a> {
    pub old: &'a Fragments,
    pub end: &'a FragmentGeometry,
    pub fraction: &'a mut [[f64; MAX_PARTS]],
    pub tag: Option<&'a mut [[f64; MAX_PARTS]]>,
}

pub(super) struct Graph<'a> {
    pub n: usize,
    pub parts: Option<Parts<'a>>,
    pub separated: Vec<usize>,
    pub panels: Vec<Panel>,
    incident: Vec<Incident>,
}

impl<'a> Graph<'a> {
    pub fn new(
        state: &State,
        split: Option<(&'a mut Interval, &[FragmentFlow])>,
        budget: &mut Budget,
    ) -> Result<Self> {
        let n = state.geometry().cell_len();
        let Some((sweep, patches)) = split else {
            return Ok(Self {
                n,
                parts: None,
                separated: vec![],
                panels: vec![],
                incident: vec![],
            });
        };
        let old = &sweep.old;
        let end = &sweep.next.geometry;
        let cells = old.geometry.cells();
        let mut separated = budget.filled(cells.len(), 0)?;
        for (slot, cell) in separated.iter_mut().zip(cells) {
            *slot = cell.cell;
        }
        separated.sort_unstable();
        let id = |owner: FragmentOwner| -> Result<usize> {
            match cells.binary_search_by_key(&owner.cell, |c| c.cell) {
                Ok(i) if owner.part < cells[i].parts => Ok(n + MAX_PARTS * i + owner.part),
                Err(_) if owner.part == 0 => Ok(owner.cell),
                _ => Err(Error::GeometryMismatch),
            }
        };
        let faces = old.geometry.faces();
        let links = old.geometry.links();
        if patches.len() != faces.len() + links.len()
            || faces.len() != end.faces().len()
            || links.len() != end.links().len()
            || cells.len() != end.cells().len()
        {
            return Err(Error::GeometryMismatch);
        }
        let mut panels = budget.filled(
            patches.len(),
            Panel {
                axis: Axis::X,
                face: None,
                nodes: [0; 2],
                rate: 0.,
                speed: 0.,
                area: 0.,
            },
        )?;
        for (j, (f, g)) in faces.iter().zip(end.faces()).enumerate() {
            if f.axis != g.axis || f.face != g.face || f.low != g.low || f.high != g.high {
                return Err(Error::GeometryMismatch);
            }
            panels[j] = Panel {
                axis: f.axis,
                face: Some(f.face),
                nodes: [id(f.low)?, id(f.high)?],
                rate: patches[j].rate_m3_s,
                speed: patches[j].velocity_m_s,
                area: 0.5 * (f.area_m2 + g.area_m2),
            };
        }
        for (j, (f, g)) in links.iter().zip(end.links()).enumerate() {
            let k = j + faces.len();
            if f.cell != g.cell || f.axis != g.axis || f.parts != g.parts {
                return Err(Error::GeometryMismatch);
            }
            let low = id(FragmentOwner {
                cell: f.cell,
                part: 0,
            })?;
            panels[k] = Panel {
                axis: f.axis,
                face: None,
                nodes: f.parts.map(|k| low + k),
                rate: patches[k].rate_m3_s,
                speed: patches[k].velocity_m_s,
                area: 0.5 * (f.area_m2 + g.area_m2),
            };
        }
        let mut incident = budget.filled(2 * panels.len(), Incident::default())?;
        for (j, panel) in panels.iter().enumerate() {
            for side in [0, 1] {
                incident[2 * j + side] = Incident {
                    owner: panel.nodes[side],
                    patch: j,
                    high: side == 0,
                };
            }
        }
        incident.sort_unstable_by_key(|a| (a.owner, a.patch));
        Ok(Self {
            n,
            parts: Some(Parts {
                old,
                end,
                fraction: &mut sweep.next.fraction,
                tag: sweep.next.tag.as_deref_mut(),
            }),
            separated,
            panels,
            incident,
        })
    }

    pub fn len(&self) -> usize {
        self.n + MAX_PARTS * self.separated.len()
    }

    pub fn contacts(&self, owner: usize) -> impl Iterator<Item = (usize, Panel, bool)> + '_ {
        let first = self.incident.partition_point(|a| a.owner < owner);
        self.incident[first..]
            .iter()
            .take_while(move |a| a.owner == owner)
            .map(|a| (a.patch, self.panels[a.patch], a.high))
    }

    /// Voxels in a range that have patches or separate parts.
    pub fn touched(&self, cells: std::ops::Range<usize>) -> impl Iterator<Item = usize> + '_ {
        let first = self.incident.partition_point(|a| a.owner < cells.start);
        let split = self.separated.partition_point(|&i| i < cells.start);
        let owners = self.incident[first..].iter().map(|a| a.owner);
        let end = cells.end;
        owners.take_while(move |&i| i < end).chain(
            self.separated[split..]
                .iter()
                .copied()
                .take_while(move |&i| i < end),
        )
    }

    pub fn reset_affected(&self, values: &mut [Vec<f64>; 3]) {
        for p in &self.panels {
            if let Some(i) = p.face {
                values[p.axis.index()][i] = 0.;
            }
        }
    }

    pub fn merge_rates(&self, values: &mut [Vec<f64>; 3]) -> Result<()> {
        self.reset_affected(values);
        for p in &self.panels {
            if let Some(i) = p.face {
                let rate = &mut values[p.axis.index()][i];
                *rate = checked(*rate + p.rate)?;
            }
        }
        Ok(())
    }

    /// Voxel of a node.
    pub fn cell(&self, node: usize) -> usize {
        match &self.parts {
            Some(parts) if node >= self.n => {
                parts.old.geometry.cells()[(node - self.n) / MAX_PARTS].cell
            }
            _ => node,
        }
    }

    // First close the short fragment branches toward the unsplit bulk.
    // Prefer a large, direct opening. The remaining BFS cannot disturb a
    // subface. No roundoff correction ever crosses solid or a closed link.
    pub fn close(
        &mut self,
        dt: f64,
        state: &State,
        budget: &mut Budget,
        report: &mut MovingTransportReport,
    ) -> Result<()> {
        let Some(parts) = &self.parts else {
            return Ok(());
        };
        let old = parts.old.geometry.cells();
        let end = parts.end.cells();
        let count = old.len() * MAX_PARTS;
        let mut nodes = budget.filled(count, Node::default())?;
        let mut order = budget.filled(count, 0usize)?;
        let mut active = 0;
        report.split_cells = end.iter().filter(|c| c.is_split).count();
        for (j, node) in nodes.iter_mut().enumerate() {
            let (a, b) = (
                old[j / MAX_PARTS].volume_m3[j % MAX_PARTS],
                end[j / MAX_PARTS].volume_m3[j % MAX_PARTS],
            );
            // The flows are real, and so must the volumes be.
            let size = state.size(coordinate(state.geometry(), old[j / MAX_PARTS].cell));
            node.volume = size * (a + b);
            if node.volume == 0. {
                continue;
            }
            active += 1;
            node.imbalance = checked(size * (b - a) / dt)?;
            for (_, p, high) in self.contacts(self.n + j) {
                node.imbalance = checked(node.imbalance + if high { p.rate } else { -p.rate })?;
            }
        }
        let mut found = 0;
        while found < active {
            let prior = found;
            for j in 0..count {
                if nodes[j].attached || nodes[j].volume == 0. {
                    continue;
                }
                let mut area = 0.;
                for (k, p, high) in self.contacts(self.n + j) {
                    let other = p.nodes[usize::from(high)];
                    if (other < self.n || nodes[other - self.n].attached) && p.area > area {
                        nodes[j].parent = Some(k);
                        area = p.area;
                    }
                }
                if nodes[j].parent.is_some() {
                    nodes[j].attached = true;
                    order[found] = j;
                    found += 1;
                }
            }
            if found == prior {
                return Err(Error::DisconnectedFluid);
            }
        }
        let cap = nodes.iter().map(|r| r.imbalance.abs()).sum::<f64>()
            + roundoff(64, state.geometry().cell_volume() / dt)?;
        for &j in order[..found].iter().rev() {
            let node = nodes[j];
            let edge = &mut self.panels[node.parent.ok_or(Error::DisconnectedFluid)?];
            let high = edge.nodes[0] == self.n + j;
            let other = edge.nodes[usize::from(high)];
            if node.imbalance.abs() > cap {
                return Err(Error::Balance {
                    stage: "fragment flux correction",
                    actual: node.imbalance.abs(),
                    budget: cap,
                });
            }
            report.max_flux_correction_m3_s =
                report.max_flux_correction_m3_s.max(node.imbalance.abs());
            edge.rate = checked(
                edge.rate
                    + if high {
                        -node.imbalance
                    } else {
                        node.imbalance
                    },
            )?;
            if other >= self.n {
                nodes[other - self.n].imbalance =
                    checked(nodes[other - self.n].imbalance + node.imbalance)?;
            }
        }
        for j in 0..count {
            let size = state.size(coordinate(state.geometry(), old[j / MAX_PARTS].cell));
            let change = size
                * (end[j / MAX_PARTS].volume_m3[j % MAX_PARTS]
                    - old[j / MAX_PARTS].volume_m3[j % MAX_PARTS]);
            let mut out = 0.;
            let mut scale = nodes[j].volume;
            for (_, p, high) in self.contacts(self.n + j) {
                out += if high { p.rate } else { -p.rate };
                scale += dt * p.rate.abs();
            }
            let actual = checked(change + dt * out)?.abs();
            let allowance = roundoff(128, scale)?;
            if actual > allowance {
                return Err(Error::Balance {
                    stage: "fragment closure",
                    actual,
                    budget: allowance,
                });
            }
            report.max_fragment_error_m3 = report.max_fragment_error_m3.max(actual);
        }
        budget.used -= nodes.capacity() * size_of::<Node>() + order.capacity() * size_of::<usize>();
        Ok(())
    }
}
