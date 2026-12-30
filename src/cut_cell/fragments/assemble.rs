//! Publish sparse controls and one list of shared patches. Cell, Cartesian
//! face and internal link slots remain in the same order at every pose.
use super::integral::Integral;
use super::layout::MAX_BOXES;
use super::{
    Axis, Bounds, Budget, CutCellGeometry, Error, FragmentCell, FragmentFace, FragmentGeometry,
    FragmentLayout, FragmentLink, FragmentOwner, FragmentWall, MAX_PARTS, Point, ROUND, Result,
    Scale, Separator, Source,
};
use crate::cut_cell::coordinate;
use std::array;

struct Pose<'a> {
    cut: &'a CutCellGeometry,
    source: &'a Source,
    scale: Scale,
    adaptive: &'a [super::Partition],
}

impl Pose<'_> {
    fn world(&self, p: [usize; 3], q: Point) -> Point {
        self.scale.world(array::from_fn(|d| p[d] as f64 + q[d]))
    }
}

impl FragmentLayout {
    pub(crate) fn at(&self, cut: &CutCellGeometry, limit: usize) -> Result<FragmentGeometry> {
        if cut.geometry() != &self.grid {
            return Err(Error::UnsupportedGrid);
        }
        let source = cut.fragments();
        for split in &source.splits {
            if self
                .cuts
                .binary_search_by_key(&split.cell, |s| s.cell)
                .is_err()
            {
                return Err(Error::UnresolvedCell { cell: split.cell });
            }
        }
        let pose = Pose {
            cut,
            source,
            scale: Scale::new(&self.grid)?,
            adaptive: &self.adaptive,
        };
        let mut result = FragmentGeometry {
            grid: self.grid.clone(),
            cut: cut.clone(),
            partitions: Vec::new(),
            cells: Vec::new(),
            faces: Vec::new(),
            links: Vec::new(),
            walls: Vec::new(),
        };
        let mut budget = Budget { used: 0, limit };
        budget.reserve(&mut result.cells, self.cuts.len())?;
        budget.reserve(&mut result.partitions, self.cuts.len())?;
        budget.reserve(&mut result.links, self.cuts.len())?;
        for split in &self.cuts {
            result.add_cell(&pose, split, &mut budget)?;
        }
        for i in 0..self.cuts.len() {
            result.add_faces(&pose, i, &mut budget)?;
        }
        debug_assert_eq!(budget.used, result.allocated_bytes());
        Ok(result)
    }
}

impl FragmentGeometry {
    /// Window in cell coordinates used by the swept-triangle quadrature.
    /// Both poses must have been assembled from one fixed layout.
    pub(crate) fn fixed_patch(&self, index: usize) -> Result<super::Patch> {
        if let Some(face) = self.faces.get(index) {
            let mut bounds = Bounds::CELL;
            for (owner, side, index) in [(face.low, 1, 0), (face.high, 0, 1)] {
                let row = self
                    .cells
                    .binary_search_by_key(&owner.cell, |c| c.cell)
                    .ok();
                let index = usize::from(face.boxes[index]);
                if !self.restrict_face(&mut bounds, face.axis, row, index, side) {
                    return Err(Error::UnresolvedCell { cell: owner.cell });
                }
            }
            Ok(super::Patch {
                axis: face.axis,
                p: coordinate(self.grid.face_counts(face.axis), face.face),
                at: 0.,
                lo: bounds.lo,
                hi: bounds.hi,
            })
        } else {
            let i = index - self.faces.len();
            let link = self.links.get(i).ok_or(Error::UnsupportedGrid)?;
            let row = self
                .cells
                .binary_search_by_key(&link.cell, |c| c.cell)
                .map_err(|_| Error::UnresolvedCell { cell: link.cell })?;
            let (axis, at, bounds) = self.partitions[row]
                .window(link.boxes.map(usize::from))
                .ok_or(Error::UnresolvedCell { cell: link.cell })?;
            Ok(super::Patch {
                axis,
                p: coordinate(self.grid.counts(), link.cell),
                at,
                lo: bounds.lo,
                hi: bounds.hi,
            })
        }
    }

