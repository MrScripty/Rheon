# Momentum transport on a graded grid

**Less numerical diffusion improves pressure recovery behind the step.
It also leaves larger errors in downstream velocity.** Keep donor
transport as the baseline. The limited option is useful for measuring
sensitivity to transport. Neither method has established accurate
turbulent loads on cut CAD surfaces.

## Using the option

Call `enable_limited_momentum()?` on a
[LayeredSstSimulation](voxel-layered.md) before its first accepted
step. `momentum_transport()` reports `MomentumTransport::DonorCell`
by default and `LimitedLinear` once enabled. The call allocates two
f64 arrays, each as long as the largest staggered component. The
original memory limit applies, `allocated_bytes()` includes the new
arrays and repeated requests before stepping cost nothing extra.
An allocation failure leaves the previous selection intact. The
option covers straight ducts, pressure openings above the plate and
an aligned backward-facing step on CPU. It leaves k and ω transport,
the uniform voxel solver, GPU kernels and desktop defaults unchanged.
A separate [streamwise scalar option](voxel-graded-scalars.md) can
limit k and ω transport independently.

## Reconstruction and balance

The [limited update](../../src/voxel_material/layered/advection/limited.rs)
uses the same signed volume rates as [donor transport](../../src/voxel_material/layered/advection.rs).
Both include the integrated discharges through the two adjacent
half panels. The velocity component being transported can differ
from the component carrying the volume.

For three consecutive, free samples along the flow, call the values
b, u and f. The middle sample is the donor. Let d₋ = u − b and
d₊ = f − u. Use zero correction if either difference vanishes, their
signs differ, the stencil crosses a fixed sample or a neighbour is
missing. Otherwise use

```text
δ = sign(d₊) min(|d₋|, |d₊|, r |d₋ + d₊|)
r = distance from u to the outgoing panel / distance from b to f
C = Δt × total outgoing volume rate / staggered volume
β = 1 for C ≤ 1/2, otherwise (1 − C)/C
panel velocity = u + β δ
```

Along X or Z, r = ¼. For U or W moving in Y the numerator is half
the donor layer width and the denominator is the sum of the two
centre spacings. V sits on a layer face. Its numerator is half the
outgoing layer width and its denominator is the sum of the adjacent
widths. The cap can clip even a straight ramp on a steep grid.

Reject C > 1. For each panel, u + δ and u − δ stay within the
stencil range. After exporting fractions Cᵢ, the remaining contribution
is (1 − C − βC)u + Σ β Cᵢ(u − δᵢ). All weights are nonnegative.
With exactly balanced volume rates the incoming states complete
a convex combination. This bound applies to the advection stages,
including incoming boundary traces. Divergence error, pressure
correction and other physics can change the final range.

Both Euler stages freeze the original volume rates and reconstruct
the transported velocity anew. Average the initial and twice-advanced
velocities (SSPRK2). The full split solver has no general second-order
time accuracy guarantee. The advection energy change in joules is

```text
ΔK = kinetic_transport_j + divergence_work_j − donor_dissipation_j
     + reconstruction_work_j + explicit_increment_j − rk_mixing_loss_j
```

Average the two stage impulses and Euler energy terms. Count the
reconstruction work ρ Δt |Q| β δ (f − u) once per internal panel.
The final mixing loss sums ρ V (u₂ − u₀)² / 8 over free staggered
volumes V. Both new `AdvectionReport` fields are zero with donor
transport. Existing struct literals need these fields or a default
update. The reported net advection loss excludes boundary energy
transport and divergence work. Its sign is a diagnostic.

## Transport controls

The [public tests](../../tests/voxel_layered_limited.rs) translate a
small circulation through one eighth of a periodic span at Courant
number 0.25. With amplitude 2⁻²⁰ m/s, self-advection is small compared
with the imposed 1 m/s span velocity. Mean absolute error uses four
normalized face values at every span location.

| Span samples | Donor | Limited |
|---:|---:|---:|
| 12 | 0.091124 | 0.029122 |
| 24 | 0.047414 | 0.007501 |
| 48 | 0.024098 | 0.002001 |

A jump and ramp transported in both directions at Courant number
0.875 stay within the test tolerance for extrema and variation.
[Additional checks](../../src/voxel_material/layered/advection/limited/tests.rs)
cover nonuniform distances, simultaneous exports, the periodic seam,
backflow and the partially open step lip. Other checks compare actual
momentum and energy changes with the reported terms, and verify
replay after a failed advance.

## Measured backward-facing step

Use the [same 20 controls](voxel-layered-step.md) with the same inlet
and k–ω SST model in each pair. H = 1 m, reference speed = 1 m/s,
Re = 36,000. The [comparison tool](../../tools/graded_transport_compare.py)
averages fields at ten consecutive integer seconds before computing
scores. It uses 12 signed friction samples, 17 lower pressure taps and
six upper taps. Each velocity error pools 25 heights at each of 1, 4,
6 and 10 H. All errors here are absolute RMS differences of normalized
quantities. The measured return to forward flow is 6.26 ± 0.10 H.

