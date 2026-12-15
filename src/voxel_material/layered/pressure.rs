//! Direct pressure correction on a duct with unequal wall-normal layers.
//! Transform the periodic Z axis, then use separated X and Y for a
//! rectangular duct or banded wet XY systems for a backward step.
mod band;

use super::{Error, Mesh, Velocity, predictor, supports_counts};
use crate::{
    Axis,
    voxel_material::{
        allocate, check_limit, divide, finite, multiply,
        pressure::channel::{Basis, Ends},
        sst_column::implicit,
    },
};
use band::Band;

enum Section {
    Straight(Basis),
    Stepped(Band),
}

pub(super) struct Projection {
    xy: Section,
    z: Basis,
    shape: [usize; 3],
    spacing: [f64; 2],
    scratch: Vec<f64>,
}

impl Projection {
    pub(super) fn new(m: &Mesh, memory_limit: usize) -> Result<Self, Error> {
        let shape = m.grid.counts();
        if !supports_counts(&m.grid) || shape != [m.nx, m.ny, m.nz] {
            return Err(Error::UnsupportedCounts);
        }
        if m.h.len() != m.ny {
            return Err(Error::LengthMismatch);
        }
        // The caller supplies the second transform array. Check the
        // entire cache before allocating even the first basis table.
        let (extra, scratch) = if let Some(step) = m.step {
            (Band::len(m, step)?, m.grid.cell_len())
        } else {
            (Basis::len(m.nx), m.grid.cell_len() + 5 * m.ny)
        };
        let required = (Basis::len(m.nz) + scratch + extra)
            .checked_mul(size_of::<f64>())
            .ok_or(Error::CapacityOverflow)?;
        check_limit(required, memory_limit)?;
        let solver = Self {
            xy: match m.step {
                Some(step) => Section::Stepped(Band::new(m, step)?),
                None => Section::Straight(Basis::new(
                    m.nx,
                    divide(m.dz, m.dx)?,
                    Ends::Pressure([false, true]),
                )?),
            },
            z: Basis::new(m.nz, divide(m.dx, m.dz)?, Ends::Periodic)?,
            shape,
            spacing: [m.dx, m.dz],
            scratch: allocate(scratch)?,
        };
        check_limit(solver.allocated_bytes(), memory_limit)?;
        Ok(solver)
    }

    pub(super) fn allocated_bytes(&self) -> usize {
        let xy = match &self.xy {
            Section::Straight(x) => x.capacity(),
            Section::Stepped(band) => band.capacity(),
        };
        (xy + self.z.capacity() + self.scratch.capacity()) * size_of::<f64>()
    }

    fn inverse(
        &mut self,
        m: &Mesh,
        p: &mut [f64],
        poll: &mut impl FnMut() -> Result<(), Error>,
    ) -> Result<(), Error> {
        let plane = m.nx * m.ny;
        let (tmp, lines) = self.scratch.split_at_mut(p.len());
        let x = match &mut self.xy {
            Section::Straight(x) => x,
            Section::Stepped(band) => return band.inverse(m, &self.z, p, tmp, poll),
        };
        x.transform(p, tmp, 1, false, poll)?;
        self.z.transform(tmp, p, plane, false, poll)?;

        let (links, rest) = lines.split_at_mut(m.ny);
        let (diagonal, rest) = rest.split_at_mut(m.ny);
        let (rhs, rest) = rest.split_at_mut(m.ny);
        let (solution, work) = rest.split_at_mut(m.ny);
        // A fixed-speed wall has zero end conductance. At an open top
        // the upper pressure trace is zero half a layer from the centre.
        let area = multiply(m.dx, m.dz)?;
        let top = if m.top.is_some() {
            divide(area, m.spacing_y(m.ny))?
        } else {
            0.
        };
        let links = &mut links[..m.ny - 1];
        for (j, link) in links.iter_mut().enumerate() {
            *link = divide(area, m.spacing_y(j + 1))?;
        }
        for (modes, &ez) in p.chunks_exact_mut(plane).zip(self.z.eigenvalues()) {
            poll()?;
            for (i, &ex) in x.eigenvalues().iter().enumerate() {
                for j in 0..m.ny {
                    diagonal[j] = multiply(m.h[j], ex + ez)?;
                    rhs[j] = modes[i + j * m.nx];
                }
                diagonal[m.ny - 1] += top;
                implicit::solve(diagonal, links, rhs, solution, work)?;
                for j in 0..m.ny {
                    modes[i + j * m.nx] = solution[j];
                }
            }
        }
        self.z.transform(p, tmp, plane, true, poll)?;
        x.transform(tmp, p, 1, true, poll)
    }

