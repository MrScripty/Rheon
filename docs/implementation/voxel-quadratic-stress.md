# Quadratic stress on the backward-facing step

**The quadratic law improves the normal stress difference and still
underpredicts the shear.** On the baseline grid, the joint error fell
from 64.7% to 37.3% over seven measured profiles. At four step heights
downstream, the shear at the measured peak reached only 6.87 mPa of
12.02 mPa. Both predictions use the same velocity, k and ω fields
from the [linear SST runs](voxel-shear-growth.md). The subsequent
[coupled study](voxel-coupled-stress.md) advances the flow with the
new stresses.

## What was compared

The [parallel-wall measurements](voxel-backstep-reference.md) supply
in-plane velocity and Reynolds stresses. Take H = 1 m, reference
speed 1 m/s, density 1 kg/m³ and Reynolds number 36,000. Compare
N = ρ(⟨u′²⟩ − ⟨v′²⟩)/2 and S = −ρ⟨u′v′⟩. Positive S transports
streamwise momentum downward. N cancels the unknown isotropic part.
The experiment cannot check all six independent tensor entries here.

Use 17 heights from 0.15 to 1.7 H at each x/H of 1.5, 2, 2.5, 3,
4, 5 and 5.5. Use the joint relative error
`√[Σ(ΔN² + ΔS²) / Σ(N² + S²)]`, with measurements in the denominator.
All 119 points have equal weight. Component errors below are RMS
differences in mPa.

### Can the stress point in the right direction?

The [direction test](../../tools/backstep_quadratic.py) permits any
nonnegative eddy viscosity at each point. It projects the measured
(N, S) onto the ray predicted by each law. This gives an optimistic
lower bound on error for the chosen velocity gradients. It uses no
solver fields and does not estimate a usable viscosity.

| Gradients from measured U and V | Linear | Quadratic | Stencil pairs checked |
|---|---:|---:|---:|
| Local quadratic differences on uneven spacing | 62.00% | 20.35% | 1,716 |
| Target velocity profile omitted | 63.05% | 21.26% | 1,584 |

In the second test, omit the entire target station's velocity profile.
Use the secant between the two bracketing stations for the X derivative
and interpolate their Y derivatives to the target. The table uses the
nearest neighbors. The counts include alternatives with wider or
one-sided differences where applicable. These are sensitivity checks
on the same experiment. They do not quantify measurement uncertainty.

### Does the improvement survive a prescribed viscosity?

The [eight runs](../../tools/graded_quadratic_study.py) use the same
[inlet](voxel-inlet-gaps.md) at 7.599585 m³/s, 64 layers above the lip,
one periodic plane and donor transport for k and ω. The original clock
has 6,480 accepted intervals through 120 s. The shorter clock splits
each in half. The [example](../../examples/voxel_graded_backstep/point_stress.rs)
records all nine gradient entries, k, ω, eddy viscosity and stress
diagnostics in the two columns adjoining each station every second.
Evaluate each law and its limiter before averaging across columns,
interpolating in height and averaging the samples in (0, 40], (40, 80]
and (80, 120] s. The [independent calculation](../../tools/graded_quadratic_profiles.py)
checks the planar stress and viscosity on all 1,522,560 native rows.

The first two error columns below use only simulated inputs. The last
two replace the gradient with the bracketing experimental estimate
above while retaining simulated k and eddy viscosity. Neither prediction
fits any coefficients to measured stresses. Values cover the final 40 s.

| Momentum | X cells/H | Lower layers | Clock | Linear | Quadratic | Omitted profile, linear | Omitted profile, quadratic |
|---|---:|---:|---|---:|---:|---:|---:|
| Limited | 4 | 8 | Original | 63.89% | 35.25% | 64.61% | 30.95% |
| Limited | 4 | 20 | Original | 64.66% | 37.31% | 64.37% | 27.68% |
| Limited | 4 | 20 | Half | 64.67% | 37.33% | 64.37% | 27.67% |
| Limited | 8 | 20 | Half | 64.58% | 36.52% | 64.38% | 27.31% |
| Donor | 4 | 8 | Original | 70.63% | 49.88% | 67.63% | 41.96% |
| Donor | 4 | 20 | Original | 64.10% | 34.09% | 64.84% | 30.45% |
| Donor | 4 | 20 | Half | 64.10% | 34.09% | 64.84% | 30.45% |
| Donor | 8 | 20 | Half | 64.10% | 33.79% | 64.53% | 28.96% |

With simulated inputs both component errors fell separately in all 56
case and station combinations. On the limited 4 × 20/64 baseline,
N error fell from 3.031 to 1.222 mPa and S error from 1.854 to
1.646 mPa. Neither law needed limiting for the scored simulated
samples. With the bracketed gradients, N and joint errors decreased in
all 56 comparisons, S in 42. Some of those gradients required limiting.
These refinements do not establish monotone convergence.

At x/H = 4 and y/H = 0.4 the sign of N is a particularly useful test.

| Source | N (mPa) | S (mPa) |
|---|---:|---:|
| Measurement | +6.985 | 12.020 |
| Simulated gradient, linear | −1.269 | 6.103 |
| Simulated gradient, quadratic | +2.444 | 6.875 |
| Omitted profile, linear | −2.447 | 8.677 |
| Omitted profile, quadratic | +2.898 | 10.184 |

The baseline momentum update uses a separate staggered shear stencil.
Its modeled contribution there was 6.051 mPa. Keep this separate from
the two pointwise estimates and from the covariance of time fluctuations.

