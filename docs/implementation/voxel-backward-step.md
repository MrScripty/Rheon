# Flow over a backward-facing step

**Rheon can simulate separated flow over a stationary step. Its wall
friction is still too weak for engineering loads.** The mean return
to forward flow on the four-cell grid moves from 5.96 to 5.23 step
heights as the averaging interval moves later. The measured location
is 6.26 ± 0.10. Looking at the 30 s snapshot alone gives 6.38 and
hides that drift.

These results use the uniform solver. The [graded solver](voxel-layered-step.md)
now covers this geometry too. Its tests include matched laminar
intervals, stronger wall grading and longer comparisons with the
same experimental measurements.

## Supported geometry and loads

[OpenSstSimulation](../../src/voxel_material/step/open_sst.rs)
supports fixed full-cell boxes and masks on a uniform grid. For this
case use the [step constructor](../../src/voxel_material/step/backward_step.rs).
The lower upstream corner of the grid is solid up to X index `lip`
and Y index `height` and spans periodic Z. Flow enters at X− above
the step and leaves at a pressure boundary at X+. Both horizontal
walls and the riser are stationary and no slip. The bottom of the
step and its upstream side are dry. The opening flux uses only the
unobstructed inlet. This geometry does not relax the clearance
requirements for ordinary immersed boxes or masks.

- The [distance calculation](../../src/voxel_material/viscosity/channel_sst/distance.rs)
  finds the shortest distance from each wet cell centre to the
  surfaces of closed solid cells or external no-slip walls. It sweeps
  each axis, accounting for unequal spacings, corners and periodic
  images. Embedded geometry costs one additional f64 per cell.