Hold X at 72 cells, Z at four cells and Δt at 31.25 ms. Each entry
shows donor → limited over seconds 71–80. Grading g places smaller
cells near both walls and the lip.

| Y layers | g | Reattachment / H | Friction error × 1000 | Lower pressure error | U error | V error |
|---:|---:|---:|---:|---:|---:|---:|
| 36 | 3 | 3.747 → 4.621 | 1.033 → 1.037 | 0.05788 → 0.03472 | 0.05829 → 0.05981 | 0.02925 → 0.02668 |
| 72 | 3 | 5.034 → 5.961 | 0.724 → 0.691 | 0.03911 → 0.02026 | 0.05618 → 0.06192 | 0.02594 → 0.02526 |
| 108 | 3 | 5.754 → 6.530 | 0.551 → 0.538 | 0.02909 → 0.01796 | 0.05793 → 0.06506 | 0.02495 → 0.02547 |
| 72 | 5 | 5.331 → 6.388 | 0.414 → 0.303 | 0.03974 → 0.01806 | 0.05724 → 0.06361 | 0.02634 → 0.02535 |

At 72 layers and g = 5, the numerical loss over the last ten seconds
falls from 0.19191 to 0.04127 J. The limited result still places
reattachment 0.028 H beyond the experimental interval. In seconds
61–70 the corresponding crossings were 5.365 and 6.411 H. In
seconds 21–30 they were 6.171 and 7.193 H. A short early comparison
would reverse the preference based on that crossing alone.

In 18 of the 20 unperturbed pairs every accepted interval agreed
since startup. The other two (`x8`, `fine`) adapted differently.
Over seconds 71–80 the following counts favour limited transport.
Use distance from 6.26 H to score reattachment.

| Quantity | Equal step histories | All unperturbed pairs |
|---|---:|---:|
| Reattachment | 18 / 18 | 20 / 20 |
| Lower pressure | 18 / 18 | 20 / 20 |
| Upper pressure | 18 / 18 | 20 / 20 |
| Lower friction | 8 / 18 | 9 / 20 |
| Pooled U | 1 / 18 | 1 / 20 |
| Pooled V | 17 / 18 | 19 / 20 |
| U at 6 H | 0 / 18 | 0 / 20 |

None of the 20 limited crossings lies inside the measured interval.
All 20 pooled U comparisons favoured limited transport in seconds
21–30, including the 19 with equal time steps through 30 s. Only one
still does in each of the final two windows. The cases share a single
experiment and include repeated physical inputs. The counts describe
sensitivity within this study.

At 72 Y layers and g = 3, doubling X from 72 to 144 with limited
transport moves the late crossing from 5.961 to 5.980 H. Floor
pressure error falls from 0.02026 to 0.01933 while pooled U error
rises from 0.06192 to 0.06285. More cells alone do not establish
agreement with the measurements.

### Spanwise disturbance

The [four additional pairs](../../examples/voxel_graded_backstep/disturbance.txt)
start with a compact transverse circulation downstream of the lip.
The [driver](../../examples/voxel_graded_backstep.rs) differences a
shared edge streamfunction in Z and negative Y. Inside 0 < x < 4 and
0 < y < 2, in metres, use ψ = 0.01 S/(2π) sin⁴(πx/4) sin⁴(πy/2)
sin(2πz/S) for span S. Set ψ to zero elsewhere. This preserves
discrete continuity and leaves U and all subsequent inlet data
unchanged. Doubling S also changes the wavelength and W amplitude.

The wake statistic measures the RMS departure from each local span
mean of the cell-centred velocity. It weights physical volume over
0 < x < 8 and 0 < y < 2 and combines ten integer-second samples.

| Span / H | Z cells | First 10 s RMS (m/s) | Last 10 s RMS (m/s) |
|---:|---:|---:|---:|
| 1 | 4 | 0.00292 → 0.00323 | 1.48 × 10⁻⁷ → 4.51 × 10⁻⁷ |
| 1 | 8 | 0.00300 → 0.00336 | 9.01 × 10⁻⁸ → 2.48 × 10⁻⁷ |
| 1 | 16 | 0.00303 → 0.00337 | 7.53 × 10⁻⁸ → 1.98 × 10⁻⁷ |
| 2 | 8 | 0.00510 → 0.00655 | 1.52 × 10⁻⁵ → 1.02 × 10⁻⁵ |

The 16-cell pair used different adaptive step histories. In the
other three pairs, final crossings changed by less than 0.0003 H
relative to their unperturbed counterparts. The startup pulse decays.
This test does not address sustained inflow fluctuations, wider
domains or a resolved turbulent wake.

## Smooth plate

