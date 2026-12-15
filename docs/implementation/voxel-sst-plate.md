# Developing flow over a smooth plate

Rheon can now evolve the velocity, pressure and two SST turbulence fields
through an open rectangular domain. The [periodic channel](voxel-sst-channel.md)
tests a fully developed mean flow. Here the inlet, layer growth and
exchanges with the surroundings affect the solution. This experiment
uses the 3D voxel timestep throughout.

**The choice of discrete production matters.** On a coarse mesh the
cell-centred SST source produced over a thousand times the kinetic energy
removed by the modeled stress during the last half-second. Using the
momentum operator’s own strain samples removes this inconsistency before
the SST production cap. Significant skin-friction errors remain.

## Running the open solver

Use [OpenSstSimulation](../../src/voxel_material/step/open_sst.rs)
with a fresh `VoxelMaterialSimulation` and one pure fluid. At least
one pressure face and one stationary no-slip wall are required. The
remaining faces can be pressure boundaries, velocity inlets, no-slip
or free-slip walls, or paired periodic faces. Supply the same pure
material for all reservoirs. Prescribed pressure includes 2ρk/3.
Set positive molecular viscosity. Stationary [grid-aligned objects](voxel-backward-step.md)
are supported. Cut surfaces, moving walls, incremental pressure,
thermal coupling and grid interfaces are excluded.
The desktop and recording formats have no open SST mode.

For example, given a configured simulation with openings only at the
low and high X faces, use the same external turbulence state at the
velocity inlet and in case of backflow at the pressure outlet.

```rust
let mut boundaries = SstBoundaries::default();
let reservoir = SstInflow { k: 0.00015, omega: 100. };
boundaries.0[0] = [Some(reservoir); 2];
let mut flow = OpenSstSimulation::new(
    simulation, &k, &omega, boundaries, SstProduction::StrainWork,
)?;
flow.enable_pressure_modes()?;
let step = flow.step(0.001, |_| false)?;
let (k, omega) = flow.fields();
let balances = flow.report().unwrap();
```

Supply nonnegative k in m²/s² and positive ω in s⁻¹ in X-fastest order.
The projected initial velocity can be replaced with an exactly compatible
field before stepping. `initialize_velocity` checks the prescribed normal
velocities, impermeability, periodic seams and divergence. Read `step.dt`
after every call. Stability checks can shorten a requested step.

To [prescribe a developing turbulent layer](voxel-sst-developing.md),
override the uniform reservoir before the first step. For example, let
`layers` contain one `SstInflow` per Y cell. In the example above,
insert this call before `flow.step`.

```rust
flow.set_inflow_profile(Axis::X, false, |p| layers[p[1]])?;
```

Each selected velocity or pressure plane can be set once. The normal
index is 0 on a low face or the cell count on a high face. The other
indices select a cell panel. The callback is sampled during setup
and the stored values count against the memory limit. Invalid values
leave the previous reservoir in effect. Set the initial fields and
the [velocity profile](voxel-plate-entrance.md) separately.

### Open scalar transport

The [scalar update](../../src/voxel_material/viscosity/channel_sst.rs)
uses the corrected signed volume rates of material transport across
every interior, periodic and open face. Inflow uses the prescribed
turbulence values, including when a pressure face reverses. Outflow
uses the adjacent interior state. Both scalars have zero diffusive
flux at openings and free-slip faces. Those faces also use zero normal
slope for tangential velocity when evaluating the cell gradient.
The uniform velocity inlet supplies purely normal advection. The
[downstream inlet](voxel-plate-entrance.md) can also supply tangential
advection while retaining the same viscous boundary condition.

