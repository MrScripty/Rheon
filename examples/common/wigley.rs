//! A Wigley hull, for the two ship examples.
use rheon::CollisionMesh;
use std::error::Error;

#[path = "wigley_shape.rs"]
mod shape;

/// Length in m. All other lengths are in units of it.
pub const LENGTH: f64 = 4.;
pub const GRAVITY: f64 = 9.81;
/// Water at 15.6 °C. The measurements had Reynolds numbers of 5.57e6 and
/// 7.04e6 at Froude numbers of 0.25 and 0.316.
pub const VISCOSITY: f64 = 1.125e-6;
pub const DENSITY: f64 = 999.;
/// The bow and the stern are edges in the middle plane. Move this plane by a
/// part of a voxel into the hull, so that no edge lies in a wall of the tank.
pub const INSET: f64 = 0.06;

/// The hull with vertical sides above the water, and its wetted surface at
/// rest in squared lengths.
pub fn hull(shift: f64) -> Result<(CollisionMesh, f64), Box<dyn Error>> {
    let form = shape::Form {
        length: LENGTH,
        beam: 0.1,
        draft: 0.0625,
        freeboard: 0.04,
        fullness: 0.,
    };
    form.mesh(shift)
}
