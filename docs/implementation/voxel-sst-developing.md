# Turbulent flow entering over a flat plate

**A denser grid improves shear in this test. The mean velocity can
look convincing well before the wall load is accurate.** With 64
layers the mean streamwise velocity at the first comparison station
has 2.93% RMS error. Local skin friction is 24.73% low and the increase
in momentum thickness is 35.31% low.

The [open SST solver](voxel-sst-plate.md) now accepts a different
turbulent kinetic energy k and specific dissipation rate ω at every
inlet panel. We start with a turbulent boundary layer instead of
trying to predict transition at a sharp leading edge. The results
below use a smooth wall, one pure fluid and no embedded objects.
They compare snapshots with direct numerical simulation (DNS).
The [separated-flow study](voxel-backward-step.md) uses the same inlet
capabilities on a channel with a fixed step. The [graded plate](voxel-graded-sst.md)
uses the same DNS inputs and retains thin layers during the 3D solve.

## Resolution

At 2 s, compare the first two profiles downstream of the inlet.
Use the distance estimate from continuity and the same 16 streamwise
cells, 32 mm height, 1 m length and four periodic span cells. Positive
bias means the result is high.

| Y layers | First y⁺ at station 1 | Friction bias 1 | Sampling alone 1 | Growth bias 1 | U RMS 1 | k RMS 1 | Friction bias 2 | Growth bias 2 |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 40 | 9.24 | −38.23% | −22.32% | −46.19% | 4.04% | 51.63% | −35.73% | −41.74% |
| 64 | 5.77 | −24.73% | −10.32% | −35.31% | 2.93% | 42.57% | −22.36% | −29.63% |
| 96 | 3.85 | −16.72% | −4.30% | −28.90% | 2.51% | 38.00% | −14.71% | −22.53% |
| 128 | 2.89 | −16.79% | −2.09% | −28.60% | 2.44% | 38.76% | −15.32% | −22.61% |

The table uses adaptive stepping with a 2.5 ms ceiling. To isolate
wall spacing, repeat 40, 64 and 96 layers with a 0.16 ms ceiling. All
three runs accept the identical sequence of 12,503 steps, including
short adjustments at output times. Friction deficits at station 1
are 38.25%, 24.73% and 16.72%. The change with density persists at
matched time steps. At 96 layers, doubling X resolution reduces the
growth deficit at station 1 from 28.90% to 21.12% but leaves a 16.53%
friction deficit.

The improvement in skin friction stalls from 96 to 128 layers on the
16-column grid. The sampling error halves, but the first-cell speed
moves further below the sampled DNS value. The adaptive time step also
changes. This sequence cannot establish convergence or a model error
floor. A denser X grid at both wall spacings and matched time steps
would help separate those effects.

The first velocity sample determines the local friction estimate.
At 64 layers, applying the same formula to the DNS mean over the
first cell gives a 10.32% deficit. The simulated first cell accounts
for the remaining 14.41 percentage points. A near-wall sampling
correction alone would leave a substantial error.

### What changes the result

All controls below vary one setting from the 64-layer case unless
stated otherwise. Keep the physical units fixed when moving a boundary.

- **Incoming turbulence.** Uniform k = 0.00015 m²/s² and ω = 100 s⁻¹
  raise the first friction deficit from 24.73% to 37.34% and U error
  from 2.93% to 5.92%. Changing just the initial domain to those
  values gives 24.72% and 2.94% after 2 s. Persistent inlet conditions
  matter more here than this initial transient.
- **Inlet uncertainty.** Halving and doubling incoming k give friction
  deficits of 29.69% and 20.20%. Halving and doubling ω give 22.02%
  and 28.83%. Only the incoming profile changes. These variations
  test sensitivity and do not justify fitting a scale to either station.
  Omitting transverse inlet momentum changes the growth deficit from
  35.31% to 38.59%.
- **Axial resolution.** Increasing X cells from 8 to 16 to 32 reduces
  the first growth deficit from 47.29% through 35.31% to 28.48%.
  Friction deficits are 25.79%, 24.73% and 24.67%. Axial refinement
  alone has little effect on this wall stress.
- **Outer pressure boundary.** Doubling height to 64 mm with 128 layers
  retains the same wall spacing. The first friction deficit is 24.79%
  and the growth deficit is 32.03%. Growth integrates to the new top
  in both the calculation and reference.
- **Outlet.** At a fixed 62.5 mm X spacing, moving the pressure outlet
  from 0.875 to 1.25 m changes the second friction deficit from 23.31%
  to 22.33%. The first station changes by less than 0.01 percentage
  point. The pressure boundary formulation itself is unchanged.