## Pointwise stress and kinetic energy

The [Rust kernel](../../src/voxel_material/viscosity/sst/quadratic.rs)
takes Gᵢⱼ = ∂uᵢ/∂xⱼ, k and the kinematic eddy viscosity νt.
It uses the [Turbulence Modeling Resource QCR2000 relation](https://tmbwg.github.io/turbmodels/spalart.html#qcr2000)
with coefficient 0.3. Here E is **twice** the deviatoric strain rate.

```text
E = G + Gᵀ − (2/3) tr(G) I
O = (G − Gᵀ) / ‖G‖F       for nonzero G, otherwise zero
Dlinear = −νt E
Dqcr    = −νt [E − 0.3 (OE − EO)]
```

Rheon adds a separate realizability limiter to both predictions. For a
raw covariance deviator D, retain a fraction a = 1 unless the smallest
eigenvalue λ of D is below −2k/3. In that case use a = (2k/3)/(−λ).
A scaled symmetric Jacobi iteration bounds the remaining eigenvalue
error using the off-diagonal row sums. The specific covariance
R = (2k/3) I + aD is positive semidefinite to roundoff with trace 2k.
The corresponding anisotropic stress in mean momentum is −ρaD.
The [modified pressure](voxel-sst-law.md) accounts for the isotropic
part once.

The contraction of OE − EO with E vanishes. For either law the
specific production from the deviator is a νt (E:E)/2 before the SST
source cap. The [tensor tests](../../tests/voxel_sst_quadratic.rs)
use a separate matrix product formula and principal minors to check
1,536 manufactured cases. They check constant rotations and reflections.
Time-dependent changes of reference frame are outside this test.

## What the force diagnostic checks

Let B map staggered velocities to the exact cell gradients used by
[`sst_point`](../../src/voxel_material/layered/closure.rs). The
[force assembly](../../src/voxel_material/layered/quadratic.rs)
for the hypothetical change from raw linear to limited quadratic
stress uses the negative transpose of B. For each cell of volume V
and mass ρV the contribution is

```text
T = Dlinear − aqcr Dqcr
F = −Bᵀ(ρV T)
```

Sum forces over free faces, prescribed normal velocities including
the inlet, and the zero tangential wall velocities in the gradient
stencil. The sum must vanish in every direction. The total power on
free and fixed faces must equal Σ ρV (1 − aqcr) νt (E:E)/2. This is
the decrease in dissipation due to limiting. With no limiting the
power is zero even if the force is nonzero.

Two additional runs checked every integer second. The four-plane run
used a 0.02 m/s disturbance and a 2% inlet mode. All previously
recorded columns matched their counterparts with the check disabled.

| Run | Wet cells | Limited at 1, 2, 3 s | Lowest a | Max force imbalance per axis | Max power imbalance |
|---|---:|---:|---:|---:|---:|
| Baseline, 120 s | 5,728 | 63, 2, 0 | 0.4044 | 3.55 × 10⁻¹⁸ N | 5.43 × 10⁻¹⁹ W |
| Four planes, 3 s | 22,912 | 419, 8, 0 | 0.3738 | 6.96 × 10⁻¹⁹ N | 2.17 × 10⁻¹⁹ W |

No later baseline sample required limiting. These rounded upper bounds
check a spatial identity. The [layered update](voxel-layered.md) still
uses its existing implicit Y solve and mixed shear at edges. An explicit
step with a work-free force can add kinetic energy proportional to the
square of the time step. The coupled study checks time-discrete work
including the pressure correction, wall reactions and the production
used by k and ω. The present study establishes neither improved
reattachment nor accurate forces on CAD walls.

## Reproduce

Run from the Rheon root. Only the two fetch commands need the
experimental archive. Use a fresh directory for each run and report.

```sh
work=$(mktemp -d)
python3 -BS tools/backstep_reference.py --fetch "$work/ref"
python3 -BS tools/backstep_wake.py "$work/ref" --fetch
cargo build --locked --release --no-default-features --example voxel_graded_backstep
bin=target/release/examples/voxel_graded_backstep
python3 -BS tools/graded_quadratic_study.py "$work/ref" "$work/study" --run "$bin" --jobs 5
python3 -BS tools/graded_quadratic_study.py "$work/ref" "$work/study" --compare "$work/report" --jobs 5
python3 -BS tools/graded_quadratic_balance.py "$work/study/runs/limited_x4_y20" > "$work/forces.csv"
"$bin" "$work/study/inlet/y20.csv" "$work/three" 4 14 0.03125 3 4 1 limited 0.02 --growth --stresses --inlet-mode 0.02
python3 -BS tools/graded_quadratic_balance.py "$work/three" > "$work/four.csv"
python3 -BS tools/backstep_quadratic.py "$work/ref" --holdout --stations
cargo test --locked --no-default-features --test voxel_sst_quadratic --test voxel_layered_point --test voxel_layered_quadratic --example voxel_graded_backstep
python3 -BS -m unittest discover -s tools -p 'test_graded*.py'
python3 -BS -m unittest discover -s tools -p 'test_backstep*.py'
```

Open `report/index.html` locally. Switch the run, time window,
station and gradient source to inspect the profiles. The comparison
also writes `profiles.csv` (2,856 rows), `stations.csv` (192 rows)
and `direction_bounds.csv` (16 rows). The example option
`--growth --stresses` adds `point_stress.csv` and
`quadratic_balance.csv`. Run the [force check](../../tools/graded_quadratic_balance.py)
separately for any run of interest.