    /// Both arrays are trial data. Failure or cancellation may change them.
    pub(super) fn project(
        &mut self,
        m: &Mesh,
        velocity: &mut Velocity,
        pressure: &mut [f64],
        rho_over_dt: f64,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<f64, Error> {
        let same_section = match &self.xy {
            Section::Straight(_) => m.step.is_none(),
            Section::Stepped(band) => band.matches(m),
        };
        if !same_section
            || m.grid.counts() != self.shape
            || [m.nx, m.ny, m.nz] != self.shape
            || m.h.len() != m.ny
            || [m.dx, m.dz] != self.spacing
        {
            return Err(Error::GeometryMismatch);
        }
        if pressure.len() != m.grid.cell_len()
            || Axis::ALL
                .into_iter()
                .any(|a| velocity[a.index()].len() != m.grid.face_len(a))
        {
            return Err(Error::LengthMismatch);
        }
        if !rho_over_dt.is_normal() || rho_over_dt <= 0. {
            return Err(Error::InvalidSettings);
        }
        let mut poll = || {
            if cancelled() {
                Err(Error::Cancelled)
            } else {
                Ok(())
            }
        };
        poll()?;
        let plane = m.nx * m.ny;
        if velocity[2][..plane] != velocity[2][plane * m.nz..] {
            return Err(Error::InvalidSettings);
        }
        let scale = multiply(-rho_over_dt, multiply(m.dx, m.dz)?)?;
        for k in 0..m.nz {
            poll()?;
            for j in [0, m.ny] {
                if j == m.ny && m.top.is_some() {
                    continue;
                }
                let a = m.grid.face_unchecked(Axis::Y, [0, j, k]);
                if velocity[1][a..a + m.nx].iter().any(|&v| v != 0.) {
                    return Err(Error::InvalidSettings);
                }
            }
            for j in 0..m.ny {
                for i in 0..m.nx {
                    let p = [i, j, k];
                    let c = m.grid.cell_unchecked(p);
                    pressure[c] = if m.solid(p) {
                        // Every blocked face touches a solid cell. Z spans
                        // the whole obstacle and the seam is checked above.
                        let u = m.grid.face_unchecked(Axis::X, p);
                        let v = m.grid.face_unchecked(Axis::Y, p);
                        if velocity[0][u] != 0.
                            || velocity[0][u + 1] != 0.
                            || velocity[1][v] != 0.
                            || velocity[1][v + m.nx] != 0.
                            || velocity[2][c] != 0.
                        {
                            return Err(Error::InvalidSettings);
                        }
                        0.
                    } else {
                        finite(scale * imbalance(m, velocity, p))?
                    };
                }
            }
        }
        self.inverse(m, pressure, &mut poll)?;
        poll()?;
        // Apply exactly the pressure stencil used by the next predictor.
        predictor(m, pressure, velocity, rho_over_dt)?;
        if m.h.iter().any(|&h| h != m.h[0]) {
            refine_wall_flux(m, velocity, &mut poll)?;
        }
        let mut worst = 0_f64;
        for k in 0..m.nz {
            poll()?;
            for j in 0..m.ny {
                for i in 0..m.nx {
                    let div = finite(imbalance(m, velocity, [i, j, k]) / m.h[j])?;
                    worst = worst.max(div.abs());
                }
            }
        }
        Ok(worst)
    }
}

// Outward volume rate divided by the common area of a Y face.
pub(super) fn imbalance(m: &Mesh, velocity: &Velocity, [i, j, k]: [usize; 3]) -> f64 {
    let u = m.grid.face_unchecked(Axis::X, [i, j, k]);
    let v = m.grid.face_unchecked(Axis::Y, [i, j, k]);
    let w = m.grid.face_unchecked(Axis::Z, [i, j, k]);
    let horizontal = (velocity[0][u + 1] - velocity[0][u]) / m.dx
        + (velocity[2][w + m.nx * m.ny] - velocity[2][w]) / m.dz;
    m.h[j].mul_add(horizontal, velocity[1][v + m.nx] - velocity[1][v])
}

// Differencing near-equal pressures in thin layers amplifies roundoff as
// 1/h² in divergence. Integrate the residual of that same pressure equation
// inwards from the two corrected boundary fluxes. In particular, retain
// the pressure gradient across an open top. Each face correction enters
// its neighbour with opposite sign. Leave the residual in the widest layer.
fn refine_wall_flux(
    m: &Mesh,
    velocity: &mut Velocity,
    poll: &mut impl FnMut() -> Result<(), Error>,
) -> Result<(), Error> {
    let widest = |floor| {
        (floor..m.ny)
            .max_by(|&a, &b| m.h[a].total_cmp(&m.h[b]))
            .unwrap()
    };
    // Preserve contiguous X sweeps, separating the two floor heights.
    let lip = m.step.map_or(0, |s| s.lip);
    let floor = m.floor(0);
    let strips = [(0, lip, floor, widest(floor)), (lip, m.nx, 0, widest(0))];
    for k in 0..m.nz {
        poll()?;
        for (start, end, floor, target) in strips {
            if start == end {
                continue;
            }
            for j in (floor..target).chain((target + 1..m.ny).rev()) {
                let face = j + usize::from(j < target);
                let base = m.grid.face_unchecked(Axis::Y, [0, face, k]);
                for i in start..end {
                    let residual = imbalance(m, velocity, [i, j, k]);
                    let dv = if j < target { -residual } else { residual };
                    velocity[1][base + i] = finite(velocity[1][base + i] + dv)?;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    mod ledge;
    use super::super::TopOpening;
    use super::*;
    use crate::{
        GridGeometry,
        voxel_material::{SstInflow, faces},
    };

    const LIMIT: usize = 1 << 20;
    const RATE: f64 = 7.25;

    fn mesh(nz: usize, h: &[f64]) -> Mesh {
        let (nx, ny) = (7, h.len());
        let (dx, dz) = (0.19, 0.23);
        let mut y = vec![0.];
        for &width in h {
            y.push(y.last().unwrap() + width);
        }
        Mesh {
            grid: GridGeometry::new([nx as u64, ny as u64, nz as u64], [dx, 1., dz], [0.; 3])
                .unwrap(),
            h: h.to_vec(),
            y,
            dx,
            dz,
            nx,
            ny,
            nz,
            nu: 0.001,
            rho: 1.45,
            free_lid: false,
            top: None,
            step: None,
            developed: false,
        }
    }

    fn open_top(m: &mut Mesh) {
        m.free_lid = true;
        m.top = Some(TopOpening {
            backflow: SstInflow {
                k: 0.001,
                omega: 2.,
            },
            tangential: None,
        });
    }

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 3e-11 * (1. + b.abs()), "{a:e} vs {b:e}");
    }

    #[test]
    fn independent_face_gradients_divergence_and_pressure_work_on_odd_and_even_spans() {
        for (nz, open) in [(5, false), (6, false), (5, true), (6, true)] {
            let mut m = mesh(nz, &[0.007, 0.032, 0.085, 0.39, 0.25, 0.013]);
            if open {
                open_top(&mut m);
            }
            let g = &m.grid;
            let mut v = faces(g).unwrap();
            for k in 0..nz {
                if open {
                    for i in 0..m.nx {
                        let face = g.face_index(Axis::Y, [i, m.ny, k]).unwrap();
                        v[1][face] = 0.4 + 0.6 * ((i + 3 * k) as f64).sin();
                    }
                }
                for j in 0..m.ny {
                    for i in 0..m.nx {
                        let point = [i, j, k];
                        let t = (i + 3 * j + 11 * k) as f64;
                        v[0][g.face_index(Axis::X, point).unwrap()] = 0.7 + 0.2 * t.cos();
                        if j > 0 {
                            v[1][g.face_index(Axis::Y, point).unwrap()] = 0.15 * (2. * t).sin();
                        }
                        v[2][g.face_index(Axis::Z, point).unwrap()] = 0.3 * (0.5 * t).cos();
                    }
                }
            }
            m.restore_span(&mut v);
            let before = v.clone();
            let mut p = vec![f64::NAN; g.cell_len()];
            let mut solver = Projection::new(&m, LIMIT).unwrap();
            let reported = solver
                .project(&m, &mut v, &mut p, RATE, &mut || false)
                .unwrap();
            let mut worst = 0_f64;
            let mut work = 0.;
            let mut inlet = 0.;
            let mut y_momentum_rate = 0.;
            let mut y_pressure = 0.;
            let mut horizontal_outflow = 0.;
            let mut vertical_outflow = 0.;
            let pressure = |i, j, k| p[g.cell_index([i, j, k]).unwrap()];
            let velocity = |a: Axis, i, j, k| v[a.index()][g.face_index(a, [i, j, k]).unwrap()];
            for k in 0..nz {
                for j in 0..m.ny {
                    let dy = m.y[j + 1] - m.y[j];
                    let left = g.face_index(Axis::X, [0, j, k]).unwrap();
                    assert_eq!(v[0][left], before[0][left]);
                    inlet += pressure(0, j, k) * v[0][left] * dy * m.dz;
                    horizontal_outflow += (velocity(Axis::X, m.nx, j, k) - v[0][left]) * dy * m.dz;
                    for i in 0..m.nx {
                        let div = (velocity(Axis::X, i + 1, j, k) - velocity(Axis::X, i, j, k))
                            / m.dx
                            + (velocity(Axis::Y, i, j + 1, k) - velocity(Axis::Y, i, j, k)) / dy
                            + (velocity(Axis::Z, i, j, k + 1) - velocity(Axis::Z, i, j, k)) / m.dz;
                        worst = worst.max(div.abs());
                        assert_eq!(velocity(Axis::Z, i, j, nz), velocity(Axis::Z, i, j, 0));
                        let mut test = |axis: Axis, point, delta, spacing, area| {
                            let d = axis.index();
                            let index = g.face_index(axis, point).unwrap();
                            let u = v[d][index];
                            let gradient = RATE * (before[d][index] - u);
                            close(gradient, delta / spacing);
                            work += area * spacing * u * gradient;
                            if axis == Axis::Y {
                                y_momentum_rate -= area * spacing * gradient;
                            }
                        };
                        let here = pressure(i, j, k);
                        let (right, distance) = if i + 1 == m.nx {
                            (0., 0.5 * m.dx)
                        } else {
                            (pressure(i + 1, j, k), m.dx)
                        };
                        test(Axis::X, [i + 1, j, k], right - here, distance, dy * m.dz);
                        if j > 0 {
                            test(
                                Axis::Y,
                                [i, j, k],
                                here - pressure(i, j - 1, k),
                                0.5 * (m.y[j + 1] - m.y[j - 1]),
                                m.dx * m.dz,
                            );
                        } else {
                            assert_eq!(velocity(Axis::Y, i, 0, k), 0.);
                            y_pressure += here * m.dx * m.dz;
                        }
                        if j + 1 == m.ny {
                            let top = velocity(Axis::Y, i, m.ny, k);
                            if open {
                                test(Axis::Y, [i, m.ny, k], -here, 0.5 * dy, m.dx * m.dz);
                                vertical_outflow += top * m.dx * m.dz;
                            } else {
                                assert_eq!(top, 0.);
                                y_pressure -= here * m.dx * m.dz;
                            }
                        }
                        test(
                            Axis::Z,
                            [i, j, k],
                            here - pressure(i, j, (k + nz - 1) % nz),
                            m.dz,
                            m.dx * dy,
                        );
                    }
                }
            }
            close(reported, worst);
            close(worst, 0.);
            if open {
                assert!(vertical_outflow.abs() > 1e-3);
            }
            close(horizontal_outflow + vertical_outflow, 0.);
            close(y_momentum_rate, y_pressure);
            // Discrete integration by parts leaves only pressure work at
            // the fixed inlet. Each open pressure trace is zero.
            assert!(inlet.abs() > 0.01);
            close(work, -inlet);
        }
    }

    #[test]
    fn thin_layers_recover_bilinear_pressure_and_nonzero_top_discharge() {
        let mut m = mesh(5, &[1e-6, 2e-6, 0.007, 0.5, 0.25, 0.02, 5e-6, 1e-6]);
        open_top(&mut m);
        let mut solver = Projection::new(&m, LIMIT).unwrap();
        let mut p = vec![0.; m.grid.cell_len()];
        let mut v = faces(&m.grid).unwrap();
        let height = m.y[m.ny];
        // The solenoidal solution has U = 1 - a x and V = a y.
        // Add the gradient of RATE * c * (L-x) * (H-y) on free faces.
        // The pressure vanishes at both outlets, including their corner.
        let a = 0.25;
        let c = 0.6;
        let from_right = |i: usize| (m.nx as f64 - i as f64 - 0.5) * m.dx;
        let from_top = |j: usize| height - 0.5 * (m.y[j] + m.y[j + 1]);
        for k in 0..m.nz {
            for j in 0..m.ny {
                v[0][m.grid.face_index(Axis::X, [0, j, k]).unwrap()] = 1.;
                for i in 0..m.nx {
                    let u = m.grid.face_index(Axis::X, [i + 1, j, k]).unwrap();
                    let upper = m.grid.face_index(Axis::Y, [i, j + 1, k]).unwrap();
                    v[0][u] = 1. - a * (i + 1) as f64 * m.dx - c * from_top(j);
                    v[1][upper] = a * m.y[j + 1] - c * from_right(i);
                }
            }
        }
        let div = solver
            .project(&m, &mut v, &mut p, RATE, &mut || false)
            .unwrap();
        assert!(div < 1e-9);
        for k in 0..m.nz {
            for j in 0..m.ny {
                for i in 0..m.nx {
                    let u = m.grid.face_index(Axis::X, [i + 1, j, k]).unwrap();
                    let upper = m.grid.face_index(Axis::Y, [i, j + 1, k]).unwrap();
                    let cell = m.grid.cell_index([i, j, k]).unwrap();
                    close(p[cell], RATE * c * from_right(i) * from_top(j));
                    close(v[0][u], 1. - a * (i + 1) as f64 * m.dx);
                    close(v[1][upper], a * m.y[j + 1]);
                    close(v[2][cell], 0.);
                }
            }
        }
    }

    #[test]
    fn pressure_ramp_drives_the_same_plug_in_thin_layers_at_both_walls() {
        let m = mesh(4, &[1e-6, 2e-6, 0.007, 0.5, 0.25, 0.02, 5e-6, 1e-6]);
        let mut solver = Projection::new(&m, LIMIT).unwrap();
        let mut p = vec![0.; m.grid.cell_len()];
        let mut v = faces(&m.grid).unwrap();
        for row in v[0].chunks_exact_mut(m.nx + 1) {
            row[0] = 1.;
        }
        let div = solver
            .project(&m, &mut v, &mut p, RATE, &mut || false)
            .unwrap();
        close(div, 0.);
        for (i, &value) in p.iter().enumerate() {
            let distance = ((m.nx - i % m.nx) as f64 - 0.5) * m.dx;
            close(value, RATE * distance);
        }
        for &u in &v[0] {
            close(u, 1.);
        }
        for &a in v[1].iter().chain(&v[2]) {
            close(a, 0.);
        }
        // Even on the narrowest layers the refinement agrees with the
        // stored pressure gradient to its subtraction roundoff.
        for (k, plane) in p.chunks_exact(m.nx * m.ny).enumerate() {
            for j in 1..m.ny {
                for i in 0..m.nx {
                    let dp = plane[j * m.nx + i] - plane[(j - 1) * m.nx + i];
                    let face = m.grid.face_index(Axis::Y, [i, j, k]).unwrap();
                    let residual = dp + RATE * v[1][face] * 0.5 * (m.h[j - 1] + m.h[j]);
                    assert!(residual.abs() < 1e-12);
                }
            }
        }
    }

    #[test]
    fn memory_limit_cancellation_and_invalid_boundary_data_do_not_poison_the_next_solve() {
        let mut m = mesh(5, &[0.125; 6]);
        m.free_lid = true;
        let required = Projection::new(&m, LIMIT).unwrap().allocated_bytes();
        let limit = required - 1;
        assert_eq!(
            Projection::new(&m, limit).err(),
            Some(Error::BufferLimit { required, limit })
        );
        let mut solver = Projection::new(&m, required).unwrap();
        let mut p = vec![0.; m.grid.cell_len()];
        let mut v = faces(&m.grid).unwrap();
        v[1][0] = 1.;
        assert_eq!(
            solver.project(&m, &mut v, &mut p, RATE, &mut || false),
            Err(Error::InvalidSettings)
        );
        v[1][0] = 0.;
        let top = m.grid.face_index(Axis::Y, [1, m.ny, 1]).unwrap();
        v[1][top] = 0.2;
        assert_eq!(
            solver.project(&m, &mut v, &mut p, RATE, &mut || false),
            Err(Error::InvalidSettings)
        );
        open_top(&mut m);
        v[2][0] = 1.;
        assert_eq!(
            solver.project(&m, &mut v, &mut p, RATE, &mut || false),
            Err(Error::InvalidSettings)
        );
        m.restore_span(&mut v);
        let mut polls = 0;
        assert_eq!(
            solver.project(&m, &mut v, &mut p, RATE, &mut || {
                polls += 1;
                polls == m.nz + 5
            }),
            Err(Error::Cancelled)
        );
        let mut zero = faces(&m.grid).unwrap();
        let div = solver
            .project(&m, &mut zero, &mut p, RATE, &mut || false)
            .unwrap();
        assert_eq!(div, 0.);
        assert!(p.iter().all(|&x| x == 0.));
        assert_eq!(solver.allocated_bytes(), required);
    }
}