## An oscillation hidden by interpolation

The centered method alternates between high and low transverse velocity
V in neighbouring columns. The two columns around the second station
give a small interpolated V at some locations even with large individual
errors. Moving that station by 10.16 mm between the two distance
estimates changes V error from 17.98% to 40.82% RMS on the base grid.
The limited linear scheme gives 13.67% and 14.11% there.

Measure the RMS difference between adjacent **top face** speeds with
both X centres in [0.25, 0.75] m. This statistic includes any resolved
slope. At the outlet check the signed X speed of the lowest panel.
A negative value means that the pressure opening is taking fluid in.

| Momentum | X cells | Time | RMS jump in V, mm/s | Lowest outlet U, mm/s | First friction bias |
|---|---:|---:|---:|---:|---:|
| Centered | 16 | 2 s | 3.221 | −5.91 | −24.73% |
| Centered | 16 | 4 s | 3.680 | −5.89 | −24.73% |
| Limited linear | 16 | 2 s | 0.025 | +16.48 | −24.60% |
| Donor cell | 16 | 2 s | 0.028 | +21.34 | −24.99% |
| Centered | 32 | 2 s | 2.396 | −11.83 | −24.67% |
| Limited linear | 32 | 2 s | 0.016 | +41.64 | −24.57% |

The 15-column test shifts the outlet one cell upstream. The RMS jump
is 3.532 mm/s with centered transport and 0.037 mm/s with limited
linear transport. The plots show **cell-centre** V at the top. The
[outlet audit](../../tools/plate_faces.py) recovers the corresponding
face values from cell averages and known inlet U and floor V. It
checks divergence after reconstruction. Opposing flows across Z could
cancel when using span means. This fixture starts uniform in Z.

At 96 layers limited linear reduces this jump from 2.564 to 0.033 mm/s
and gives a 16.53% friction deficit. The centered outlet still has a
negative velocity in the first layer.
Treat the flow as unsteady even when friction at an interior station
looks stable. Use limited linear as a control for the next open case.
Changing the momentum scheme reduces the oscillation but leaves a
similar wall stress error. There is no change to the production default.

## What the comparison measures

### Inlet data and walls

