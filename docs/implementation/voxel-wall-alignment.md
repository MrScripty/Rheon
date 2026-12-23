# How grid alignment changes wall shear

For actual bracket translations on a fixed grid and a ramped plate
comparison at fixed wet fractions, see the
[placement and wall-layer study](voxel-bracket-alignment.md).

**A small shift can move the velocity sample almost a full cell.** In a
smooth planar flow on a 16 × 64 × 16 grid at 0.125 s, shifting the grid
by 1/64 of a cell changed the solver's wall traction error from −0.91%
to −2.81%. The wall, fluid and exact flow stayed fixed.

An optional cubic estimate reduces that error on smooth, well-resolved
planar segments. It is sensitive to noise and has limited coverage on
real parts. Requesting the cubic estimate leaves the selected viscous
forces, energy balance, recorded loads and [y+](voxel-wall-units.md)
unchanged. A separate [planar traction option](voxel-planar-traction.md)
changes the momentum update on supported patches.
For a direct test of the applied force and dissipated power on inclined
and concave walls, see the [prism and bracket study](voxel-wall-oblique.md).

## Inspect a computed flow

Run the [bracket example](../../examples/voxel_wall_refinement.rs)
from the repository root. The new path keeps the output separate
from previous runs.

```bash
mkdir -p .generated
out=$(mktemp -d .generated/wall-alignment.XXXXXXXX)
cargo run --locked --no-default-features --example voxel_wall_refinement -- \
    cpu-mg 16 uniform --inlet=0.1 --steps=2 --wall-cubic-csv="$out/bracket.csv"
echo "$out/bracket.csv"
```

The export keeps the endpoint shear columns and adds `cubic_available`,
the XYZ components and magnitude in Pa, `cubic_normal_distance_m` and
`cubic_noise_gain`. Missing estimates have blank numeric fields.
Compare the two estimates over **the same supported patches** and
weight by `area_m2`. Treat missing values as unavailable.

In this 16³ case at 0.0625 s, 100 of 594 patches supported the cubic
estimate. Those patches covered 0.28125 of 1.4198 m² (19.81%). Over
that subset the area-weighted mean shear magnitude was 1.349 mPa for
the solver and 2.409 mPa for the cubic fit. The largest noise gain
was 4.04. Neither estimate has a known exact value here. The discrepancy
is a reason to check refinement, particularly near the [bracket's
inner corner](voxel-bracket-resolution.md).

## A fixed area on the open bracket

At 12 ms, the five [open bracket runs](voxel-bracket-resolution.md)
shared the same twelve accepted intervals and 0.1 m/s inlet. The
supported areas below cover the whole bracket (1.4198 m²) and its
inner face (0.1628 m² at x = 0.42 m, normal +X). The gain columns
give the maximum over the supported surface and over the inset.

The two shear columns compare area-weighted mean magnitudes on **one
fixed inset** of that face. It spans y = 0.5–0.6875 m and
z = 0.375–0.625 m. Its edges fall on grid planes at every resolution.
Every patch in its 0.046875 m² had a cubic estimate on every grid.

| Grid | Supported surface (m²) | Supported inner face (m²) | Max gain | Inset gain | Matched (mPa) | Cubic (mPa) |
|---|---:|---:|---:|---:|---:|---:|
| 32³ | 0.898438 | 0.105469 | 8.01 | 5.20 | 0.94566 | 1.82673 |
| 48³ | 0.952257 | 0.109375 | 7.10 | 7.10 | 1.11586 | 2.22839 |
| 64³ | 1.108398 | 0.133301 | 7.70 | 2.86 | 3.13911 | 4.97705 |
| 96³ | 1.197700 | 0.138889 | 7.40 | 5.97 | 2.42212 | 4.33967 |
| 128³ | 1.281006 | 0.148315 | 7.40 | 3.42 | 4.44365 | 6.80893 |

Both means decreased from 64³ to 96³, then increased by 83.46% for
the matched estimate and 56.90% for the cubic fit from 96³ to 128³.
These measurements leave the inset shear unresolved. The bracket has
no exact reference to establish which estimate is closer.