    fn add_cell(&mut self, pose: &Pose<'_>, split: &Separator, budget: &mut Budget) -> Result<()> {
        let cell = split.cell;
        let p = coordinate(self.grid.counts(), cell);
        let column = pose.source.local(pose.cut.source_mesh(), &pose.scale, p)?;
        let partition = split.controls(pose.source, pose.adaptive)?;
        let is_split = pose.source.find(cell).is_some();
        let full = self.grid.cell_volume();
        let mut volumes = [0.; MAX_PARTS];
        let mut centers = [[0.; 3]; MAX_PARTS];
        let mut wet = [false; MAX_BOXES];
        let mut middle = [[0.; 3]; MAX_BOXES];
        for (index, &bounds) in partition.boxes[..partition.count].iter().enumerate() {
            let part = partition.part(index);
            let volume = column.volume(bounds)?;
            // A dry box has no fluid that could be divided.
            if volume.value > 0. && partition.proven(index) {
                column.check_part(bounds, cell)?;
            }
            let size = volume.value * full;
            middle[index] = volume.center();
            if volume.value == 0. {
                continue;
            }
            if !size.is_normal() || size <= 0. {
                return Err(Error::InsufficientPrecision);
            }
            wet[index] = true;
            // Volume-weighted mean over the boxes of this pocket.
            let sum = volumes[part] + size;
            centers[part] = if volumes[part] == 0. {
                middle[index]
            } else {
                let w = size / sum;
                array::from_fn(|d| centers[part][d] + w * (middle[index][d] - centers[part][d]))
            };
            volumes[part] = sum;
            let owner = FragmentOwner { cell, part };
            column.walls(bounds, |n, patch| {
                let area_vector_m2 = array::from_fn(|j| patch.value * n[j] * pose.scale.face[j]);
                if area_vector_m2 == [0.; 3] || area_vector_m2.iter().any(|a| !a.is_finite()) {
                    return Err(Error::InsufficientPrecision);
                }
                budget.push(
                    &mut self.walls,
                    FragmentWall {
                        owner,
                        centroid_m: pose.world(p, patch.center()),
                        area_vector_m2,
                    },
                )
            })?;
        }
        // Whole-cell quadrature fixes the sum. Apply roundoff only to
        // the largest part, retaining the direct integrals of thin wedges.
        let target = pose.cut.fluid_volumes()[cell];
        if target > 0. && volumes.iter().all(|&v| v == 0.) {
            // The whole voxel holds a sliver of the smallest volume. Give
            // it to the part with the largest opening.
            let mut widest = 0.;
            for (index, &bounds) in partition.boxes[..partition.count].iter().enumerate() {
                for axis in Axis::ALL {
                    let d = axis.index();
                    for at in [bounds.lo[d], bounds.hi[d]] {
                        if at != 0. && at != 1. {
                            continue;
                        }
                        let opening = column.aperture(bounds, axis, at)?;
                        if opening.value > widest {
                            widest = opening.value;
                            let part = partition.part(index);
                            volumes = [0.; MAX_PARTS];
                            volumes[part] = target;
                            centers[part] = opening.center();
                        }
                    }
                }
            }
        }
        let large =
            (1..partition.parts).fold(0, |i, j| if volumes[j] > volumes[i] { j } else { i });
        volumes[large] = residual(target, volumes.iter().sum(), volumes[large], full)?;
        for low in 0..partition.count {
            for high in 0..partition.count {
                let parts = [low, high].map(|i| partition.part(i));
                if parts[0] == parts[1] {
                    continue;
                }
                let Some((axis, at, bounds)) = partition.window([low, high]) else {
                    continue;
                };
                let d = axis.index();
                let through = column.aperture(bounds, axis, at)?;
                let both = wet[low] && wet[high];
                // An opening into a part without volume is closed.
                let open = through.value > 0. && both;
                if split.single_strip() && ((is_split && !both) || open != (!is_split && both)) {
                    return Err(Error::UnresolvedCell { cell });
                }
                let mut distance_m = pose.scale.h[d]
                    * if both {
                        middle[high][d] - middle[low][d]
                    } else {
                        (partition.boxes[high].hi[d] - partition.boxes[low].lo[d]) * 0.5
                    };
                if partition.count > partition.parts && both {
                    // The fluid of a whole pocket accelerates through this
                    // opening, not only the small boxes next to it.
                    let span = (0..3).fold(0f64, |s, k| {
                        s.hypot(pose.scale.h[k] * (centers[parts[1]][k] - centers[parts[0]][k]))
                    });
                    distance_m = distance_m.max(span);
                }
                if !distance_m.is_normal() || distance_m <= 0. {
                    return Err(Error::InsufficientPrecision);
                }
                let mut link_center = through.center();
                link_center[d] = at;
                budget.push(
                    &mut self.links,
                    FragmentLink {
                        cell,
                        parts,
                        boxes: [low as u8, high as u8],
                        axis,
                        distance_m,
                        area_m2: if open {
                            physical_area(through, pose.scale.face[d])?
                        } else {
                            0.
                        },
                        centroid_m: pose.world(p, link_center),
                    },
                )?;
            }
        }
        self.cells.push(FragmentCell {
            cell,
            face_start: 0,
            parts: partition.parts,
            volume_m3: volumes,
            centroid_m: centers.map(|q| pose.world(p, q)),
            is_split,
        });
        self.partitions.push(partition);
        Ok(())
    }

