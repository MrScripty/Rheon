//! Stream accepted samples, with no retained grid copies. Each dense file
//! has shape (time, z, y, x) and contains one little-endian f64 per point.
//! Sparse IDs are local to each pose. Positive speeds point from low to high.

use super::{Axis, MovingCutTank, Result, motion};
use std::{
    fs::{self, File},
    io::{self, BufWriter, Write},
    path::Path,
};

type Output = BufWriter<File>;

pub(super) struct Archive<'a> {
    dir: &'a Path,
    dense: Vec<Output>,
    frames: Output,
    fragments: Output,
    apertures: Output,
    connections: Output,
    samples: u64,
}

struct Field<'a> {
    name: &'static str,
    unit: &'static str,
    shape: [usize; 3],
    values: Option<&'a [f64]>,
}

fn fields(tank: &MovingCutTank) -> [Field<'_>; 9] {
    let state = tank.state();
    let grid = state.geometry();
    let cut = state.cut_cell_geometry().unwrap();
    let cell = |name, unit, values| Field {
        name,
        unit,
        shape: grid.counts(),
        values,
    };
    let face = |name, axis, unit, values| Field {
        name,
        unit,
        shape: grid.face_counts(axis),
        values: Some(values),
    };
    [
        cell("water.f64", "1", Some(state.liquid_fraction())),
        cell("wet.f64", "m3", Some(cut.fluid_volumes())),
        cell("pressure.f64", "Pa", state.pressure()),
        face("velocity-x.f64", Axis::X, "m/s", state.velocity(Axis::X)),
        face("velocity-y.f64", Axis::Y, "m/s", state.velocity(Axis::Y)),
        face("velocity-z.f64", Axis::Z, "m/s", state.velocity(Axis::Z)),
        face("area-x.f64", Axis::X, "m2", cut.open_areas(Axis::X)),
        face("area-y.f64", Axis::Y, "m2", cut.open_areas(Axis::Y)),
        face("area-z.f64", Axis::Z, "m2", cut.open_areas(Axis::Z)),
    ]
}

fn axis(a: Axis) -> char {
    match a {
        Axis::X => 'x',
        Axis::Y => 'y',
        Axis::Z => 'z',
    }
}

fn complete(writer: &mut Output) -> io::Result<()> {
    writer.flush()?;
    writer.get_ref().sync_all()
}

