# Quadratic stress in the evolving wake

**Keep linear SST as the default.** Over ten paired backward-facing
step runs, including two four-plane cases, coupling QCR2000 improved
the reattachment location but increased the streamwise velocity RMS
error at 179 samples in every final window. This study concerns the
[graded CPU solver](voxel-layered.md). It is separate from water and
air transport and gives no qualification for turbulent CAD wall loads.

## What advanced

Call [`enable_quadratic_stress()`](../../src/voxel_material/layered/coupled.rs)
before the first accepted step. The model averages incident staggered
shears in each cell and returns the quadratic correction to the same
edges by a volume-weighted transpose. Each edge supplies both momentum
components. Missing wall rows contribute zero. The isotropic term
remains in modified pressure. The fixed-field [pointwise diagnostic](voxel-quadratic-stress.md)
uses a different gradient stencil.

A cell mean can hide alternating edge stresses. For mixed strain rate
s, molecular kinematic viscosity ν, harmonic total viscosity H, lagged
correction c and incident volume-weighted mean old k equal to B, the
[edge stress](../../src/voxel_material/layered/stress/bounded.rs) per
unit density is

```text
ν s + clamp((H − ν) s + c, −B, B).
```

This necessary bound on modeled shear cannot establish tensor
realizability. The implicit Y lines first try the ordinary tridiagonal
result. A violation triggers a piecewise linear solve with a line
search. Failure rejects the trial. The production terms use the
retained dissipative contribution. The lagged correction is work-free
on the old velocity. Its work on the actual stages can differ from
zero. The [kinetic budget](../../src/voxel_material/layered/energy.rs)
checks stress, transport, boundary work and projection on the accepted
clock. See `quadratic_report()` for the accepted result.

## Matched results

The [benchmark](voxel-backstep-reference.md) reports reattachment at
6.26 ± 0.10 step heights. The baseline uses four cells per H, 20 lower
and 64 upper layers, one periodic plane and limited momentum. The
following means use 80–120 s.

| Metric | Linear | QCR2000 |
|---|---:|---:|
| Reattachment in H | 6.7388 | 6.6201 |
| Lower pressure coefficient RMS error | 0.01289 | 0.01406 |
| Skin friction coefficient RMS error | 0.000299 | 0.000235 |
| U RMS error, 179 points, m/s | 0.06135 | 0.06698 |
| V RMS error, 179 points, m/s | 0.02727 | 0.02801 |
| Applied modeled shear RMS error, 179 points, mPa | 1.715 | 1.693 |
| Applied modeled shear RMS error, 119 points, mPa | 1.8835 | 1.8879 |

Halving the time step changed coupled reattachment to 6.6221 H and
reduced summed absolute splitting work from 5.24 × 10⁻⁵ to 2.39 × 10⁻⁵ J.
On the finer half-step grid with eight cells per H the two predictions
were 6.6264 and 6.5117 H. In the baseline the cell limiter was active
for 57 of 6,480 intervals, ending at 1.78125 s. No edge bound activated
in the twenty benchmark runs. The [manufactured line](../../src/voxel_material/layered/stress/bounded/tests.rs)
and [integration fixtures](../../tests/voxel_layered_edge_bound.rs)
exercise saturation separately. Peak coupled kinetic residual over the
study was 3.27 × 10⁻¹⁵ J. Common histories in 241 CSVs reproduced the
earlier runs exactly, excluding the appended edge counts.

At the 119 matched points the joint normal and shear error fell from
64.66% to 37.31% when evaluated on the original fields. With QCR2000
evolving the flow the result was 41.36%. The [applied shear error
decomposition](../../tools/graded_coupled_shear.py) on the baseline
gives −0.19109 mPa from the direct correction, +0.05055 from the change
in viscosity, +0.14711 from ∂U/∂y and −0.00220 from ∂V/∂x. These
contributions sum to an increase of about 0.00437 mPa.

## Momentum and stress gradients

The [regional check](../../tools/graded_coupled_regions.py) compares
eight adjacent regions and their union, from the floor to actual
recorded face heights on each single-plane grid. It checks the shared
fluxes, storage, timing, additivity and top flow against saved profiles.
The largest interval residual was below 5.03 × 10⁻¹⁶ N s. At y/H = 1
over x/H = 1–6 in the last baseline window, the change in top advection
was −1.741 mPa and the change in modeled shear was +0.717 mPa. Mean
top vertical speed increased by 1.692 mm/s. All changes are quadratic
minus linear. Interpret normal stress together with modified pressure.

The [weak curl comparison](../../tools/graded_coupled_curl.py) removes
the gradient of pressure. For unit density, S = −⟨u′v′⟩ and
N = (⟨u′²⟩ − ⟨v′²⟩)/2, the Z component of curl of the stress divergence
is Sₓₓ − Sᵧᵧ + 2Nₓᵧ. Transfer both derivatives to a product of compact
weights. Each factor on a width W is 30 t²(1−t)²/W with t in [0,1].
The weight and first derivative vanish on the boundary. Three-point
Gaussian quadrature integrates the bilinear interpolant times the
polynomial weights. Repeating the calculation with an interior knot
omitted in either or both directions probes sensitivity to sampling.

Over x/H = 1.5–5.5 and y/H = 0.5–1.5 the final baseline window gives
−0.01150 s⁻² from the measured stresses, +0.01190 for linear,
+0.00941 for QCR2000 applied to the original state and +0.01462 on
the coupled state. The measured shear contribution alone is
−0.01033 s⁻². Across all ten pairs and the tested knot omissions on
this support, the applied and combined shear contributions remained
positive. This sign difference is specific to the chosen support.
The weak comparison is a test of sampled fields. It does not recover
the full discrete stress operator or quantify experimental uncertainty.

## Reproduce

Use the two reference fetches in the [fixed-field study](voxel-quadratic-stress.md#reproduce)
to populate `ref`. From the repository root use fresh output paths.

```sh
mkdir -p .generated
work=$(mktemp -d "$PWD/.generated/stress-retry.XXXXXXXX")
cargo build --release --locked --no-default-features --example voxel_graded_backstep
cp target/release/examples/voxel_graded_backstep "$work/bin"
python3 -BS tools/graded_coupled_study.py "$ref" "$work/study" --run "$work/bin" --jobs 4
python3 -BS tools/graded_coupled_study.py "$ref" "$work/study" --compare "$work/report" --jobs 4
```

Open `report/index.html` offline. The report includes three windows per
case, 10,740 profile samples, 810 regional rows, 90 full stress curl
rows and 900 shear curl rows. The four-plane runs have no regional
histories. Preserve their distinction from a zero regional difference.