Use P. Schlatter and R. Örlü, [JFM 659 (2010), 116–126](https://doi.org/10.1017/S0022112010003113)
and the [KTH DNS tables, 2012 update](https://www.mech.kth.se/~pschlatt/DATA/).
The tables also cite Schlatter et al., *Bulletin of the American Physical
Society* 54(19) (2009), p. 59. The [inlet generator](../../tools/plate_feed.py)
can read only the first [velocity profile](https://www.mech.kth.se/~pschlatt/DATA/vel_0670_dns.prof)
and [kinetic energy budget](https://www.mech.kth.se/~pschlatt/DATA/bud_0670_dns_k.prof)
at Reθ = 677.452. The budget credits Li and Schlatter (2011).
The downstream files are used only after running Rheon.

Take U∞ = 1 m/s, density 1 kg/m³ and ν = 2 × 10⁻⁶ m²/s. The one-metre
reference Reynolds number is 500,000 even for the shorter and longer
domains. Convert wall units with uτ = U∞ √(Cf / 2). Form nodal k from
half the sum of the three squared RMS velocities. Dimensionalize
positive dissipation with uτ⁴/ν. Integrate piecewise linear profiles
to obtain cell means of U, k and dissipation ε. Infer ω from the
ratio of means ε/(0.09 k) so that SST destruction matches average
dissipation at entry. This ω is a model input. The residual of the
outer DNS energy budget can exceed the small dissipation there.

Extend U, k and ω uniformly along X at startup. Start interior V at
zero for a divergence-free field. Use the measured V on staggered
edges for incoming advection. Both the pressure top and pressure
outlet prescribe zero modified gauge pressure. Reverse flow there
carries k = 10⁻⁸ m²/s² and ω = 10 s⁻¹. The lower wall is stationary
and no slip. The span is 40 mm with periodic ends. The operator uses
strain-work production, with no external mixed viscous shear at an
opening. Even the initial X-invariant shear therefore has only half
the interior mixed XY production in each end column.

### Locations and sampling

The [station reconstruction](../../tools/plate_stations.py) retains
two distinct estimates because the tables omit X coordinates. At
fixed top height, constant U∞ and steady planar flow, continuity
gives dδ*/dx = Vtop/U∞ for displacement thickness δ*. The alternative
uses the zero-pressure-gradient approximation dθ/dx ≈ Cf/2. Integrate
the inverse rate between stations assuming linear variation of the
rate with the corresponding thickness. Both use downstream information,
so these locations carry uncertainty. The second method also depends
on the quantity being compared.

| Reθ in DNS | X from continuity, m | X from momentum, m |
|---:|---:|---:|
| 1,006.534 | 0.290785 | 0.291488 |
| 1,420.960 | 0.688471 | 0.698634 |

The [analysis](../../tools/plate_developing.py) interpolates predicted
fields between column centres before forming local integrals. It
compares U and k to the DNS means in each slab and V to the average
of the DNS velocities at the two slab edges. Each RMS error is divided
by the RMS of the corresponding DNS component using cell centres up
to the DNS 99% thickness. First y⁺ uses the reference friction speed.
The friction estimate at the snapshot time is 4νU₁/(Δy U∞²), with U₁
the first cell mean.

For U∞ = 1 in SI, evaluate Reθ as Σ U(1 − U) Δy/ν over the full
finite height without clipping overshoot. The 64-layer grid samples
the inlet and the two held-out profiles at Reθ = 635.72, 964.62 and
1,375.47. Use the sampled increase from the same inlet as denominator
for growth bias. This keeps the missing tails and the effect of
averaging U inside each slab consistent. A second comparison
interpolates the **column integrals** to find where the model reaches
the same sampled Reθ. Skip a friction match when there are no crossings
or more than one. The base case reaches the first target at 0.438 m
with a 26.69% friction deficit. It never reaches the second in the
sampled columns. The longer box does, at about 0.98 m.

### Conservation checks

The [step audit](../../tools/plate_balances.py) recomputes the scalar
inflow using each inlet panel's U and turbulence values plus the
reported volume entering the pressure openings. It checks both
scalar budgets, the equality of bulk eddy work and uncapped production,
each committed time step, and X momentum. The scalar inventories are
volume means. The shear impulse includes the half-cell held at the
inlet velocity. For the base case from 1.5 to 2 s the difference
between the physical opening balance and momentum change is 5.61%
of the wall impulse. The constrained sample accounts for 4.40 points
and the staggered advective transfer for 1.21 points. With 32 columns
the total difference falls to 2.86%. Discrete closure uses the actual
staggered transfer and removes the constrained contribution. The
snapshot friction estimate and the integrated wall impulse refer
to different sampling times.

Across 178,568 accepted steps in 30 runs, all 124 half-second
intervals passed these checks. The largest discrete X residual was
5.24 × 10⁻¹² of the wall impulse or less. The peak recorded divergence
was 2.31 × 10⁻¹⁴ s⁻¹ or less. Inlet k and ω totals agreed with the
independent panel sums to within 3 × 10⁻¹⁶ relative. These small
accounting errors coexist with the friction and velocity errors above.

## Reproduce the study

From the repository root, use Rust and Python 3.10 or later. Use a
new private directory. Only the two fetch commands need the network.
The complete [case list](../../tools/plate_developing_cases.txt)
takes substantially longer than the two example runs below.

```sh
set -e
work=$(mktemp -d)
mkdir "$work/cases"
cargo build --locked --release --no-default-features --example voxel_sst_developing
bin=target/release/examples/voxel_sst_developing
python3 -B -S tools/plate_feed.py --fetch "$work/inlet"
python3 -B -S tools/plate_feed.py "$work/inlet" 64 .032 500000 > "$work/profile.csv"
"$bin" "$work/profile.csv" "$work/cases/base" 16 1 .0025 4 profile 1 1
"$bin" "$work/profile.csv" "$work/cases/limited" 16 1 .0025 4 limited 1 1
python3 -B -S tools/plate_reference.py --fetch "$work/dns"
python3 -B -S tools/plate_developing.py "$work/report" "$work/inlet" "$work/dns" "$work"/cases/*
python3 -B -S tools/plate_developing_report.py "$work/report" "$work/index.html"
```

Open `index.html` locally. Select **Inspect outlet oscillations** and
compare the two graphs. The five CSVs in the report directory contain
the half-second histories, column samples, profiles, station errors
and reconstructed face diagnostics.

For the full comparison replace the profile generation and the two
solver invocations with this loop. The [driver](../../examples/voxel_sst_developing/main.rs)
takes a fresh output directory. Each snapshot spans 0.5 s. The mode
controls initial and inlet profiles or selects a momentum scheme.
Factors multiply only the incoming k and ω.

```sh
while read -r name ny height nx length dt samples mode k omega
do
    python3 -B -S tools/plate_feed.py "$work/inlet" "$ny" "$height" 500000 > "$work/profile.csv"
    "$bin" "$work/profile.csv" "$work/cases/$name" "$nx" "$length" "$dt" "$samples" "$mode" "$k" "$omega"
done < tools/plate_developing_cases.txt
```
