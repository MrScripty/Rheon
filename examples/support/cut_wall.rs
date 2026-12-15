use rheon::voxel_material::{CutWallStencil, VoxelMaterialState};
use std::{
    error::Error,
    fs::File,
    io::{BufWriter, Write},
    path::Path,
};

pub(super) const AVERAGED_METHOD: &str = "average";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WallOutput {
    Matched,
    Fit,
    Units,
    Cubic,
}

impl WallOutput {
    pub fn from_argument(arg: &str, default_fit: bool) -> Option<(&str, Self)> {
        let (name, path) = arg.split_once('=')?;
        let mode = match name {
            "--wall-csv" if default_fit => Self::Fit,
            "--wall-csv" => Self::Matched,
            "--wall-fit-csv" => Self::Fit,
            "--wall-units-csv" => Self::Units,
            "--wall-cubic-csv" => Self::Cubic,
            _ => return None,
        };
        Some((path, mode))
    }
}

// Only the two tangential components can be covered. At the end of a
// strip, one component can use a strip on just one of its two half faces.
fn strip_stencil(fractions: [f64; 3]) -> Option<&'static str> {
    match fractions.into_iter().sum::<f64>() {
        0. => None,
        2. => Some("strip"),
        _ => Some("strip-partial"),
    }
}