For each cell, take the minimum perpendicular distance to any selected
no-slip plane. At each such plane use k = 0 and the [smooth-wall ω](voxel-sst-law.md#smooth-wall)
computed from **that face's** normal half-spacing. This matters in
anisotropic cells touching two different walls. Wall shear and wall
diffusion are molecular. The SST fields and volume-mean balances publish
only after the pressure solve and final cancellation check. `inflow`
and `outflow` are positive magnitudes. For either scalar the signed
balance over the accepted interval is

```text
after − before = inflow − outflow + wall + production − destruction + cross_diffusion
```

The explicit advection and diffusion weights sum to at most 0.95.
Destruction and negative cross-diffusion retain the implicit treatment
of the channel integrator. A configured integrated inlet ramp uses the
projected mean-speed sample for the scalar fluxes and the closure
coefficients. The normal velocity and pressure at the endpoint use
the original endpoint prescription.

### Which flow energy feeds k?

Both choices in `SstProduction` use the same [SST-2003m coefficients](voxel-sst-law.md)
from the transport input. `CellGradient` also samples production there,
using a centred gradient that includes the no-slip reflection. In the
momentum update the eddy viscosity acts on interior strain rows, while
the no-slip wall trace has molecular viscosity alone. A large wall
gradient can therefore generate k with very little corresponding
modeled strain work. Compare this method as a control.

`StrainWork` evaluates production on the staggered, advected velocity
used by the bulk stress. Each diagonal row contributes twice the
squared normal strain to its own cell. Each interior mixed edge has
shear rate G = ∂uᵢ/∂xⱼ + ∂uⱼ/∂xᵢ. The four surrounding cells have
total dynamic viscosities μᵢ and harmonic mean H. For a common molecular
viscosity μ the following identity holds.

```text
H − μ = Σᵢ (μᵢ − μ) H/(4μᵢ)
```

[Distribute](../../src/voxel_material/viscosity/channel_sst/strain.rs)
G² with weights H/(4μᵢ) to the four cells. Multiply the resulting
cell strain by νt for k production. The ω equation can use the same
strain without dividing by νt, even when k vanishes. The original SST
limiter then applies to both sources. This is an experimental spatial
discretization. The continuum production law and coefficients are
unchanged. The temporary strain field reuses the candidate k buffer
before the scalar update.

The report measures three different quantities in m²/s² per step.

- `bulk_work − molecular_bulk_work` isolates modeled loss in the actual
  stress assembly by subtracting the molecular contribution on the
  same predictor. Both exclude the exterior molecular wall terms.
- `strain_production` is the summed uncapped source, divided by total
  fluid mass in the density-weighted equations. In the staggered
  formulation it should match the previous difference up to roundoff.
- `k.production` includes the limiter. It can be lower. Energy lost
  to advection, projection, the explicit update and molecular stress
  also remains outside this transfer.

### Pressure and verification

The optional [separable CPU solver](../../src/voxel_material/pressure/channel.rs)
uses periodic Fourier modes and cell-centred sine or cosine modes for
fixed pressure or normal velocity. One prescribed pressure end requires
half-integer modes. Prescribed pressures enter the right hand side.
The pressure has an absolute level in the open case. A solve checks the
original full residual and divergence and can apply more than one
correction. Both CPU workspaces must fit during setup. Alternatively
keep the original pressure backend. CUDA bulk stress can be enabled
separately. SST scalar transport runs on the CPU.

[Boundary tests](../../tests/voxel_open_sst_contract.rs) include six
inlet orientations, pressure backflow at either end, two simultaneous
inlets and a time-dependent ramp. [Work tests](../../tests/voxel_sst_work.rs)
sum transverse shear from a nonuniform plug, including periodic edges,
and check the production cap, cancellation, memory and CPU/GPU agreement.
The [mode tests](../../src/voxel_material/pressure/channel/open_tests.rs)
check the pressure operator and compare against iterative projection.

On a 32 × 32 × 4 open box with one no-slip wall and a free-slip lid,
both CPU paths advanced 32 steps of 1 ms from the same initial state.
The spanwise velocity stayed exactly zero. The largest differences
were below 1.07 × 10⁻¹⁴ m/s in velocity and 1.10 × 10⁻¹³ Pa in pressure.
The direct inverse used one correction per step. PCG used 463 to 465
iterations. On one pinned Intel Core Ultra 9 275HX core, median time
per complete step fell from 77.67 to 28.78 ms over the last 30 pairs.
These timings include other machine activity and exclude setup. The
dense one-dimensional transforms have different scaling from multigrid.

## Benchmark setup

The [plate driver](../../examples/voxel_sst_plate.rs) uses a 1 m plate,
unit density, 1 m/s uniform inlet and initial velocity, no-slip lower
wall, and a 0.04 m periodic span with four cells. Both the outlet and
top face prescribe zero modified pressure. There is no imposed trip,
upstream plate or streamwise pressure gradient. The boundary conditions
can still produce local pressure gradients and acceleration. The span
is exactly uniform. This exercises the three-dimensional discretization
on a two-dimensional mean field.

The turbulent cases use a length Reynolds number of 500,000, k of
0.00015 m²/s² and ω of 100 s⁻¹ in the initial field and at all inflow
reservoirs. The baseline height is 0.048 m. The main series uses
24 streamwise cells and centered momentum transport. The step ceilings
for 32, 48, 80, 120 and 160 layers are 5, 5, 4, 2.5 and 1.953125 ms.
Stability checks reduce these intervals during evolution. The grid
sequence therefore contains both spatial and temporal effects.

The independent reference is the [KTH boundary layer DNS](https://www.mech.kth.se/~pschlatt/DATA/)
of [Schlatter and Örlü (2010)](https://doi.org/10.1017/S0022112010003113).
The [reference reader](../../tools/plate_reference.md) checks ten
stations. Match the layer by its momentum thickness Reynolds number
Reθ using the inlet speed, then compare each velocity slab fully inside
the reference δ99. See the [comparison method](../../tools/plate_compare.md)
for interpolation, coverage, nonmonotone profiles and multiple crossings.
The matching coordinates follow the definitions in the
[Turbulence Modeling Resource](https://tmbwg.github.io/turbmodels/flatplate_val.html).
This study uses a different Reynolds number and inflow from the TMR
case. Neither the transition location nor a common distance from a
virtual origin is established.

Compute the local endpoint friction coefficient as Cf = 4νU₀/(Δy U∞²),
where U₀ is the mean tangential velocity in the first layer. This is
a diagnostic of the accepted field. The separate `wall_drag` column
is the integrated wall reaction in newtons during the last viscous
update before projection.

## Friction and velocity

The following comparison uses Reθ = 677.452 at 2 s. The reference
station occurs at different distances along the plate in each solution.
Velocity error is the relative RMS over the selected DNS slabs. The
work ratio divides the uncapped source by the modeled bulk work over
1.5–2 s. A small error at one station says little about the whole plate.

| Production | Layers | x/L | Cf bias | Velocity error | Work ratio |
|---|---:|---:|---:|---:|---:|
| Cell gradient | 32 | 0.585 | −0.007% | 22.93% | 1130.83 |
| Cell gradient | 48 | 0.422 | +38.96% | 18.30% | 302.72 |
| Cell gradient | 80 | 0.386 | −6.59% | 4.20% | 17.26 |
| Cell gradient | 120 | 0.613 | −19.29% | 4.84% | 2.10 |
| Strain work | 32 | unreached | — | — | 1.00 |
| Strain work | 48 | 0.894 | −50.97% | 5.28% | 1.00 |
| Strain work | 80 | 0.787 | −36.58% | 4.66% | 1.00 |
| Strain work | 120 | 0.707 | −27.01% | 4.85% | 1.00 |
| Strain work | 160 | 0.673 | −22.49% | 4.99% | 1.00 |

On the finest grid the first centre was at reference y⁺ = 3.67.
The first four complete layers within y⁺ = 30 gave a 14.34% velocity
error, compared with 4.99% over all 34 complete layers inside δ99.
Friction bias at this station changed from −22.53% at 1.5 s to
−22.49% at 2 s. These finite-time measurements do not establish a
steady solution.

### Separate sampling from the velocity field

Apply the same linear wall formula first to the DNS slab mean. The
difference from the supplied DNS friction measures sampling error.
The rest comes from the difference between the two first-layer
velocities, including interpolation and any difference in the flows.

On the 32-layer cell-gradient run the sampling term is −45.06 percentage
points and the velocity term is +45.05 points. The near-zero total
depends on cancellation. With strain work, increasing from 48 to
120 layers reduces the sampling contribution from −31.18 to −7.24
points. The velocity contribution is about −19.8 points on both.
At 160 layers the sampling contribution is −3.74 points and the
velocity contribution is −18.75 points. Correcting the wall formula
alone would leave substantial field error.

### Sensitivity at 80 layers

Each variation starts from the strain-work run. The height test doubles
both height and layer count to preserve Δy. The step tests change only
the ceiling. Their accepted steps can be shorter.

| Change | Accepted steps to 2 s | x/L at Reθ = 677.452 | Cf bias | Velocity error |
|---|---:|---:|---:|---:|
| Baseline | 1368 | 0.787 | −36.578% | 4.659% |
| 2 ms ceiling | 1494 | 0.787 | −36.577% | 4.659% |
| 1 ms ceiling | 2002 | 0.787 | −36.577% | 4.659% |
| 48 streamwise cells | 1417 | 0.812 | −36.719% | 5.004% |
| Height 0.096 m | 1372 | 0.864 | −37.991% | 5.881% |
| Donor momentum | 1339 | 0.766 | −36.646% | 4.662% |

The change in height moves the matching station by about 0.077 m and
changes the friction bias by 1.41 percentage points. The step changes
affect this bias by less than 0.001 points. These tests do not prove
convergence in time, space or downstream development.

## Zero-energy controls

Set k to zero initially and at the openings, keep the ω equation active
and reduce the length Reynolds number to 25,000. Compare with an
[independent Blasius calculation](../../tools/plate_laminar.py).
It integrates f‴ + f f″/2 = 0 by fourth-order Runge–Kutta, starting
from f(0) = f′(0) = 0 and f″(0) = 1. Scaling the solution to f′(∞) = 1
gives f″(0) = 0.33205734 and Cf = 2 f″(0)/√Reₓ. Integrating f′ over
each complete voxel slab gives the reference mean speed.

At 3 s compare the middle half of the plate, with complete slabs
through η = y√(U∞/νx) ≤ 5. The baseline height is 0.08 m. Both
columns are relative RMS errors. The finite inlet, top and outlet
conditions differ from the ideal semi-infinite similarity solution.

| X × Y | Momentum or single change | Cf error | Velocity error |
|---|---|---:|---:|
| 24 × 24 | Centered | 3.12% | 3.27% |
| 48 × 48 | Centered | 7.03% | 5.68% |
| 72 × 72 | Centered | 9.20% | 6.98% |
| 24 × 24 | Donor | 11.07% | 2.86% |
| 48 × 48 | Donor | 9.13% | 4.01% |
| 72 × 72 | Donor | 10.38% | 5.70% |
| 48 × 48 | Halve the step ceiling | 7.00% | 5.70% |
| 48 × 96 | Double the height at fixed spacing | 8.95% | 6.89% |
| 96 × 48 | Double X count and halve step ceiling | 8.71% | 6.84% |

The centered sequence moves farther from the similarity solution with
refinement. This discrepancy persists when the turbulence contribution
is zero. In the [entrance study](voxel-plate-entrance.md) the error
falls under refinement when the leading edge lies upstream of the
grid and a developing profile enters the box. That comparison uses
a common downstream window and a fixed timestep ceiling across grids.
The pressure, shear and velocity results do not yet support predictions
of turbulent CAD loads.

## Reproduce the comparison

Build from the checkout and obtain the reference tables once. These
commands run the two 80-layer cases and a laminar control.

```sh
cargo build --locked --release --no-default-features --example voxel_sst_plate
bin=target/release/examples/voxel_sst_plate
work=$(mktemp -d)
python3 -B -S tools/plate_reference.py --fetch "$work/dns"
"$bin" 24 80 .048 500000 .00015 100 .004 4 > "$work/plain80.csv"
"$bin" 24 80 .048 500000 .00015 100 .004 4 --matched > "$work/work80.csv"
"$bin" 48 48 .08 25000 0 100 .005 6 > "$work/zero48.csv"
python3 -B -S tools/plate_compare.py "$work/report" "$work/dns" "$work"/*.csv
python3 -B -S tools/plate_laminar.py "$work/report/laminar.csv" "$work/zero48.csv"
cp docs/implementation/voxel-sst-plate.md "$work/report/method.md"
python3 -B -S tools/plate_report.py "$work/report"
```

Open `index.html` in the report directory. Switch between runs and
snapshots, then select a station reached by both. The last positional
argument to the driver is the number of half-second samples. The
optional `--donor` flag selects donor momentum and `--lid` replaces
the pressure top with a free-slip wall.