impl<'a> Archive<'a> {
    pub(super) fn create(dir: &'a Path, tank: &MovingCutTank, water: f64) -> Result<Self> {
        fs::create_dir(dir).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("cannot create new --fields directory {dir:?} ({e})"),
            )
        })?;
        let output = |name: &str| File::create_new(dir.join(name)).map(BufWriter::new);
        let mut obj = output("mesh.obj")?;
        let mesh = tank
            .state()
            .cut_cell_geometry()
            .unwrap()
            .body_source(0)
            .unwrap();
        for &[x, y, z] in mesh.vertices() {
            writeln!(obj, "v {x} {y} {z}")?;
        }
        for &[i, j, k] in mesh.triangles() {
            writeln!(obj, "f {} {} {}", i + 1, j + 1, k + 1)?;
        }
        complete(&mut obj)?;
        let csv = |name, header: &str| -> io::Result<Output> {
            let mut file = output(name)?;
            writeln!(file, "{header}")?;
            Ok(file)
        };
        let mut archive = Self {
            dir,
            dense: fields(tank)
                .iter()
                .map(|f| output(f.name))
                .collect::<io::Result<_>>()?,
            frames: csv(
                "frames.csv",
                concat!(
                    "frame,time_s,dt_s,dx_m,dy_m,dz_m,angle_y_rad,cx_m,cy_m,cz_m,",
                    "water_m3,wet_m3,net_inlet_m3,net_outlet_m3,net_water_m3,pressure_available"
                ),
            )?,
            fragments: csv(
                "fragments.csv",
                "frame,cell,part,x_m,y_m,z_m,volume_m3,water_fraction,pressure_pa",
            )?,
            apertures: csv(
                "apertures.csv",
                "frame,axis,face,low_cell,low_part,high_cell,high_part,x_m,y_m,z_m,area_m2,velocity_m_s",
            )?,
            connections: csv(
                "connections.csv",
                "frame,axis,cell,low_part,high_part,x_m,y_m,z_m,area_m2,velocity_m_s",
            )?,
            samples: 0,
        };
        archive.sample(tank, water, [0.; 3])?;
        Ok(archive)
    }

    pub(super) fn sample(&mut self, tank: &MovingCutTank, water: f64, net: [f64; 3]) -> Result<()> {
        let state = tank.state();
        let frame = state.generation();
        if frame != self.samples {
            return Err("nonconsecutive field frame".into());
        }
        for (file, field) in self.dense.iter_mut().zip(fields(tank)) {
            if let Some(data) = field.values {
                for &value in data {
                    file.write_all(&value.to_le_bytes())?;
                }
            } else {
                // Pressure has no accepted value before the first step.
                for _ in 0..state.geometry().cell_len() {
                    file.write_all(&0_f64.to_le_bytes())?;
                }
            }
        }
        let wall = motion(tank);
        let time = state.time();
        let dt = tank.last_report().map_or(0., |r| r.dt);
        let [dx, dy, dz] = wall.translation_m_s.map(|v| time * v);
        let angle = time * wall.angular_velocity_rad_s[1];
        let [cx, cy, cz] = wall.pivot_m;
        let wet = state
            .cut_cell_geometry()
            .unwrap()
            .fluid_volumes()
            .iter()
            .sum::<f64>();
        let [inlet, outlet, net_water] = net;
        let available = u8::from(state.pressure().is_some());
        writeln!(
            self.frames,
            "{frame},{time},{dt},{dx},{dy},{dz},{angle},{cx},{cy},{cz},{water},{wet},{inlet},{outlet},{net_water},{available}"
        )?;
        for part in tank.fragments() {
            let [x, y, z] = part.centroid_m;
            write!(
                self.fragments,
                "{frame},{},{},{x},{y},{z},{},{},",
                part.cell, part.part, part.volume_m3, part.liquid_fraction
            )?;
            if let Some(pa) = part.pressure_pa {
                write!(self.fragments, "{pa}")?;
            }
            writeln!(self.fragments)?;
        }
        for a in tank.fragment_apertures() {
            let [x, y, z] = a.centroid_m;
            writeln!(
                self.apertures,
                "{frame},{},{},{},{},{},{},{x},{y},{z},{},{}",
                axis(a.axis),
                a.face,
                a.low.0,
                a.low.1,
                a.high.0,
                a.high.1,
                a.area_m2,
                a.velocity_m_s
            )?;
        }
        for link in tank.fragment_connections() {
            let [x, y, z] = link.centroid_m;
            writeln!(
                self.connections,
                "{frame},{},{},{},{},{x},{y},{z},{},{}",
                axis(link.axis),
                link.cell,
                link.low_part,
                link.high_part,
                link.area_m2,
                link.velocity_m_s
            )?;
        }
        self.samples += 1;
        Ok(())
    }

    pub(super) fn finish(mut self, tank: &MovingCutTank) -> Result<()> {
        for writer in &mut self.dense {
            complete(writer)?;
        }
        complete(&mut self.frames)?;
        complete(&mut self.fragments)?;
        complete(&mut self.apertures)?;
        complete(&mut self.connections)?;

        // Only static ASCII strings and finite numerical metadata enter JSON.
        let staged = self.dir.join(".manifest.tmp");
        let mut out = BufWriter::new(File::create_new(&staged)?);
        let grid = tank.state().geometry();
        writeln!(
            out,
            r#"{{
  "format": "rheon-moving-inlet-v1",
  "sample_count": {},
  "cell_shape_xyz": {:?},
  "spacing_m": {:?},
  "origin_m": {:?},
  "dtype": "<f8",
  "order": "tzyx",
  "pose": "mesh.obj at frame zero in metres. Rotate about the initial centroid by angle_y_rad around +Y and add (dx_m,dy_m,dz_m).",
  "inventory": "Net volumes in m3 are cumulative since frame zero. Inlet and outlet are positive along +X. Net water is positive into the tank.",
  "water": "Water volume divided by wet volume. Ignore cells where wet is zero.",
  "pressure": "When pressure_available is 0, dense zeros and blank fragment entries are placeholders.",
  "faces": "Endpoint open area and speed along the positive axis. Sparse positive speed points from low to high.",
  "indices": "Zero-based, X fastest. Parts are local to each frame, with part 0 for unsplit neighbours.",
  "fields": {{"#,
            self.samples,
            grid.counts(),
            grid.spacing(),
            grid.origin()
        )?;
        for (i, f) in fields(tank).iter().enumerate() {
            let comma = if i == 0 { "" } else { ",\n" };
            write!(
                out,
                r#"{comma}    "{}": {{"shape_xyz": {:?}, "unit": "{}"}}"#,
                f.name, f.shape, f.unit
            )?;
        }
        writeln!(out, "\n  }}\n}}")?;
        complete(&mut out)?;
        drop(out);
        // Publish the fully written manifest without replacing an existing file.
        fs::hard_link(&staged, self.dir.join("manifest.json"))?;
        if let Err(e) = fs::remove_file(staged) {
            eprintln!("Fields complete, but the temporary manifest link remains ({e}).");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Case, run};
    use super::*;
    use std::{path::PathBuf, time::SystemTime};

    fn destination(label: &str) -> Result<PathBuf> {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_nanos();
        Ok(std::env::temp_dir().join(format!("rheon-{label}-{}-{nonce}", std::process::id())))
    }

    #[test]
    fn initial_and_accepted_fields_reproduce_the_bracket_inventory() -> Result<()> {
        let dir = destination("inlet")?;
        let case = Case {
            fields: Some(dir.clone()),
            steps: 1,
            ..Case::default()
        };
        run(&case, io::sink())?;
        let manifest = fs::read_to_string(dir.join("manifest.json"))?;
        assert!(manifest.contains(r#""sample_count": 2"#));
        let frames = fs::read_to_string(dir.join("frames.csv"))?;
        assert_eq!(frames.lines().count(), 3);
        assert!(frames.lines().nth(1).unwrap().ends_with(",0"));
        assert!(frames.lines().last().unwrap().ends_with(",1"));
        let read = |name: &str, count: usize| -> Result<Vec<f64>> {
            let bytes = fs::read(dir.join(name))?;
            assert_eq!(bytes.len(), 2 * count * 8, "{name}");
            Ok(bytes
                .chunks_exact(8)
                .map(|b| f64::from_le_bytes(b.try_into().unwrap()))
                .collect())
        };
        let fraction = read("water.f64", 1000)?;
        let wet = read("wet.f64", 1000)?;
        let pressure = read("pressure.f64", 1000)?;
        assert!(pressure[..1000].iter().all(|p| *p == 0.));
        assert!(pressure[1000..].iter().any(|p| *p != 0.));
        for axis in ["x", "y", "z"] {
            let area = read(&format!("area-{axis}.f64"), 1100)?;
            let speed = read(&format!("velocity-{axis}.f64"), 1100)?;
            if axis == "x" {
                // At x = 0, each row begins with a full inlet face.
                for i in (0..speed.len()).step_by(11) {
                    assert!((area[i] - 0.01).abs() < 1e-15);
                    assert_eq!(speed[i], 0.25);
                }
            }
        }
        // Exact submerged bracket volume, followed by 0.02 s at 0.25 m³/s.
        let initial = 0.5 - (0.58 * 0.21 + 0.08 * 0.21) * 0.44;
        for (i, expected) in [initial, initial + 0.005].into_iter().enumerate() {
            let cells = 1000 * i..1000 * (i + 1);
            let water = cells.map(|j| wet[j] * fraction[j]).sum::<f64>();
            assert!((water - expected).abs() < 1e-13);
        }
        let err = run(&case, io::sink()).unwrap_err();
        assert_eq!(
            err.downcast_ref::<io::Error>().unwrap().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read_to_string(dir.join("manifest.json"))?, manifest);
        assert_eq!(read("water.f64", 1000)?, fraction);
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn interrupted_output_never_publishes_a_manifest() -> Result<()> {
        let dir = destination("interrupted-inlet")?;
        let case = Case {
            fields: Some(dir.clone()),
            steps: 1,
            ..Case::default()
        };
        let err = run(&case, &mut [0_u8; 0][..]).unwrap_err();
        assert_eq!(
            err.downcast_ref::<io::Error>().unwrap().kind(),
            io::ErrorKind::WriteZero
        );
        assert!(dir.join("water.f64").is_file());
        assert!(!dir.join("manifest.json").try_exists()?);
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