// One snapshot, streamed in patch order. A successful flush and printed
// row count distinguish a complete export from a failed partial write.
pub fn export_wall(
    state: &VoxelMaterialState,
    path: &Path,
    mode: WallOutput,
) -> Result<(), Box<dyn Error>> {
    let mut file = BufWriter::new(File::create_new(path)?);
    let extra = match mode {
        WallOutput::Fit => ",fit_available,fit_x_pa,fit_y_pa,fit_z_pa,fit_magnitude_pa",
        WallOutput::Units => {
            ",sample_i,sample_j,sample_k,normal_distance_m,friction_velocity_m_s,y_plus"
        }
        WallOutput::Cubic => {
            ",cubic_available,cubic_x_pa,cubic_y_pa,cubic_z_pa,cubic_magnitude_pa,cubic_normal_distance_m,cubic_noise_gain"
        }
        WallOutput::Matched => "",
    };
    let strips = state.wall_strip_subdivisions();
    let averaged = mode == WallOutput::Units && state.uses_averaged_wall_traction();
    let method_column = if averaged { ",wall_method" } else { "" };
    let planar =
        mode == WallOutput::Units && (state.uses_planar_wall_traction() || strips.is_some());
    let stencil_columns = if planar {
        ",sample_distance_m,wall_stencil,cut_weight"
    } else {
        ""
    };
    let strip_columns = match strips {
        Some(_) if mode == WallOutput::Units => {
            ",strip_fraction_x,strip_fraction_y,strip_fraction_z,wall_strips"
        }
        Some(_) => ",wall_strips",
        None => "",
    };
    writeln!(
        file,
        "time_s,patch,cell,x_m,y_m,z_m,nx,ny,nz,area_m2,shear_x_pa,shear_y_pa,shear_z_pa,magnitude_pa{extra}{stencil_columns}{strip_columns}{method_column}"
    )?;
    let mut rows = 0;
    let mut fitted = 0;
    let mut units = state.cut_wall_units();
    let [mut full_area, mut blend_area, mut extrapolation_area] = [0_f64; 3];
    let [mut strip_area, mut partial_area] = [0_f64; 2];
    let mut covered = 0.;
    let mut weighted = 0.;
    let mut peak = 0_f64;
    let mut estimates = state.cut_wall_shear_estimates();
    let mut cubics = state.cut_wall_cubic_estimates();
    let mut matched = state.cut_wall_shear_pa();
    loop {
        let patch = rows;
        let mut sample = None;
        let (wall, [tx, ty, tz], fit) = if mode == WallOutput::Units {
            let Some(u) = units.next().transpose()? else {
                break;
            };
            let result = (u.wall, u.shear_pa, None);
            sample = Some(u);
            result
        } else if mode == WallOutput::Fit {
            let Some(e) = estimates.next().transpose()? else {
                break;
            };
            (e.wall, e.matched_pa, e.quadratic_pa.map(|tau| (tau, None)))
        } else if mode == WallOutput::Cubic {
            let Some(e) = cubics.next().transpose()? else {
                break;
            };
            let fit = e
                .cubic
                .map(|c| (c.shear_pa, Some((c.normal_distance_m, c.noise_gain))));
            (e.wall, e.matched_pa, fit)
        } else {
            let Some((wall, tau)) = matched.next().transpose()? else {
                break;
            };
            (wall, tau, None)
        };
        let [x, y, z] = wall.centroid_m;
        let [a, b, c] = wall.area_vector_m2;
        let area = a.hypot(b).hypot(c);
        let [nx, ny, nz] = wall.area_vector_m2.map(|v| v / area);
        let magnitude = tx.hypot(ty).hypot(tz);
        if !magnitude.is_finite() {
            return Err("wall stress magnitude outside binary64 range".into());
        }
        write!(
            file,
            "{:e},{patch},{},{x:e},{y:e},{z:e},{nx:e},{ny:e},{nz:e},{area:e},{tx:e},{ty:e},{tz:e},{magnitude:e}",
            state.time(),
            wall.cell
        )?;
        if let Some(u) = sample {
            let [i, j, k] = u.sample_cell;
            write!(
                file,
                ",{i},{j},{k},{:e},{:e},",
                u.normal_distance_m, u.friction_velocity_m_s
            )?;
            if let Some(y) = u.y_plus {
                write!(file, "{y:e}")?;
                covered += area;
                weighted += area * y;
                peak = peak.max(y);
                if !covered.is_finite() || !weighted.is_finite() {
                    return Err("wall-unit integral outside binary64 range".into());
                }
            }
            if planar {
                write!(file, ",{:e},", u.sample_distance_m)?;
                let total = if let Some(label) = strip_stencil(u.strip_fraction) {
                    write!(file, "{label},")?;
                    if label == "strip" {
                        &mut strip_area
                    } else {
                        &mut partial_area
                    }
                } else {
                    match u.stencil {
                        CutWallStencil::FullCell => {
                            write!(file, "full,")?;
                            &mut full_area
                        }
                        CutWallStencil::PlanarBlend { cut_weight } => {
                            write!(file, "blend,{cut_weight:e}")?;
                            &mut blend_area
                        }
                        CutWallStencil::PlanarExtrapolation => {
                            write!(file, "extrapolation,")?;
                            &mut extrapolation_area
                        }
                        CutWallStencil::PrismAperture { .. }
                        | CutWallStencil::PrismWedge { .. } => {
                            return Err(
                                "the closed-mesh report cannot describe a periodic prism".into()
                            );
                        }
                    }
                };
                *total += area;
                if !total.is_finite() {
                    return Err("wall stencil area outside binary64 range".into());
                }
                if strips.is_some() {
                    let [fx, fy, fz] = u.strip_fraction;
                    write!(file, ",{fx},{fy},{fz}")?;
                }
            }
        } else if matches!(mode, WallOutput::Fit | WallOutput::Cubic) {
            if let Some(([a, b, c], cubic_support)) = fit {
                let m = a.hypot(b).hypot(c);
                if !m.is_finite() {
                    return Err("wall fit magnitude outside binary64 range".into());
                }
                write!(file, ",true,{a:e},{b:e},{c:e},{m:e}")?;
                if let Some((distance, gain)) = cubic_support {
                    covered += area;
                    if !covered.is_finite()
                        || !distance.is_finite()
                        || distance <= 0.
                        || !gain.is_finite()
                        || gain < 0.
                    {
                        return Err("invalid cubic wall support or noise gain".into());
                    }
                    peak = peak.max(gain);
                    write!(file, ",{distance:e},{gain:e}")?;
                }
                fitted += 1;
            } else if mode == WallOutput::Cubic {
                write!(file, ",false,,,,,,")?;
            } else {
                write!(file, ",false,,,,")?;
            }
        }
        if let Some(n) = strips {
            write!(file, ",{n}")?;
        }
        if averaged {
            write!(file, ",{AVERAGED_METHOD}")?;
        }
        writeln!(file)?;
        rows += 1;
    }
    file.flush()?;
    if mode == WallOutput::Units {
        if covered > 0. {
            println!(
                "y_plus_area_mean={:.8e} y_plus_max={peak:.8e} defined_area_m2={covered:.8e}",
                weighted / covered
            );
        } else {
            println!("y_plus=unavailable defined_area_m2=0");
        }
        if planar {
            println!(
                "wall_stencil_full_area_m2={full_area:.8e} wall_stencil_blend_area_m2={blend_area:.8e} wall_stencil_extrapolation_area_m2={extrapolation_area:.8e}"
            );
        }
        if strips.is_some() {
            println!(
                "wall_stencil_strip_area_m2={strip_area:.8e} wall_stencil_partial_strip_area_m2={partial_area:.8e}"
            );
        }
    } else if mode == WallOutput::Fit {
        println!("wall_fit_rows={fitted} unavailable={}", rows - fitted);
    } else if mode == WallOutput::Cubic {
        let gain = if fitted > 0 {
            format!("{peak:.8e}")
        } else {
            "unavailable".into()
        };
        println!(
            "wall_cubic_rows={fitted} unavailable={} cubic_supported_area_m2={covered:.8e} cubic_noise_gain_max={gain}",
            rows - fitted
        );
    }
    println!(
        "wall_csv_rows={rows} sample=accepted_endpoint time_s={:e}",
        state.time()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::strip_stencil;

    #[test]
    fn full_strip_coverage_requires_both_tangents_in_every_orientation() {
        assert_eq!(strip_stencil([0.; 3]), None);
        for mut shares in [[1., 1., 0.], [0.5, 1., 0.], [1., 0., 0.], [0., 0.5, 0.5]] {
            let expected = if shares == [1., 1., 0.] {
                "strip"
            } else {
                "strip-partial"
            };
            for _ in 0..3 {
                assert_eq!(strip_stencil(shares), Some(expected));
                shares.rotate_left(1);
            }
        }
    }
}
