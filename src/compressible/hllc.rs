//! HLLC flux with Davis outer wave bounds. The mixture transports partial
//! densities with the same mass flux and upwind composition. Returning None
//! requests a shared LLF fallback for all conserved quantities on this face.
//! See <https://matthewbonanni.github.io/mallard/docs/theory/fluxes/>
use super::{ConservativeState, FluxPrimitive, SpeciesTransport, flux};

type FaceState = (ConservativeState, FluxPrimitive);

pub(super) fn hllc_flux(
    left: FaceState,
    right: FaceState,
    axis: usize,
) -> Option<(ConservativeState, SpeciesTransport)> {
    let (ul, pl) = left;
    let (ur, pr) = right;
    let vl = pl.velocity[axis];
    let vr = pr.velocity[axis];
    let sl = (vl - pl.sound_speed).min(vr - pr.sound_speed);
    let sr = (vl + pl.sound_speed).max(vr + pr.sound_speed);
    let (from_left, f) = if sl >= 0.0 {
        (true, flux(ul, vl, pl.pressure, axis))
    } else if sr <= 0.0 {
        (false, flux(ur, vr, pr.pressure, axis))
    } else {
        let ml = ul[0] * (sl - vl);
        let mr = ur[0] * (sr - vr);
        let contact = (pr.pressure - pl.pressure + ml * vl - mr * vr) / (ml - mr);
        if !(sl < contact && contact < sr) {
            return None;
        }
        let from_left = contact >= 0.0;
        let ((u, p), wave, mass) = if from_left {
            (left, sl, ml)
        } else {
            (right, sr, mr)
        };
        let v = p.velocity[axis];
        let pressure = p.pressure + mass * (contact - v);
        let density = mass / (wave - contact);
        let energy = ((wave - v) * u[4] - v * p.pressure + contact * pressure) / (wave - contact);
        let mut velocity = p.velocity;
        velocity[axis] = contact;
        let kinetic = 0.5 * density * velocity.iter().map(|v| v * v).sum::<f64>();
        if !(pressure > 0.0 && density > 0.0 && energy > kinetic) {
            return None;
        }
        let star = [
            density,
            density * velocity[0],
            density * velocity[1],
            density * velocity[2],
            energy,
        ];
        (from_left, flux(star, contact, pressure, axis))
    };
    f.iter().all(|x| x.is_finite()).then_some((
        f,
        SpeciesTransport::Hllc {
            from_left,
            density: if from_left { ul[0] } else { ur[0] },
            mass_flux: f[0],
        },
    ))
}