Repeat the [prescribed turbulent inlet](voxel-graded-sst.md) on
11 paired grids and clocks with 128 layers and a pressure opening
above the plate. Use the two downstream positions estimated from
continuity. At both stations in every pair, the limited result has
lower k error and larger U and growth errors. Friction improves at
the first station in nine pairs and at the second in seven. The
following first-station results hold g = 6 and Δt = 2.5 ms.

| X cells | Friction bias | U error | k error | Growth bias |
|---:|---:|---:|---:|---:|
| 16 | −4.80% → −3.87% | 1.75% → 2.04% | 30.78% → 30.26% | −10.23% → −20.23% |
| 32 | −4.11% → −3.78% | 1.57% → 1.66% | 29.05% → 28.73% | −6.21% → −10.73% |
| 64 | −3.95% → −3.89% | 1.51% → 1.54% | 28.37% → 28.22% | −3.95% → −5.52% |
| 128 | −3.90% → −3.95% | 1.50% → 1.53% | 28.06% → 28.00% | −2.92% → −3.30% |

At 32 X cells and g = 6, halving the interval changes the limited
first-station friction bias by about 0.01 percentage points. Across
20,800 accepted intervals the largest absolute divergence was below
2.38 × 10⁻¹³ s⁻¹. All eleven donor fields reproduced the prior
results byte for byte.

## Inlet uncertainty

The [step inlet](../../tools/backstep_inlet.py) connects the measured
U to zero linearly over unmeasured gaps of 0.1 H at the ledge and
0.8 H at the roof. Integrating this interpolant gives 7.31255 m²/s
per metre of span. Applying the same trapezoidal rule and no-slip
endpoints to the measured downstream profiles gives 7.38372, 7.43578,
7.46855 and 7.47390 m²/s. These are estimates from sparse samples.
Their spread cannot establish a mass imbalance in the experiment or
identify a unique inlet correction. Test sensitivity to the missing
wall profiles independently of the assumed turbulence length and
time window before attributing velocity errors to the closure.

The [inlet sensitivity study](voxel-inlet-gaps.md) now compares eight
profiles, including a redistribution at fixed flux. With 72 layers
and limited transport, several profiles improve both wall and velocity
scores relative to the linear inlet. Refinement still increases the
streamwise velocity discrepancy at 6 H.

## Reproduction

Use Python 3.10 or later. The fetch commands check pinned reference
files. Existing verified data can be reused offline. Run from the
repository root and use fresh output directories.

```sh
set -eu
work=$(mktemp -d)
bin=target/release/examples
cargo test --locked --no-default-features --lib layered::advection
cargo test --locked --release --no-default-features --test voxel_layered_limited
cargo build --locked --release --no-default-features \
    --example voxel_graded_backstep --example voxel_graded_sst
python3 -B -S tools/backstep_reference.py --fetch "$work/ref"
mkdir "$work/donor" "$work/limited"
cases=examples/voxel_graded_backstep
cat "$cases/series.txt" "$cases/disturbance.txt" > "$work/list"
while read -r name x n g length out dt samples nz span seed; do
    python3 -B -S tools/backstep_inlet.py "$work/ref" "$n" "$length" \
        --grading "$g" > "$work/in.csv"
    for mode in donor limited; do
        "$bin/voxel_graded_backstep" "$work/in.csv" "$work/$mode/$name" \
            "$x" "$out" "$dt" "$samples" "$nz" "$span" "$mode" "${seed:-0}"
    done
done < "$work/list"
python3 -B -S tools/graded_transport_compare.py "$work/ref" \
    "$work/donor" "$work/limited" > "$work/windows.csv"
python3 -B -S -m unittest discover -s tools -p 'test_graded_transport*.py'
```

For each case, `transport.csv` starts with the initial state. Each
subsequent row sums impulse and energy over the preceding second
and samples wake variation at the end. The paired comparison
requires identical grids and inlet values, validates the budget
clock and reports whether all accepted intervals agree since
startup. An older donor run without this file can serve as an
unperturbed control with blank energy and wake scores.

```sh
python3 -B -S tools/plate_feed.py --fetch "$work/feed"
python3 -B -S tools/plate_reference.py --fetch "$work/dns"
for mode in donor limited; do
    dir="$work/plate-$mode"
    mkdir "$dir"
    for pair in 0_16 4_16 4_32 4_64 4_128 6_16 6_32 6_64 6_128; do
        g=${pair%_*}
        nx=${pair#*_}
        python3 -B -S tools/plate_graded.py feed "$work/feed" \
            128 .032 500000 "$g" > "$work/in.csv"
        for dt in .0025 .00125; do
            if [ "$dt" = .00125 ] && [ "$nx" != 32 ]; then continue; fi
            "$bin/voxel_graded_sst" "$work/in.csv" "$nx" 1 2 "$dt" "$mode" \
                > "$dir/${pair}_$dt.csv" 2> "$dir/${pair}_$dt.log"
        done
    done
    python3 -B -S tools/plate_graded.py compare "$work/dns" \
        "$dir"/*.csv > "$dir.csv"
done
```