- At each wall the molecular scalar flux uses k = 0 and
  ω = 60ν/(0.075 d²), with d half the spacing **normal to that face**.
  This can differ from the nearest wall distance used for SST blending.
  Dry cells do not contribute to means, scalar transport or bulk work.
  The step uses [strain-work production](voxel-sst-plate.md#which-flow-energy-feeds-k).
- [`step_with_wall_loads`](../../src/voxel_material/step/aligned_wall.rs)
  publishes one panel per exposed no-slip face on an accepted step.
  The normal points from wall to fluid. The wall force is
  area × (shear − pressure × normal). The shear samples the velocity
  after transport and before viscous diffusion, including constrained
  samples at the inlet. The two signed molecular fluxes into the fluid
  use the old fields. Pressure comes from the accepted projection.
  The wall trace extrapolates modified pressure from wet cells.
  The exterior momentum balance instead uses adjacent cell pressure.
  At the physical wall the isotropic term 2ρk/3 vanishes. Extrapolation
  from a coarse first cell is an additional source of error.
- A uniform pressure shift changes the integrated force on the
  two wetted step faces. Include all other wet boundary planes in
  the momentum balance. The shear diagnostic includes forces on
  prescribed velocity samples. The applied momentum change also
  depends on constraint reactions and the discrete pressure gradient.

This is an experimental API for a single incompressible fluid.
The desktop, recordings, moving and cut CAD walls, coupled grids
and heat transfer do not support this SST configuration. The
pressure projection can use CUDA multigrid. Bulk stress can also
run on CUDA through a separate opt-in. Turbulence transport stays
on the host.

## Independent laminar check

Use the [laminar driver](../../examples/voxel_backward_step/main.rs)
in a 4 × 2 × 1 m box with a 1 × 1 m step. Set density to 1 kg/m³,
ν = 0.01 m²/s, k = 0 and ω = 1 s⁻¹. Above the step the initial
velocity is U = 4q(1 − q) m/s with q = y/(1 m) − 1. The rest is
quiescent. Advection vanishes in this first interval. For N cells
per metre use Δt = 0.025/N s and four cells in Z.

The [independent calculation](../../tools/backstep_laminar.py)
applies the staggered viscous increment and solves the 2D pressure
system by banded Cholesky factorization. Across 36 runs with three
transport choices and CPU, CPU multigrid and CUDA multigrid pressure,
maximum errors were 3.08 × 10⁻¹⁴ m/s in velocity, 3.56 × 10⁻¹² Pa
in pressure and 9.87 × 10⁻¹³ N in pressure force. This checks the
discrete first step. The three transport choices should coincide here.

The initial plateau force also has an independent continuum value
of 0.040 N from the parabolic wall gradient. Sampling at half a cell
with a one-sided linear derivative gives a relative bias of −1/(2N).

| N | Computed shear force (N) | Error |
|---:|---:|---:|
| 4 | 0.035000 | −12.50% |
| 8 | 0.037500 | −6.25% |
| 16 | 0.038750 | −3.125% |
| 32 | 0.039375 | −1.5625% |

## Turbulent inflow and measurement coverage

The [physical reference](voxel-backstep-reference.md) describes
the [Driver and Seegmiller data](https://tmbwg.github.io/turbmodels/backstep_val.html).
Use H = 1 m, Uref = 1 m/s, ρ = 1 kg/m³ and Re_H = 36,000. The grid
runs from −4 to 14 H or 40 H, with the floor at 0, plateau at 1 H
and roof at 9 H. The periodic span is 1 H with four cells. The
spanwise-uniform seed and inlet make this effectively a 2D test of
the 3D operator. No span convergence is inferred.

The [inlet](../../tools/backstep_inlet.py) uses only the measured
profile at −4 H. It joins the velocity and variances linearly to
zero at both walls across unmeasured gaps of 0.1 H and 0.8 H.
See the [inlet study](voxel-inlet-gaps.md) for alternative profiles.
Integrate U and k over each inlet cell and sample V at its upper
edge. Assume the missing spanwise variance equals the mean of the
other two. This gives k = 0.75(⟨u′²⟩ + ⟨v′²⟩). Use
ω = √k/(⁴√0.09 L) with L = 0.10 H unless specified. Neither ω
nor L is measured. The inlet discharges 7.31255 m³/s on every grid.
The initial streamwise field and turbulence profiles extend across
the channel at the same heights, with zero initial transverse speed
and a quiescent layer below the lip. The lower layer and any outlet
backflow use k = 10⁻⁶ m²/s² and ω = 10 s⁻¹. The outlet pressure is zero.

The [comparison](../../tools/backstep_transient.py) uses only the
measurement locations covered by every run. It interpolates along
each horizontal wall separately, and bilinearly in the flow.
No extrapolation beyond the sampled grid is used.

- Score signed friction Cf = 2τx/(ρUref²) and ΔCp from the pressure
  difference divided by ½ρUref². Keep taps through 13 H. Subtract the
  lower pressure at 11 H from both walls in each data set and exclude
  that forced match. The joint comparison covers 12 of 13 friction
  points, 17 of 20 floor pressure points and 6 of 7 roof points.
- Use the first negative-to-positive recovery after the most
  negative downstream Cf. Leave missing crossings blank. A single
  zero on a coarse grid cannot establish the recirculation length.
- Compare both velocity components at 25 of 28 measured heights
  at each of 1, 4, 6 and 10 H downstream. Neither the imposed inlet
  nor a reconstructed spanwise variance is scored.
- Save every second. For window comparisons, first average the
  signed tractions, velocities and pressures at each position with
  equal weights. Then calculate crossings and RMS errors. The
  statistics describe these samples, without a claim of stationarity.

## Refinement and sensitivity

These are averages of the ten samples from 21 to 30 s using limited
linear momentum transport. The X and Y density are equal in the
first series. The ceilings on Δt are 125, 62.5, 40 and 31.25 ms
respectively. The solver can shorten any interval for stability and
to land on a sample. The reference reattachment is 6.26 ± 0.10 H.
All errors below are dimensionless absolute RMS differences.

| Cells/H | Return x/H | Min downstream Cf | Cf error | Floor ΔCp error | Roof ΔCp error | U error at 6 H | V error at 6 H |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 2 | 5.205 | −0.000009 | 0.001388 | 0.14083 | 0.07734 | 0.21339 | 0.07590 |
| 4 | 5.955 | −0.000067 | 0.001341 | 0.11342 | 0.06615 | 0.14300 | 0.05773 |
| 6 | 6.515 | −0.000132 | 0.001296 | 0.06735 | 0.03116 | 0.12245 | 0.04177 |
| 8 | 6.661 | −0.000194 | 0.001254 | 0.04122 | 0.02195 | 0.11635 | 0.03906 |

At 8 cells/H the U errors at 1, 4 and 10 H are 0.05837, 0.08917
and 0.17127. The most negative measured Cf is −0.00102. Even
the most negative numerical panel on this grid has only 19% of
that magnitude. Pressure and velocity improve substantially, while
the absolute friction error falls by just 9.6%. The reattachment
error changes sign. These results cannot establish grid convergence.

### What changes the answer

Unless specified, change one parameter from the four-cell run and
use the same ten samples.

| Change | Return x/H | Floor ΔCp error |
|---|---:|---:|
| Original | 5.955 | 0.11342 |
| Outlet at 40 H | 5.945 | 0.11551 |
| Half time-step ceiling | 5.960 | 0.11238 |
| Centered momentum | 5.998 | 0.11022 |
| Donor-cell momentum | 4.792 | 0.13343 |
| Assumed L = 0.05 H | 6.271 | 0.10615 |
| Assumed L = 0.20 H | 5.753 | 0.11817 |
| Average seconds 71–80 | 5.231 | 0.02437 |

Moving the outlet has little effect on the early crossing, though
the longer domain has yet to experience a full flow-through time.
The shorter L gives an apparently excellent crossing while the
most negative Cf is only −0.000062. Changing L also changes the
initial ω field above the lip. No parameter was fitted to the
downstream measurements. Later samples matter even at two cells/H,
where the crossing moves from 5.205 to 4.248 H.

With a common 31.25 ms ceiling, doubling X resolution alone from
4 × 4 to 8 × 4 cells/H changes the pressure error from 0.11238 to
0.11126. Doubling Y alone to 4 × 8 gives 0.04379. A second sequence
uses a common 20 ms ceiling.

| X × Y cells/H | Return x/H | Cf error | Floor ΔCp error | U error at 6 H |
|---|---:|---:|---:|---:|
| 2 × 2 | 5.062 | 0.001387 | 0.14074 | 0.21070 |
| 4 × 4 | 5.967 | 0.001341 | 0.11196 | 0.14107 |
| 6 × 6 | 6.525 | 0.001295 | 0.06557 | 0.12209 |
| 4 × 8 | 6.617 | 0.001255 | 0.04280 | 0.11539 |
| 4 × 12 | 6.654 | 0.001174 | 0.02877 | 0.11075 |

The incoming layer remains under-resolved. At x/H = −1.804 the
12-layer-per-H run gives Cf = 0.000530 against 0.00285. At
x/H = 3.804 it gives −0.000272 against −0.00102. The magnitudes
are only 19% and 27% of those measured. Based on the upstream
Cf = 0.00288, the expected first-cell y⁺ is about 683 divided by
the number of Y cells per H, or 57 at 12 cells/H. The 256-cell
axis limit permits at most 28 cells/H on a uniform, step-aligned
grid. Even that places the first cell near y⁺ = 24. Resolving the
wall layer locally and verifying the incoming boundary layer on a
straight channel are higher priorities than fitting the crossing.

## Numerical checks

The [audit](../../tools/backstep_audit.py) covers 22 histories,
19,132 accepted intervals, 615 retries and 760 one-second samples.
The largest divergence was 4.57 × 10⁻¹² s⁻¹. The largest absolute
momentum closure error was 5.66 × 10⁻¹⁴ N s and the largest difference
between panel sums and recorded forces was 1.45 × 10⁻¹⁵ N or less.
The cross-section flux from sampled velocities agreed with the imposed
flux to 1.57 × 10⁻¹² m³/s. Scalar budget defects were below
7.36 × 10⁻¹⁹ m²/s² for k and 3.43 × 10⁻¹⁶ s⁻¹ for ω.

One two-cell case repeated the CPU multigrid run with CUDA pressure.
The largest differences across all saved fields were below
4.62 × 10⁻¹³ m/s in streamwise speed and 6.69 × 10⁻¹² Pa in
pressure. [Integration tests](../../tests/voxel_backward_step.rs)
also exercise the optional CUDA bulk stress with a nonuniform span.
The [obstacle tests](../../tests/voxel_sst_obstacle.rs) use ordinary
boxes and a mask. These consistency checks do not establish physical
accuracy.

## Reproduce

Run from the repository root with Python 3.10 or newer. The first
command after creating the temporary directory downloads the three
[measurement tables](voxel-backstep-reference.md). Keep them external.
The following commands run the CPU cases. Build with `--features cuda,parallel`
in place of `--no-default-features` and set `gpu=cuda` for the additional
GPU cases on a supported machine.

```sh
set -eu
work=$(mktemp -d)
python3 -B -S tools/backstep_reference.py --fetch "$work/ref"
cargo build --release --locked --no-default-features \
    --example voxel_backward_step --example voxel_sst_backstep
gpu=
bin=target/release/examples
mkdir "$work/laminar" "$work/cases"
for n in 4 8 16 32; do
    for mode in donor limited centered; do
        for backend in cpu mg $gpu; do
            arg=$backend
            if [ "$backend" = cpu ]; then arg=; fi
            "$bin/voxel_backward_step" "$n" "$mode" $arg \
                > "$work/laminar/${backend}_${mode}_$n.csv"
        done
    done
done
python3 -B -S tools/backstep_laminar.py "$work"/laminar/*.csv > "$work/laminar.csv"

while read -r run nx ny length end dt samples mode backend; do
    if [ "$backend" = cuda ] && [ -z "$gpu" ]; then continue; fi
    python3 -B -S tools/backstep_inlet.py "$work/ref" "$ny" "$length" > "$work/in.csv"
    "$bin/voxel_sst_backstep" "$work/in.csv" "$work/cases/$run" \
        "$nx" "$end" "$dt" "$samples" "$mode" $backend
done < examples/voxel_sst_backstep/series.txt

python3 -B -S tools/backstep_audit.py "$work"/cases/* > "$work/audit.csv"
python3 -B -S tools/backstep_transient.py "$work/ref" "$work"/cases/* > "$work/comparison.csv"
python3 -B -S tools/backstep_transient.py "$work/ref" "$work"/cases/* \
    --mean 21 30 > "$work/mean.csv"
python3 -B -S tools/backstep_transient.py "$work/ref" "$work"/cases/later* \
    --mean 71 80 > "$work/late.csv"
python3 -B -S -m unittest discover -s tools -p 'test_backstep*.py'
```

The [series](../../examples/voxel_sst_backstep/series.txt) lists
run name, X and Y cells per H, assumed length in H, downstream
extent in H, time-step ceiling in seconds, sample count, momentum
scheme and optional pressure backend. The [transient driver](../../examples/voxel_sst_backstep/main.rs)
requires a new output directory for each run. Keep the complete
metadata, inlet, steps, fields and walls together. A failed run
can leave partial files. Check the audit before using the results.
