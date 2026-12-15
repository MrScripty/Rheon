//! Offline release recording for the lab. Reads the same accepted fields as
//! the live view, with a mid-depth velocity slice for seeing inside the column.
use super::{Result, Run, Scene, Value, json};
use rheon::{Axis, GridGeometry};
use std::io::Write;

fn capture(run: &Run) -> Result<Value> {
    let s = run.state();
    let grid = s.geometry();
    let [n, _, nz] = grid.counts();
    let z = nz / 2;
    let c = n / 8;
    let face = |a, x, y| {
        let at = |k| s.velocity(a)[grid.face_index(a, [x, y, k]).unwrap()];
        (at(z - 1) + at(z)) * 0.5
    };
    // Interpolate the staggered components at the original column centre.
    let u = (face(Axis::X, c, c) + face(Axis::X, c, c - 1)) / 2.;
    let v = (face(Axis::Y, c, c) + face(Axis::Y, c - 1, c)) / 2.;
    let f = s.liquid_fraction();
    // The centre of mass is a full-tank quantity. Use the raw volume
    // fractions and cell centres before cropping or quantizing the slice.
    let mut moment = [0.; 2];
    let mut mass = 0.;
    for (i, &fraction) in f.iter().enumerate() {
        let x = i % n;
        let y = i / n % grid.counts()[1];
        moment[0] += (x as f64 + 0.5) * fraction;
        moment[1] += (y as f64 + 0.5) * fraction;
        mass += fraction;
    }
    let centre = moment.map(|value| value / mass / f64::from(run.density));
    let depth = f.iter().step_by(n).sum::<f64>() / nz as f64 / f64::from(run.density);
    let past = f
        .iter()
        .enumerate()
        .filter(|(i, _)| i % n >= n / 4)
        .map(|(_, &x)| x)
        .sum::<f64>()
        * grid.cell_volume()
        * 1000.;
    if (run.water() - 0.036).abs() > 1e-12 || run.divergence > 1e-7 || run.wall_error() != 0. {
        return Err("dam recording failed its conservation checks".into());
    }
    // Crop to x < 0.75 m and y < 0.40 m. Encode consecutive samples
    // of the same fraction as (count, thousandths). Sample arrows near
    // a 50 mm lattice and store velocity components in mm/s.
    let width = n * 5 / 8;
    let stride = n / 24;
    let mut water: Vec<[usize; 2]> = vec![];
    let mut arrows = vec![];
    for y in 0..n / 3 {
        for x in 0..width {
            let at = |k| f[grid.cell_index([x, y, k]).unwrap()];
            let alpha = (at(z - 1) + at(z)) * 0.5;
            let q = (alpha * 1000.).round() as usize;
            match water.last_mut() {
                Some([count, last]) if *last == q => *count += 1,
                _ => water.push([1, q]),
            }
            if alpha >= 0.5 && x % stride == stride / 2 && y % stride == stride / 2 {
                let ux = face(Axis::X, x, y) + face(Axis::X, x + 1, y);
                let vy = face(Axis::Y, x, y) + face(Axis::Y, x, y + 1);
                arrows.push([
                    (y * width + x) as i32,
                    (ux * 500.).round() as i32,
                    (vy * 500.).round() as i32,
                ]);
            }
        }
    }
    Ok(
        json!({"time":s.time(),"u":u,"v":v,"depth":depth,"litres":past,"centre_m":centre,"water":water,"arrows":arrows}),
    )
}

pub(super) fn record(mut output: impl Write) -> Result<()> {
    let mut data = json!({});
    for n in [24, 48, 72, 144] {
        let density = n * 5 / 6;
        let grid = GridGeometry::at_cell_density([n, n / 2, n / 3], density as u32, [0.; 3])?;
        let mut run = Run::new(
            Scene::Dam { block: true },
            grid,
            density as u32,
            std::f64::consts::FRAC_PI_2,
        )?;
        let mut frames = vec![];
        // Select the first actual sample reaching each requested time.
        for tick in 0..=30 {
            let target = tick as f64 / 180.;
            while run.state().time() + 1e-12 < target {
                run.advance()?;
            }
            if frames
                .last()
                .is_none_or(|f: &Value| f["time"] != run.state().time())
            {
                frames.push(capture(&run)?);
            }
        }
        eprintln!("Recorded {n} cells along X, {}", run.pressure_label());
        data[n.to_string()] = json!({"pressure":run.pressure_label(),"frames":frames});
    }
    writeln!(output, "export default {data};")?;
    Ok(())
}

#[test]
fn first_frame_marks_the_initial_column_and_still_water() {
    let grid = GridGeometry::at_cell_density([24, 12, 8], 20, [0.; 3]).unwrap();
    let mut run = Run::new(Scene::Dam { block: true }, grid, 20, 0.).unwrap();
    let f = capture(&run).unwrap();
    assert_eq!(f["depth"], 0.3);
    assert_eq!(f["centre_m"], json!([0.15, 0.15]));
    assert_eq!(f["litres"], 0.);
    let rows = f["water"].as_array().unwrap();
    assert_eq!(rows.len(), 12);
    assert_eq!(rows[0], json!([6, 1000]));
    assert_eq!(f["arrows"].as_array().unwrap().len(), 36);
    run.advance().unwrap();
    let f = capture(&run).unwrap();
    assert!(f["u"].as_f64().unwrap() > 0. && f["v"].as_f64().unwrap() < 0.);
    assert!(f["litres"].as_f64().unwrap() > 0.);
    assert!(f["centre_m"][0].as_f64().unwrap() > 0.15);
    assert!(f["centre_m"][1].as_f64().unwrap() < 0.15);
}