To repeat the table, follow the [CUDA setup through the definition
of `uniform_bracket`](voxel-bracket-resolution.md#reproduce-both-comparisons).
Change `--wall-units-csv` to `--wall-cubic-csv` in that function,
then run the following in the same shell.

```bash
uniform_bracket 128 c128 --steps=12
for edge in 32 48 64 96
do
    uniform_bracket "$edge" "c$edge" --schedule="$out/c128.history.csv"
done
python3 -B - "$out" <<'PY'
import csv, math, sys
from pathlib import Path
from tools.compare_bracket_walls import read_history

def area(rows):
    return math.fsum(float(r["area_m2"]) for r in rows)

def gain(rows):
    return max(float(r["cubic_noise_gain"]) for r in rows)

root = Path(sys.argv[1])
ref = read_history(root / "c128.csv", 0.012)
for n in (32, 48, 64, 96, 128):
    path = root / f"c{n}.csv"
    assert read_history(path, 0.012, ref)["dt"] == ref["dt"]
    with path.open() as f:
        rows = list(csv.DictReader(f))
    assert all(float(r["time_s"]) == 0.012 for r in rows)
    valid = [r for r in rows if r["cubic_available"] == "true"]
    inner = [r for r in valid if abs(float(r["x_m"]) - 0.42) < 1e-10 and float(r["nx"]) == 1]
    box = [r for r in inner if 0.5 <= float(r["y_m"]) < 0.6875
           and 0.375 <= float(r["z_m"]) < 0.625]
    assert math.isclose(area(box), 0.046875, rel_tol=0, abs_tol=1e-12)
    means = [1000 * math.fsum(float(r["area_m2"]) * float(r[k]) for r in box) / area(box)
             for k in ("magnitude_pa", "cubic_magnitude_pa")]
    print(n, area(valid), area(inner), gain(valid), gain(box), *means)
PY
```

## When the cubic estimate is available

`state.cut_wall_cubic_estimates()` streams one result per cut patch at
the current endpoint. Each successful row contains `wall`, `matched_pa`
and an optional `cubic`. The latter supplies `shear_pa`,
`normal_distance_m` and `noise_gain`. A missing estimator leaves the
operator value intact. A failure in the operator sample or numerical
arithmetic returns an error. Grids without a cut mesh yield no rows.

The [implementation](../../src/voxel_material/viscosity/cut/cubic.rs)
accepts stationary patches whose normal is parallel to a Cartesian axis.
It checks a 3 × 3 neighbourhood of columns for a common wall depth,
a closed face on the solid side and a mesh surface at each projected
centre. Three full fluid layers must fit inside the local grid with
matching positive viscosity throughout the stencil. For each tangent
component it bilinearly interpolates the actual staggered velocities
at the patch's tangential coordinates. Every contributing sample must
be active and visible from the patch. This excludes edges, oblique faces,
many material interfaces and short stencils near block boundaries.

Let `d` be the first layer's distance along the outward normal,
`h` the normal grid spacing and `r = d/h`. For each tangential component
fit a cubic in normal distance through zero at the wall and the speeds
at `d`, `d+h` and `d+2h`. Equivalently, extrapolate speed divided by
distance to the wall using a quadratic. The traction is
`μ (w₀ u₀ + w₁ u₁ + w₂ u₂) / d`.

| Coefficient | Value |
|---|---|
| w₀ | (r + 1)(r + 2) / 2 |
| w₁ | −r²(r + 2) / (r + 1) |
| w₂ | r²(r + 1) / (2(r + 2)) |

The sum of the absolute coefficients bounds the amplification of
velocity error relative to the single secant under a common absolute
error bound on each face. The estimator requires `0.5 ≤ r ≤ 1.5`
within roundoff and a gain at most 8.33. Alternating perturbations
of signs +, −, + give gains of 2.37 at r = 0.5 and 8.20 at r = 1.484375.
The gain helps identify sensitive locations. It does not measure the
actual error in a computed velocity field.

## Exact unsteady reference

The [alignment test](../../src/voxel_material/viscosity/cut/reconstruction/alignment.rs)
prescribes exact staggered velocities at two times, isolating the wall
operator from transport, pressure and time integration. The reference
is planar diffusion between fixed walls at normal coordinates 0 and
H = 0.5 m. Use density ρ = 2 kg/m³, dynamic viscosity μ = 0.02 Pa·s,
kinematic viscosity ν = μ/ρ and speed scale U = 1 m/s.

With `q = s/H` and `A = exp(−ν π² t/H²)`, the X velocity is
`u(s,t) = U [4q(1−q) + A sin(πq)]`. Differentiating gives
`∂u/∂t = ν ∂²u/∂s² + 8νU/H²`. The shear at s = 0 is
`μ U (4 + πA) / H`, or 0.279613 Pa at 0.125 s and 0.217056 Pa at 2 s.

Use the flat top of a fixed solid at y = 0.5 m. Evaluate the central
0.25 m × 0.25 m square, away from the perimeter. The domain is a 1 m
cube with 16 × N × 16 cells. Shift its origin along Y by −φh, with
h = 1/N m and φ in {0, 1/64, 1/4, 1/2, 3/4, 63/64}. At exact alignment
the adjoining wet cell is full, so d/h = 0.5. For the other shifts the
first full sample is one layer farther out and d/h = 1.5 − φ.

The table gives the worst absolute relative error over six alignments
and both times for each resolution. Traction errors use the integrated
X force divided by the exact force on the square.

| N | Operator traction | [Quadratic fit](voxel-validation.md#quadratic-wall-reconstruction) | Cubic fit | Operator power loss | Cubic profile power loss |
|---:|---:|---:|---:|---:|---:|
| 16 | 15.14% | 3.689% | 0.748% | 1.152% | 0.0558% |
| 32 | 7.209% | 0.991% | 0.0497% | 0.211% | 0.00140% |
| 64 | 3.512% | 0.252% | 0.00316% | 0.0453% | 0.0000390% |
| 128 | 1.733% | 0.0633% | 0.000198% | 0.0105% | 0.00000115% |

The exact fourth normal derivative vanishes at this wall. This
particularly favourable profile explains the rapid cubic convergence.
It gives no general fourth-order accuracy guarantee.

### Work and conservation

The fixed wall does zero mechanical work. The fluid dissipates energy
in the layer from the wall to the sample. The reference power per area
is the analytical integral of `μ (∂u/∂s)²` from 0 to d. The matched
wall term contributes `μ u(d)² / d`. It uses the square of the mean
gradient and therefore underestimates the loss when the gradient varies.
The test verifies the sum of the applied fluid forces against the solid
reaction within 10⁻¹³ N and the negative fluid work rate against the
operator's dissipation within 10⁻¹³ W.

The last column integrates the squared gradient of the cubic polynomial
in the test only. Substituting a fitted traction into the solver would
require a corresponding conservative distribution of forces and a new
work and stability analysis. This experiment measures a local layer,
without claiming the entire simulated flow follows the planar solution.

## Reproduce the checks

```bash
cargo test --locked --no-default-features --test voxel_wall_cubic_contract
cargo test --locked --no-default-features --lib planar_wall_alignment -- --nocapture
cargo test --locked --features cuda,parallel --lib planar_wall_alignment_cuda_parity -- --ignored --nocapture
```

The [public API tests](../../tests/voxel_wall_cubic_contract.rs) check
the matched traction, six wall orientations and unavailable estimates.
The direct tests also use a bilinear tangential profile with a cubic
normal dependence, including off-centre triangle fragments on opposite
wall orientations.

The final command needs CUDA hardware on x86-64 Linux. On an RTX 5090
Laptop GPU, one complete viscous update on each of the six 16 × 32 × 16
grids produced the same face velocities and wall reactions as the CPU.
The maximum relative dissipation difference was 1.43 × 10⁻¹⁴ or less.
Both implementations passed the work and kinetic energy checks. CUDA
assembles the bulk strains. Both paths use the same host wall pass.
