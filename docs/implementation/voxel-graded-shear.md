# Measuring shear behind a backward-facing step

The [120 s inlet study](voxel-inlet-gaps.md#remaining-velocity-error)
found a large near-floor velocity deficit even when the reattachment
position agreed with the experiment. The graded CPU solver can now
report how much X momentum crosses an interior horizontal panel through
molecular stress, modeled turbulent stress and transport. This allows
separate comparisons with velocity and with the measured correlation
of velocity fluctuations.

## Sample the stress that moved the fluid

On a [layered solver](voxel-layered.md), call
[`enable_xy_shear(&[i1, i2])`](../../src/voxel_material/layered/shear.rs)
before the first accepted advance. Select distinct interior X faces,
using indices 1 through nx − 1. Repeating the identical selection
before advancing reuses the buffers. Each selected plane needs two
buffers of (ny − 1) × nz records of eight doubles under the original
memory limit. Four sections on a 144 × 72 × 4 grid add 145,408 bytes
of array payload. The default selection costs no heap storage.

After an accepted interval, `xy_shear([i, j, k])` returns the sample at
(i Δx, y[j], (k + ½) Δz) in mesh coordinates. The step experiment
subtracts 4 H from the mesh X coordinate. A sample requires four wet
cells on a selected plane. Boundary and blocked rows, unavailable
planes and positions before the first accepted step return `None`.
A failed or cancelled advance preserves all previous samples.

The [stress update](../../src/voxel_material/layered/stress.rs) uses
S = ∂U/∂y + ∂V/∂x. The first term uses U after the implicit vertical
solve and before pressure correction. The second uses V at the start
of the interval. The four incident cell viscosities ν + νt enter
a harmonic mean weighted by the adjacent layer widths. Call the
result νe. The sample records the following quantities.

| Field | Computation and sign |
|---|---|
| `total_pa` | ρ νe S from the shared stress. A positive value accelerates the lower U volume in +X. |
| `molecular_pa` | ρ ν S. |
| `modeled_pa` | ρ max(νe − ν, 0) S. The maximum handles roundoff when subtracting molecular viscosity. |
| `advective_pa` | ρ times transported U times the volume rate through the upper panel of the lower U volume, divided by panel area. A positive flux removes X momentum from that volume. |
| `centered_pa` | The same volume rate with U interpolated linearly to the panel at its physical height. |

The [transport calculation](../../src/voxel_material/layered/advection.rs)
records the actual transported value once per shared panel. With
limited transport the reported flux is the mean of both stages. For
adjacent widths a below and b above, the interpolant gives the upper
speed weight a/(a + b). Centered minus actual flux expresses the
change in force on the lower volume per unit area, in Pa. It measures
the effect of one choice of transport relative to this interpolant.
It can be signed and is distinct from the measured turbulent stress.
Other errors can arise in X transport, pressure and the two turbulence
equations.

The [public tests](../../tests/voxel_layered_shear.rs) check signed
channel shear, both wall reactions, work, production, transport with
both signs of flow and local momentum after pressure correction. They
also check memory accounting and the accepted state after rejection
and cancellation.

## Compare with the experiment

The [step example](../../examples/voxel_graded_backstep/shear.rs)
writes `shear.csv` at x/H = 1, 4, 6 and 10 once per simulated second.
Each sample comes from the accepted interval that ends at that time.
It averages the actual local products across the span. Summing a
second of impulses or multiplying two mean fields gives a different
quantity. Velocity samples use the projected flow at layer centers.
Shear lives at layer boundaries.

The [comparison tool](../../tools/graded_shear_compare.py) takes means
at each edge over consecutive windows before interpolating in height.
For each station it uses the 25 [measured heights](voxel-backstep-reference.md)
between 0.25 and 8.75 H inclusive used for U and V. The signed modeled
covariance u′v′/Uref² is −modeled_pa/(ρ Uref²). Both ρ and Uref are
one in SI units in this experiment. The reference reader already
applies the factor of 10⁻³ to the measured covariance. Bias is modeled
minus measured. A peak is the signed value of greatest magnitude at
a covered measurement position. Numerical and molecular shear are
reported separately. These comparisons assume the SST model represents
the turbulent fluctuations. They exclude resolved time covariance.

### Compare matching regions of fluid

Use `--band 0.5 1` to compare the region from half the step height
to the lip elevation. Both edges must be interior faces in every
case. The tool averages the saved U profiles over the band, weighted
by the true layer widths. It integrates the linear interpolant of
measured U exactly between the two faces. It reports the original
stress and momentum transport at both edges, with the measured
covariance interpolated to each edge. It rejects missing faces,
partial layers and extrapolation. The band comparison uses all
covered data within the requested band, including any observations
outside the default point comparison range.

The [velocity output](../../examples/voxel_graded_backstep.rs)
averages the two neighboring cell-centered estimates of U at each X
station. The three staggered U faces contribute weights ¼, ½ and ¼.
This horizontal averaging remains in the band comparison. The shear
sample uses a single X face.

## What the common clock shows

The results below use the mean of the 40 samples from 81 through
120 s. The physical units are scaled with H = 1 m, Uref = 1 m/s
and density 1 kg/m³. All runs have four cells across a 1 H periodic
span. The `both` inlet uses the steeper assumptions at both walls.
The experimental reattachment distance is 6.26 ± 0.10 H.

### What improves when voxel density doubles?

The 16 main runs give eight pairs for each direction. Each pair
keeps the inlet, momentum method, other spacings and time steps
fixed. Doubling the X density from 4 to 8 cells per H reduced the
pooled covariance error in all eight pairs. Vertical velocity improved
in seven and streamwise velocity in four. Floor pressure improved
in all four donor cases and worsened in all four limited cases.

The table uses 72 Y layers with steeper inlet profiles at both
walls. The velocity scores pool 25 heights at each of four stations.
The pressure and friction scores use 17 and 12 floor positions
respectively. Each score is an RMS error in dimensionless units.

| Momentum | X cells/H | Return x/H | U | V | Floor Cp | 1,000 × Cf |
|---|---:|---:|---:|---:|---:|---:|
| Donor | 4 | 5.073 | 0.03523 | 0.02364 | 0.04964 | 0.472 |
| Donor | 8 | 5.097 | 0.03559 | 0.02315 | 0.04840 | 0.470 |
| Limited | 4 | 6.250 | 0.04166 | 0.02154 | 0.01672 | 0.247 |
| Limited | 8 | 6.146 | 0.04044 | 0.02149 | 0.01890 | 0.265 |

With limited momentum the finer X grid raised U/Uref at (6, 0.3)
from 0.11956 to 0.12692. The measured value is 0.248. The predicted
reattachment moved just outside the experimental range.

Doubling Y from 36 to 72 layers reduced errors in reattachment,
floor and roof pressure, friction, vertical velocity and covariance
in every main pair. Streamwise velocity error at 6 H grew in all
eight pairs. The pooled streamwise error fell in the four donor
pairs and rose in the four limited pairs. Different outputs on the
same mesh can give different impressions of accuracy.

Across all 32 runs, including the separate mesh and scalar controls,
the solver took 207,360 steps without retries. The maximum absolute
net volume rate was below 1.87 × 10⁻¹⁴ m³/s. The peak momentum and
scalar Courant numbers were 0.825 and 0.838. The earlier 4,088-step
schedule gave a return at 6.249 H and U/Uref = 0.11978 for the
limited case with 4 X cells per H, 72 layers and the steeper inlet.
Changing the schedule had little effect on these two results.

### Does the height sampler explain the loss of speed?

Keep four X cells per H, the `both` inlet, limited momentum and donor
transport of k and ω. At x/H = 6 and y/H = 0.3 the measured speed
is 0.248. The coarse 36-layer solution gives 0.16011 and the 72-layer
solution gives 0.11956. To separate reporting from the flow solution,
average each pair of fine layers below the lip onto its exact parent
by width. Sample that same fine solution at 0.3 H using the original
coarse centers. The result is 0.12995. On this fine solution the
difference in sampling accounts for 0.01039 of the 0.04055 change.
It cannot account for the full speed deficit.

The fine layer from y/H = 0.1408323458123931 to 0.5 lies entirely
within the measurements. The measured piecewise linear profile
averages 0.26090 over the layer. The numerical mean is 0.12770.
This check requires no extrapolation through the unmeasured gap next
to the downstream floor.

### Which part of the grid matters?

Using the same flow settings, split the lower and upper portions of
the Y grid independently. The numbers in the first two columns count
layers below and above the lip. U is sampled at (6, 0.3) in step
heights. The last two columns give RMS discrepancies over the 25
heights at x/H = 6. The covariance error is multiplied by 1,000.

| Below | Above | Return x/H | U/Uref | U RMS | 1,000 × covariance RMS |
|---:|---:|---:|---:|---:|---:|
| 4 | 32 | 4.798 | 0.1601 | 0.04205 | 1.291 |
| 4 | 64 | 4.928 | 0.1517 | 0.04390 | 1.290 |
| 8 | 32 | 6.103 | 0.1306 | 0.04874 | 1.042 |
| 8 | 64 | 6.250 | 0.1196 | 0.05170 | 1.036 |
| 12 | 64 | 6.662 | 0.0949 | 0.06195 | 0.750 |
| 20 | 64 | 6.739 | 0.0914 | 0.06499 | 0.711 |

Changing the initial lower grid from four to eight layers moves the
return point by about 1.3 H. Doubling the upper layers moves it by
about 0.14 H. Further splitting the widest lower layers preserves
both wall spacings. The result at 20 layers predicts reattachment
0.48 H too late even though the 8-layer estimate was within 0.01 H
of the reported center. The 20-layer return positions from the last
four ten-second means lie between 6.737 and 6.743 H. Those windows
do not establish statistical independence.

The decrease in the measured band speed persists with refinement.
Using 8, 12 and 20 lower layers at fixed 64 above, the computed
averages over the same 0.14083 to 0.5 H band are 0.12770, 0.11108
and 0.10786. The corresponding means over 0.5 to 1 H are 0.46110,
0.45212 and 0.44816 against 0.53290 measured. These bands share
exact faces on all three grids.

### What reaches the lower wake?

At y/H = 0.5 every grid has an actual stress row. Compute the transfer
of X momentum **toward the floor** per unit area. From the observations
the mean-flow contribution is −ρ U V and the turbulent contribution
is −ρ u′v′. In Rheon take −advective_pa and modeled_pa, averaged
separately. Molecular shear is excluded from both sums. The solver
flux already includes the effect of its transport scheme. Adding
`numerical_pa` again would count that effect twice. The solver's
sampled flux can include resolved motion and time discretization
effects absent from the product of the two measured means.

The table uses the 20/64 mesh with the same limited momentum, donor
scalars and inlet as above. Units are millipascals.

| x/H | Measured −ρ U V | Computed advection | Measured −ρ u′v′ | Modeled shear | Measured sum | Computed sum |
|---:|---:|---:|---:|---:|---:|---:|
| 4 | 13.858 | 1.606 | 11.110 | 7.231 | 24.968 | 8.837 |
| 6 | 35.793 | 9.282 | 8.240 | 7.322 | 44.033 | 16.604 |
| 10 | 22.618 | 8.023 | 4.510 | 4.420 | 27.128 | 12.443 |

At 6 H, 26.51 of the missing 27.43 mPa lies in the advective
comparison. The measured mean U and V at this point are 0.369 and
−0.097 m/s. The interpolated numerical profiles give 0.223 and
−0.0418 m/s. The separate numerical shear relative to linear transport
is −0.052 mPa and molecular shear is +0.023 mPa. Neither term can
close this local gap. The discrepancy in advection includes the effect
of the velocity deficit itself. Establishing its cause requires
a wider momentum balance.

Farther upstream at 4 H the strongest measured covariance has magnitude
0.01202 at y/H = 0.4. The model reaches 0.00796 at 0.7. At 6 H both
peaks occur at 0.5. The [regional momentum balance](voxel-graded-balance.md)
integrates all accepted intervals between these stations. It compares
the pressure rise, normal stress, accumulation and vertical advection
with those farther downstream.

### Does another SST calculation also miss the near-floor speed?

At x/H = 6 the [published CFL3D SSTm calculation](voxel-backstep-reference.md#check-against-published-cfd)
gives U/Uref = 0.09730 at y/H = 0.3. The measurement is 0.248.
At y/H = 0.5 the magnitude of its normalized covariance is 0.00828
against 0.00824 measured. A similar velocity deficit and a good
local covariance can therefore occur together in an independent
calculation. Its turbulence model, inlet, domain and numerical method
differ from this study. These values cannot establish a common cause
or replace the comparison with the experiment.

To verify, use the pinned numerical reference directory from the
linked comparison. Run with the full repository as the working
directory.

```sh
python3 -B -S - "$work/cfl3d" <<'PY'
from pathlib import Path
import sys
sys.path.insert(0, "tools")
import backstep_cfl3d
from backstep_compare import sampler
data = backstep_cfl3d.load(Path(sys.argv[1]))
print(sampler(data.u[6])(0.3), sampler(data.uv[6])(0.5))
PY
```

### How much can the scalar transport choice explain?

All eight pairs at four X cells per H use identical clocks and change
only streamwise k and ω transport. The [limited scalar method](voxel-graded-scalars.md)
reduces U profile RMS error at 6 H by 0.25% to 1.82% and covariance
RMS error there by 0.41% to 2.69%. The lower-wall pressure error
improves in one pair and friction in three. Upper-wall pressure error
increases in all eight. Keep the default scalar method.

On the 8/64 grid with limited momentum and both inlet gaps modified,
U at (6, 0.3) changes from 0.11956 to 0.12411, and reattachment
moves from 6.250 to 6.182 H. Combined downward transfer at (6, 0.5)
changes from 17.650 to 17.880 mPa. Improving the isolated scalar
translation test has only a small effect on this deficit.

## Reproduce

Use Python 3.10 or newer. Skip the fetch if the pinned reference files
are already available. The [inlet definitions](voxel-inlet-gaps.md)
retain the linear and steeper two-wall assumptions. Keep the mixing
length at 0.1 H, grading at 5, downstream length at 14 H and span at
1 H with four cells. The first 16 cases independently vary the inlet,
momentum transport, X spacing and number of Y layers. All runs use
the same 6,480 accepted intervals and cover 120 s. A prescribed step
outside the stability limits stops the run.

```sh
set -eu
work=$(mktemp -d)
python3 -B -S tools/backstep_reference.py --fetch "$work/ref"
cargo build --locked --release --no-default-features --example voxel_graded_backstep
bin=target/release/examples/voxel_graded_backstep
mkdir -p "$work/cases/donor" "$work/cases/limited"
python3 -B -S - > "$work/clock.csv" <<'PY'
print("step,time,dt")
step = ticks = 0
for second in range(120):
    if second < 9:
        intervals = [4] * 32
    elif 16 <= second < 28:
        intervals = [1] * 128
    elif second < 40:
        intervals = [2] * 64
    else:
        intervals = [3] * 42 + [2]
    for dt in intervals:
        ticks += dt
        step += 1
        print(step, format(ticks / 128, ".11g"), dt / 128, sep=",")
PY
for n in 4 8; do
    for name in linear both; do
        set --
        if [ "$name" = both ]; then
            set -- --ledge .1 .8 --roof .1 .8
        fi
        inlet="$work/${name}_${n}.csv"
        python3 -B -S tools/backstep_inlet.py "$work/ref" "$n" .1 --grading 5 "$@" > "$inlet"
        for x in 4 8; do
            for mode in donor limited; do
                out="$work/cases/$mode/${name}_x${x}_y${n}"
                "$bin" "$inlet" "$out" "$x" 14 .03125 120 4 1 "$mode" --clock "$work/clock.csv"
                cut -d, -f1-3 "$out/budgets.csv" | cmp - "$work/clock.csv"
            done
        done
    done
done
python3 -B -S tools/graded_inlet_compare.py "$work/ref" "$work/cases" --window 40 > "$work/flow.csv"
python3 -B -S tools/graded_shear_compare.py "$work/ref" "$work/cases" --window 40 > "$work/shear.csv"
python3 -B -S tools/graded_shear_compare.py "$work/ref" "$work/cases" --window 40 --points > "$work/points.csv"
python3 -B -S tools/graded_shear_compare.py "$work/ref" "$work/cases" --window 40 --band .5 1 > "$work/shared.csv"
cargo test --locked --release --no-default-features --test voxel_layered_shear --example voxel_graded_backstep
python3 -B -S -m unittest discover -s tools -p 'test_graded_shear*.py'
```

### Separate wall resolution from spacing in the wake

The integer n normally generates n layers below y/H = 1 and 8n
above it. The [inlet generator](../../tools/backstep_inlet.py) can
now vary those counts independently. Use `--below-layers` to choose
the initial number below the step. Use `--max-below-dy` to subdivide
wide layers there into equal parts while preserving each existing
face. Both options require `--grading`. The solver accepts up to 256
layers in total.

With n = 8 and grading 5 the first layer is only 0.00845 H thick,
while the two widest layers below the lip each span 0.35917 H. A
width cap of ⅛ H splits these into thirds. A cap of 1/16 H splits
them into sixths and also halves two other layers. This yields 12
and 20 layers below the step. Both meshes preserve the spacing right
at the floor and under the lip. Every wet inlet value, including the
integrated turbulence flux, stays fixed. The 4/64 and 8/32 cases
exchange the lower grids of the original 4/32 and 8/64 runs, where
the two counts refer to layers below and above the step.

Run these additional pairs after the preceding commands. Use the
steeper inlet on both walls, 4 X cells per H and the same clock.
A second group changes only [scalar transport](voxel-graded-scalars.md)
for both inlets on the original grids at 4 X cells per H.

```sh
for group in mesh axial; do
    mkdir -p "$work/$group/donor" "$work/$group/limited"
done
while read -r tag n count cap; do
    set -- --below-layers "$count"
    if [ "$cap" != none ]; then
        set -- "$@" --max-below-dy "$cap"
    fi
    inlet="$work/$tag.csv"
    python3 -B -S tools/backstep_inlet.py "$work/ref" "$n" .1 --grading 5 \
        --ledge .1 .8 --roof .1 .8 "$@" > "$inlet"
    for mode in donor limited; do
        out="$work/mesh/$mode/$tag"
        "$bin" "$inlet" "$out" 4 14 .03125 120 4 1 "$mode" --clock "$work/clock.csv"
    done
done <<'MESH'
both_b4_a64 8 4 none
both_b8_a32 4 8 none
both_b12_a64 8 8 .125
both_b20_a64 8 8 .0625
MESH
for mode in donor limited; do
    for name in both linear; do
        for n in 4 8; do
            out="$work/axial/$mode/${name}_x4_y${n}"
            "$bin" "$work/${name}_${n}.csv" "$out" 4 14 .03125 120 4 1 "$mode" \
                --limited-scalars-x --clock "$work/clock.csv"
        done
    done
done
for group in mesh axial; do
    for path in "$work/$group"/*/*/budgets.csv; do
        cut -d, -f1-3 "$path" | cmp - "$work/clock.csv"
    done
    python3 -B -S tools/graded_inlet_compare.py "$work/ref" "$work/$group" --window 40 > "$work/${group}_flow.csv"
    python3 -B -S tools/graded_shear_compare.py "$work/ref" "$work/$group" --window 40 > "$work/${group}_shear.csv"
    python3 -B -S tools/graded_shear_compare.py "$work/ref" "$work/$group" --window 40 --points > "$work/${group}_points.csv"
done
```
