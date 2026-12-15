# Pressure at inclined walls and no slip on small openings

The [rotated prism](voxel-cut-prism.md) exposed a 7.74% excess in
mean hold pressure force at 128 voxels/m. The surface reconstruction
on its own **underestimates** that force when given samples of the
fitted solution. Errors in the solved near-wall pressure more than
offset this deficit.

An experimental no-slip rule now uses the open parts of faces
directly in triangular fluid sections. In the same case, transverse
velocity error on partly open faces fell from 24.49 to 1.82 mm/s RMS.
The pressure excess fell to 5.41%. Mean drag improved at 128/m and
worsened at 64/m. Keep the existing default.

## Separate field and reconstruction errors

The [probe](../../examples/voxel_cut_prism/pressure.rs) calls
[visit_cut_pressure_for](../../src/voxel_material/solid_load/balance.rs)
on a supplied pressure plane replicated through the span. The public
visitor accepts a full 3D field, visits each patch in geometry order
and returns the same group totals as `cut_pressure_balance_for`.
Discard visited results if the call fails. The [pressure reaction
from momentum](voxel-pressure-balance.md#compare-forces-on-one-pressure-field)
has a physical interpretation for the whole object. The partition
between individual patches is conventional.

The fitted solver gives the [time-averaged pressure and velocity
fields](../../tools/prism_field.py) over the ramp and hold. The
reference uses continuous bilinear pressure in element coordinates.
Each of the four pressure functionals is linear on this fixed geometry.
Applying one to mean pressure gives the corresponding mean force.
The [comparison](../../tools/prism_pressure.py) verifies that the
mean field recovers the recorded linear pressure force on all eight
sections and the applied pressure force over the whole prism.

Here is the 45° hold at 128/m with centered transport and 512 steps.
The fitted surface pressure force is **111.810 mN**. Each entry
is a signed contribution to the error in mN.

| Operation | Original | Aperture |
|---|---:|---:|
| Sample fitted wall pressure at the patch centroids | −2.881 | −2.881 |
| Reconstruct there from fitted Cartesian samples | −2.282 | −2.282 |
| Substitute solved samples at centres in fluid | +10.796 | +8.935 |
| Substitute solved samples at centres inside the solid | +3.022 | +2.278 |
| Net surface pressure error | +8.656 | +6.051 |

A wet cell can have its centre inside the solid. For such centres the
comparison first extends the fitted pressure from the nearest wall
point. Reflecting each centre into the fluid instead changes the fitted
linear force from 106.647 to 106.155 mN. The split between sampling
and field error depends on this convention. The net error and the
contribution from centres in fluid do not. A sample affects adjacent
slopes too. The analysis substitutes values in the complete pressure
field before evaluating the force.

| Pressure estimate in mN | Fitted samples | Original solution | Aperture solution |
|---|---:|---:|---:|
| Adjacent cell | 106.807 | 119.765 | 117.119 |
| Linear wall | 106.647 | 120.466 | 117.861 |
| Quadratic wall | 106.183 | 119.579 | 116.891 |
| Momentum reaction | 102.057 | 111.728 | 108.525 |

Even the fitted samples produce a sizeable deficit in the discrete
momentum reaction. The original solution's close agreement in that
column depends on cancellation. The normal viscous contribution to
the hold momentum balance falls from 3.542 to 0.813 mN and signed
transport across blocked links changes from −0.124 to −0.006 mN.
Keep these terms separate from the reported tangential wall stress.

## A no-slip rule for triangular fluid sections

The [operator](../../src/voxel_material/viscosity/cut/prism.rs)
requires a stationary periodic extrusion. In an eligible cell the
wet cross section is a triangle. Two faces are closed and the two
open legs match the corresponding projected areas of the same wall
patch. The volume must also agree with the triangle. Unsupported
fragments keep their configured rule.

For a cell of wet volume `V` next to a wall patch of area `A`, the
wet corner lies at normal distance `2V/A`. The distance varies
linearly from zero to that height along each open leg. Both means
are `d = V/A` even for unequal grid spacing. A tangential velocity
linear in normal distance therefore has the same effective sampling
distance on both legs. Let `t` be the unit tangent in the transverse
plane and `u` the two aperture velocities. The added wall strain
uses `k = μA/d` and dissipates `k (t·u)²`. The fluid receives
`−k t (t·u)` and the wall the opposite force. These replace the old
transverse contributions on the eligible patch. The transpose and
the explicit stability bound use the same coefficients.

Axial shear retains the full-cell stencil. The new
`CutWallStencil::PrismAperture` reports the transverse distance.
Wall units use the larger of the two distances. Enable the option
before the first step with `enable_prism_aperture_traction()` and
query it with `uses_prism_aperture_traction()`. It carries into
a refined child and is incompatible with wall strips. The Rust
example names the method in the CSV scheme with `-aperture`.
The periodic geometry still has no desktop or RVM recording path.

## What improves with grid density

The comparison uses the [original duct, startup clock and
reference](voxel-cut-prism.md#geometry-time-and-conservation) with
four identical periodic layers and Reynolds number 6.25. These rows
use the original position, centered transport and 512 steps. The
pairs give the original rule followed by the aperture rule. Drag
columns are signed errors in mean surface force. Local shear uses
all eight wall sections and all time intervals in the hold.

| Voxels/m | Ramp drag bias (%) | Hold drag bias (%) | Local shear RMS (%) | Hold Y velocity RMS on partial faces (mm/s) |
|---|---:|---:|---:|---:|
| 16 | −15.09 → −12.13 | −22.05 → −11.67 | 49.83 → 46.93 | 130.19 → 35.12 |
| 32 | −11.80 → −7.50 | +0.79 → +2.26 | 24.68 → 20.72 | 106.45 → 12.47 |
| 64 | −6.28 → −3.72 | +2.16 → −4.07 | 16.72 → 12.81 | 44.71 → 2.70 |
| 128 | −1.24 → −0.22 | +5.08 → +4.01 | 4.92 → 3.77 | 24.49 → 1.82 |

The [velocity comparison](../../tools/prism_flux.py) uses the
window mean of consecutive endpoint velocities. It integrates the
fitted velocity over each wet face segment, splitting at element
boundaries. The RMS gives equal weight to each face. At 128/m the
reference transverse speed on the partially open Y faces is only
5.90 mm/s RMS. The corresponding RMS volume rate error per face
falls from about 71 to 5 mL/s per metre of span. Global mass
conservation does not measure these local errors.

At 64/m and 128 steps, shifting the prism by −¼ and +¼ cell gives
hold drag biases of +1.80% and −0.24% with the original rule and
−5.30% and −6.46% with the new rule. Local shear improves at both
positions. Placement sensitivity remains substantial.

The full comparison uses 37 original runs and 23 with the aperture
option. Exclude one aligned control and one repeated CPU/CUDA case
from the paired counts. Across the 21 remaining inclined pairs,
the magnitude of ramp drag bias and both windows' local shear RMS
errors decreased in every case. Mean hold drag improved in 12,
hold pressure in 17 and momentum drag during the hold in 15.
These are counts over the selected densities, positions, time steps
and schemes. They do not estimate a probability of improvement on
a new design. With donor cell at 128/m and 512 steps, hold drag
bias improved from +7.73% to +6.64% while hold shear force bias
increased from +0.93% to +2.47%.

### The two outer corners

At 128/m the hold velocity error within two grid spacings of a vertex
rises from 42.90 to 47.23 mm/s RMS. On the remaining near-wall faces
it falls from 15.44 to 5.71 mm/s. Sections 4 and 5 contribute 5.54 mN
of the remaining 6.05 mN surface pressure excess. At 64/m these
sections contribute −2.32 mN to a deficit of 2.80 mN. The
[corner comparison](voxel-prism-corners.md) separates errors in
the cells with a single wall plane from those with two different
wall directions and tests an extension to the aperture rule.

## Reproduce the calculation

Use Python with NumPy and SciPy for the fitted calculation. Use a
new filename after `--fields`. The solver writes the complete load
history to standard output. Omit `--aperture` to run the original
rule. The example also supports CPU multigrid.

```sh
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1
cargo build --locked --release --features cuda,parallel --example voxel_cut_prism
driver=target/release/examples/voxel_cut_prism
"$driver" --fields means.csv --aperture cuda-mg 128 512 centered diamond > loads.csv
python3 -B tools/prism_pressure.py "$driver" means.csv loads.csv > comparison.json
cargo test --locked --features cuda,parallel --test voxel_prism_aperture_contract --example voxel_cut_prism -- --include-ignored
```

These are numerical comparisons for a laminar periodic prism.
They cannot establish accuracy for a fully three-dimensional wake,
a turbulent boundary layer or the peak stress at a sharp edge.