    fn add_faces(&mut self, pose: &Pose<'_>, index: usize, budget: &mut Budget) -> Result<()> {
        self.cells[index].face_start = self.faces.len();
        let cell = self.cells[index].cell;
        let counts = self.grid.counts();
        let p = coordinate(counts, cell);
        let column = pose.source.local(pose.cut.source_mesh(), &pose.scale, p)?;
        for axis in Axis::ALL {
            let d = axis.index();
            for side in 0..=1 {
                if p[d] + side == side * counts[d] {
                    if !pose.cut.crossed()[d][side] {
                        return Err(Error::ExteriorClearance);
                    }
                    // A closed wall of the tank.
                    continue;
                }
                let mut face_point = p;
                face_point[d] += side;
                let face = self.grid.face_unchecked(axis, face_point);
                let mut neighbor = p;
                neighbor[d] = p[d] + 2 * side - 1;
                let other = self.grid.cell_unchecked(neighbor);
                let adjacent = self.cells.binary_search_by_key(&other, |c| c.cell).ok();
                if adjacent.is_some() && side == 0 {
                    continue;
                }
                let mut owners = [(cell, Some(index)); 2];
                owners[side] = (other, adjacent);
                let start = self.faces.len();
                let mut sum = 0.;
                let mut closed = 0.;
                let mut largest = start;
                let [n, m] = owners.map(|(_, row)| row.map_or(1, |i| self.partitions[i].count));
                for low in 0..n {
                    for high in 0..m {
                        let mut bounds = Bounds::CELL;
                        if !self.restrict_face(&mut bounds, axis, owners[0].1, low, 1)
                            || !self.restrict_face(&mut bounds, axis, owners[1].1, high, 0)
                        {
                            continue;
                        }
                        let parts = [(owners[0].1, low), (owners[1].1, high)]
                            .map(|(row, index)| row.map_or(0, |i| self.partitions[i].part(index)));
                        let patch = column.aperture(bounds, axis, side as f64)?;
                        let mut area_m2 = physical_area(patch, pose.scale.face[d])?;
                        // The volume of a sliver can round to zero before its
                        // opening does. No step length changes this pose, so
                        // close the opening. The pressure solution sends the
                        // flow through the other openings.
                        let mut ends = owners.into_iter().zip(parts);
                        if ends.any(|((_, row), part)| {
                            row.is_some_and(|i| self.cells[i].volume_m3[part] == 0.)
                        }) {
                            closed += area_m2;
                            area_m2 = 0.;
                        }
                        let mut center = patch.center();
                        center[d] = side as f64;
                        budget.push(
                            &mut self.faces,
                            FragmentFace {
                                axis,
                                face,
                                low: FragmentOwner {
                                    cell: owners[0].0,
                                    part: parts[0],
                                },
                                high: FragmentOwner {
                                    cell: owners[1].0,
                                    part: parts[1],
                                },
                                boxes: [low as u8, high as u8],
                                area_m2,
                                centroid_m: pose.world(p, center),
                            },
                        )?;
                        if area_m2 > self.faces[largest].area_m2 {
                            largest = self.faces.len() - 1;
                        }
                        sum += area_m2;
                    }
                }
                let target = pose.cut.open_areas(axis)[face];
                let patch = self
                    .faces
                    .get_mut(largest)
                    .ok_or(Error::UnresolvedCell { cell })?;
                let area = residual(target, sum + closed, patch.area_m2, pose.scale.face[d]);
                if patch.area_m2 > 0. || closed == 0. {
                    patch.area_m2 = area?;
                }
            }
        }
        Ok(())
    }

    fn restrict_face(
        &self,
        b: &mut Bounds,
        axis: Axis,
        index: Option<usize>,
        member: usize,
        side: usize,
    ) -> bool {
        let Some(i) = index else {
            return member == 0;
        };
        let partition = &self.partitions[i];
        let Some(&part) = partition.boxes[..partition.count].get(member) else {
            return false;
        };
        let d = axis.index();
        if (side == 0 && part.lo[d] > 0.) || (side == 1 && part.hi[d] < 1.) {
            return false;
        }
        // Prism dividers may shift within solid. A zero-area overlap
        // still has a matching slot at the other pose in that case.
        b.intersect_face(part, axis) || !self.is_shell()
    }
}

fn physical_area(integral: Integral, scale: f64) -> Result<f64> {
    let area = integral.value * scale;
    if integral.value == 0. || (area.is_normal() && area > 0.) {
        Ok(area)
    } else {
        Err(Error::InsufficientPrecision)
    }
}

fn residual(target: f64, total: f64, largest: f64, scale: f64) -> Result<f64> {
    if (target - total).abs() > 16. * ROUND * scale || (target == 0.) != (total == 0.) {
        return Err(Error::InsufficientPrecision);
    }
    let corrected = target - (total - largest);
    if corrected > 0. && corrected.is_normal() || corrected == 0. && largest == 0. {
        Ok(corrected)
    } else {
        Err(Error::InsufficientPrecision)
    }
}
