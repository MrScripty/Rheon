# CPU ideal-gas Euler

`CompressibleSimulation` is the native S1 cell-centered conservative Euler owner.
It uses a serial shared-face local Lax–Friedrichs (LLF/Rusanov) flux, piecewise
constant reconstruction and unsplit forward Euler on fixed Cartesian
cells. It is independent of Rheon's incompressible pressure projection.
The periodic public API checks and independently captured prospective S1 field
gates pass at native commit `5a049ed604b99817a428d10bbc0140732d3421d6`; see the
[implementation report](../plans/cpu-compressible-solver/reports/implementation.md)
for exact subjects, measurements, original coarse-study failure and limitations.
Parent owns checkpoint admission and integration; Pages source admission remains
pending with its owner.

The solver models inviscid ideal gas in a rectangular box. The single-gas and
species-resolved APIs share the same finite-volume timestep. Both accept fully
periodic, enclosed, open, and mixed whole-face configurations. The same
serial method is available under core-only, default and parallel Cargo
configurations.

## State and units

`ConservativeState = [f64; 5]` stores **cell averages**, ordered
`[rho, mx, my, mz, E]`. Their SI units are kg/m³, kg/(m² s) for each momentum,
and J/m³ for total energy density. Energy includes kinetic and thermal energy.
Index is `x + nx*(y + ny*z)` using validated `GridGeometry`; origin and spacing
are in metres. `GridGeometry` also validates unused MAC counts; S1 reuses only
its Cartesian metadata and cell indexing. One/two-cell-wide periodic axes work.

`IdealGas::new(gamma, gas_constant)` requires finite `gamma>1`, finite `R>0`
(J/(kg K)), and finite positive `cv=R/(gamma-1)`.
`conservative(rho, velocity, pressure)` converts finite SI primitive values.
`primitive(U)` derives velocity, internal energy density, absolute EOS pressure,
temperature in K and sound speed in m/s:

```
velocity = momentum / rho
internal_energy_density = E - dot(momentum, velocity)/2
pressure = (gamma-1) * internal_energy_density
temperature = pressure / (rho*R)
sound_speed_squared = gamma*pressure/rho
```

Every stored/derived component and intermediate must be finite; density,
internal energy, pressure, temperature and squared sound speed must be positive.
Overflow, underflow yielding zero thermodynamics and lost internal energy are
errors. There are no floors, clipping, energy repair, pressure gauge or modified
sound speed. High-Mach subtraction and extreme-scale arithmetic remain limited
by binary64 conditioning; successful retries are not high-Mach accuracy evidence.
`physical_flux(U, axis, positive)` returns `(rho*un, momentum*un+p*n,
(E+p)*un)` with a Cartesian unit normal, reversing every component for a negative
normal. It checks flux arithmetic separately from EOS validity.

## Using the owner

```rust
use rheon::{CompressibleSimulation, GridGeometry, IdealGas};

let grid = GridGeometry::new([12, 8, 4], [0.1, 0.2, 0.3], [0.0; 3])?;
let gas = IdealGas::new(1.4, 287.0)?;
let uniform = gas.conservative(1.2, [10.0, 0.0, 0.0], 101325.0)?;
let mut simulation = CompressibleSimulation::new(grid, gas, 0.5, 4_000_000, uniform)?;
let report = simulation.step(0.001, |_| false)?;
let accepted = simulation.view();
assert_eq!(accepted.time, report.time);
assert!(report.accepted_dt > 0.0);
# Ok::<(), Box<dyn std::error::Error>>(())
```

Construction accepts a caller's explicit uniform state at t=0/generation=0.
`from_fn(grid, gas, cfl, payload_cap, callback)` constructs validated nonuniform
conservative cell averages at the same initial clock/generation.
`initialize(&[U], time)` or `initialize_with(time, |coordinate, world_center| U)`
replaces the complete accepted state after validation and finite volume-integrated
diagnostics. Time must be finite and nonnegative. The callback must supply
conservative averages; the center is a convenience coordinate, not an averaging
operation. Initialization success increments generation, resets the initial
conservation budget and clears the last report. Failure leaves the previous
accepted arrays, clock, generation, diagnostics and report intact. Callbacks
must return normally; caller panics are outside the typed error contract.

`view()` borrows immutable accepted fields and the last accepted report. No
scratch or mutable array escapes. A view cannot coexist with a mutating call.
`allocated_bytes()` measures the retained capacities of two five-f64 state
buffers, one five-f64 flux-primitive buffer, and one f64 incident-rate buffer.
The payload is normally 128 bytes per cell.
Checked capacity arithmetic, fallible reservations and actual capacity checking
obey the caller's payload cap. This excludes caller inputs, stack/geometry/report
values, allocator metadata, process RSS and export/storage/UI resources. Steps
and initialization perform no vector allocation. Allocation failure is a typed
outcome, without an operating-system overcommit/OOM-killer guarantee.

## Whole-face conditions

`new` and `from_fn` select three periodic pairs. Use
`from_fn_with_boundaries` to configure the faces at construction. The layout
is `[[x_min, x_max], [y_min, y_max], [z_min, z_max]]`, also returned by
`boundaries()`. For example, to wrap X, enclose Y and allow flow along Z:

```rust
use rheon::CompressibleFace::{Extrapolated, Periodic, Reservoir, SlipWall};
# use rheon::{CompressibleSimulation, GridGeometry, IdealGas};
# let grid = GridGeometry::new([12, 8, 4], [0.1, 0.2, 0.3], [0.0; 3])?;
# let gas = IdealGas::new(1.4, 287.0)?;
let exterior = gas.conservative(1.2, [0.0, 0.0, 10.0], 101325.0)?;
let simulation = CompressibleSimulation::from_fn_with_boundaries(
    grid, gas, 0.5, 4_000_000,
    [[Periodic; 2], [SlipWall; 2], [Reservoir(exterior), Extrapolated]],
    |_, _| exterior,
)?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

| Condition | Numerical treatment |
| --- | --- |
| `Periodic` | Opposite faces form one shared seam. An unmatched face rejects with `UnmatchedPeriodicFaces`. |
| `SlipWall` | Reflect the interior normal momentum to form the exterior state. Mass, tangential momentum and energy flux vanish at the wall. The normal momentum flux accounts for the wall impulse. |
| `Reservoir(U)` | Use the specified constant exterior conservative state in the LLF flux. The simulation EOS validates it at construction. A failure identifies the axis and side through `InvalidReservoir`. |
| `Extrapolated` | Copy the adjacent interior state to the exterior. Intended for outgoing flow. The signed numerical flux can also point into the domain. |

The two open conditions define numerical exterior states. Both can reflect
waves. Characteristic inlets and outlets, calibrated reflection limits,
viscosity and heat transfer, moving walls, immersed objects, and GUI and CUDA
execution remain outside this CPU API's scope.
[Clawpack boundary-condition reference](https://www.clawpack.org/v5.7.x/bc.html)

The all-periodic step report uses `llf-euler-periodic-v1`. A configuration
with an exterior face reports `llf-euler-cartesian-boundaries-v1`.

## Time, cancellation and failure

`step(requested_dt, cancel)` requires a finite positive interval. CFL coefficient
is finite in `(0,0.5]`. Each interior face or periodic seam has
`alpha=max(abs(un_left)+c_left, abs(un_right)+c_right)` and one LLF value applied
with opposite signs to both neighboring cells. Self faces contribute twice to
the CFL bound and exactly zero to divergence. Two-cell axes have two distinct
periodic faces. Each nonperiodic exterior face contributes a rate using the
same interior and ghost states as its flux and updates only its adjacent cell.
All three momentum components and pressure work evolve.

Without physical species diffusion, the bound is
`C / max_cell(sum_incident_faces(alpha/spacing))`. On uniform speeds `C=.5`
gives `.25 / sum_axis((abs(u)+c)/spacing)`.
This is the admitted engineering bound, not an invariant-domain theorem.
Accepted dt starts at `min(requested_dt, bound)`. The caller hits a desired time
by requesting `min(normal_request, target - view.time)` repeatedly, observing
actual accepted increments. No clock is overwritten to conceal nonadvance.

Candidate admissibility and candidate-dependent diagnostic arithmetic failures
halve dt from the same accepted state, at most eight times (nine attempts).
Raw flux/divergence arithmetic is dt-independent and terminates immediately;
preflight/EOS input, cancellation and nonadvancing clock failures do not retry.
Every candidate is fully checked before publication. No failed call alters
accepted arrays, clock, generation, diagnostics or last accepted report.
`RetryExhausted` carries attempt count, last attempted dt and failure context;
success reports rejections and the last rejection separately from accepted
field diagnostics. Flux fallback count is zero in S1.

Cancellation callback returns true to cancel at a `CompressibleCheckpoint`.
Preflight occurs before CFL work; CFL visits every face endpoint pair;
candidate work visits each unique face and each candidate cell; diagnostics
visits each cell; publication checks once immediately before swapping state.
Checkpoints identify stage, candidate attempt (1..9, or 0 for preflight/CFL),
and cell when relevant. Cancellation during any attempt discards scratch and
returns `Cancelled` without retries. Cooperatively checked callbacks provide
no hard deadline or real-time guarantee.

`CompressibleError` distinguishes invalid parameters/state/length, allocation,
capacity overflow/limit, arithmetic, cancellation, nonadvancing time, generation
overflow and exhausted retries. State/arithmetic context carries stage, optional
x-fast cell index, optional component index and cause. EOS utility conversions
have no grid cell; initialization and step failures identify one when applicable.

## Diagnostics and arithmetic allowance

Accepted reports identify requested/accepted dt, clock/generation, actual
incident rate/CFL bound/controlling cell (first maximum in x-fast order), method,
EOS, shape/spacing/origin and managed capacity. They report volume-integrated
mass, three momenta and total energy, minima of rho/p/internal-energy/T,
maximum speed/Mach, attempts/rejections and zero flux fallbacks.

Neumaier compensated summation reduces `volume*U` in x-fast order.
`boundary_transfer[axis][side]` is the integrated, outward-signed numerical
transfer for that accepted step. It includes pressure impulse on walls and all
five conserved quantities on open faces. Periodic pairs contribute zero
external transfer because they exchange internally. The ledger residual is
the change in domain totals plus all outward transfers. Raw initial drift
measures the change from initialization and includes physical boundary
exchange. All balances are measured in binary64. The frozen tiny periodic S1
fixtures require normalized drift `<=2e-13`, with scale
`max(abs(initial total),1)` in the stated SI unit system.
Formula/one-step roundoff allowances and continuum accuracy have distinct gates.
`host_step_seconds` is a monotonic elapsed observation covering preflight,
retries, diagnostics and cancellation callbacks, excluding exports.
`host_kernel_seconds` accumulates candidate flux/update time across attempts.
Both observations are separate from physical time and imply no speedup or real-time claim.
Whole-step CPU comparisons include acoustic and shock fixtures.
[CPU solve speed](../implementation/solve-speed.md)

### CPU boundary verification

Run `cargo test --locked --no-default-features --test compressible_contract -- --nocapture`.
The tests compare the six open face transfers with analytical uniform Euler
fluxes, check the wall impulse on each orientation, and exercise a nonuniform
mixed domain with reservoir inflow, extrapolated outflow, a periodic seam and
slip walls. They check all five conservation balances and verify that a call
cancelled just before publication leaves accepted state and diagnostics intact.

The enclosed-box compression test uses the linear standing acoustic mode at
rest around 1 kg/m³ and 1 Pa with relative density amplitude `1e-6` and gamma
1.4. It compares pressure and normal momentum cell averages at a half period,
when pressure reverses sign and normal momentum returns to zero. Grid spacing
and CFL-limited timesteps decrease together. The measured RMS errors combine
pressure and momentum, normalized by their respective acoustic amplitudes.

| Axial cells across 1 m | Normalized RMS error | Order from preceding grid |
| ---: | ---: | ---: |
| 32 | 0.078643 | |
| 64 | 0.040120 | 0.97 |
| 128 | 0.020255 | 0.99 |

An outlet test sends a right-going acoustic pulse with relative density
amplitude `1e-6` and width 0.375 m along a 1 m box at 128 axial cells. After
one acoustic crossing time, the mass transferred through the outlet differs
from the analytical pulse mass by `1.73e-6` relative. The peak left-going
characteristic amplitude over the run is `1.87e-7` of the initial pulse
amplitude. This measurement covers normal incidence at the specified
amplitude. Independent experimental validation, oblique waves and finite
amplitudes remain to be qualified.

All 179 field exports from the established periodic 16³/24³/32³ reference
suite matched the previous solver's fields byte for byte. Six alternating
baseline/candidate runs per periodic workload from
[`solve_speed_lab`](../../examples/solve_speed_lab.rs) also matched field and
diagnostic fingerprints, accepted time, managed array bytes, and step attempts.
Against commit `f68c1327` on one Intel Core Ultra 9 275HX performance core
with Rust 1.92.0 release builds, median paired step-time ratios
(candidate/baseline) were 0.90 on 32³ acoustic, 0.88 on 64×48×1 shock, and
0.94 on 1×48×24 acoustic. Observed ranges were 0.80–1.04, 0.73–0.98, and
0.91–1.33, respectively.

## Nonreacting gas mixtures

`GasMixtureSimulation` takes a runtime list of calorically perfect species
through `GasMixtureProperties`. All species share one velocity and one
temperature. Each species supplies its gas constant `R_k` and heat capacity
`cv_k` through `IdealGas`. Each cell stores nonnegative partial densities in
kg/m³, in the same order as the species list. The sum of partial densities
gives the mixture density. The solver uses energy per unit volume and the
local composition to compute pressure, temperature, and the acoustic speed
used for the CFL bound.

```text
rho   = sum(rho_k)
Cvol  = sum(rho_k * cv_k)
Rvol  = sum(rho_k * R_k)
T     = (E - kinetic_energy_density) / Cvol
p     = Rvol * T
gamma = 1 + Rvol / Cvol
c²    = gamma * p / rho
```

The equation of state follows Dalton's law and uses constant species heat
capacities with a common energy reference. By default the solver evolves the partial
densities with the same face velocities and acoustic diffusion coefficient
as the total mass flux. This first-order advection scheme has numerical
diffusion. Conservative LLF transport can introduce pressure errors at
under-resolved composition interfaces when species heat-capacity ratios differ.
[NASA Glenn perfect-gas mixture formulation](https://www.grc.nasa.gov/WWW/wind/TFAWS2007/Formulation.pdf#page=9),
[Abgrall's multicomponent pressure-oscillation analysis](https://www.sciencedirect.com/science/article/pii/S0021999196900856)

For sharper material contacts, opt in with
`GasMixtureProperties::new(species)?.with_hllc()`. The
[HLLC flux](../../src/compressible/hllc.rs) uses the minimum left-going
and maximum right-going acoustic speeds, estimates the contact speed and
advects each species using the upwind mass fraction times the shared
mass flux. LLF is used for all fields on a face if the contact calculation
fails, the selected intermediate state is inadmissible or the flux is
nonfinite. The accepted report counts those faces in `flux_fallbacks`.
The timestep, candidate validation and conservation checks still apply.
See the [HLLC equations](https://matthewbonanni.github.io/mallard/docs/theory/fluxes/).
This is a first-order inviscid Cartesian gas model. The immersed solid and
projection options belong to the separate incompressible voxel solver.

`GasMixtureProperties::with_mass_diffusivity(D)` sets a common constant
species diffusivity in m²/s. The default is zero. With positive `D`, a face
transfers `−rho_face D grad(Y_k)` for each species mass fraction `Y_k`,
with the harmonic mean of the adjacent densities. The dominant species
receives the residual flux needed for zero net diffusive mass transport.
The same counterflows carry sensible enthalpy `cp_k T_face`, evaluated at
the mean face temperature. Transfers use opposite signs in adjacent cells
and pass unchanged through periodic seams. Exterior diffusive fluxes are
zero, and open reservoirs use the selected advective flux. The timestep
bound includes `4 D sum(1/h²)` over nonsingleton axes in the rate denominator.
This common-coefficient model applies when one diffusivity is appropriate
over the simulated composition, pressure, and temperature range. Variable
transport coefficients, viscosity, heat conduction, and chemistry remain
outside this gas model. [Cantera's mass and enthalpy flux formulation](https://cantera.org/stable/reference/onedim/governing-equations.html#diffusive-fluxes)

```rust
use rheon::{
    GasMixtureFace::{Extrapolated, Periodic, Reservoir, SlipWall},
    GasMixtureProperties, GasMixtureSimulation, GridGeometry, IdealGas,
};

let grid = GridGeometry::new([12, 8, 4], [0.1, 0.2, 0.3], [0.0; 3])?;
let properties = GasMixtureProperties::new(vec![
    IdealGas::new(1.4, 297.0)?,
    IdealGas::new(5.0 / 3.0, 208.0)?,
])?;
let faces = [
    [Reservoir {
        partial_densities: &[0.8, 0.4],
        velocity: [20.0, 0.0, 0.0],
        temperature: 300.0,
    }, Extrapolated],
    [Periodic; 2],
    [SlipWall; 2],
];
let mut simulation = GasMixtureSimulation::from_fn(
    grid, properties, 0.5, 4_000_000, faces,
    |_, _, partial| {
        partial.copy_from_slice(&[1.1, 0.1]);
        ([10.0, 0.0, 0.0], 295.0)
    },
)?;
let report = simulation.step(0.001, |_| false)?;
assert_eq!(simulation.view().generation, report.generation);
let accepted = simulation.view();
assert!(accepted.species_balances[1].boundary_transfer[0][0] < 0.0);
# Ok::<(), Box<dyn std::error::Error>>(())
```

The initializer writes every partial density and returns velocity and absolute
temperature. Uniform, spatially varying, and zero-abundance species inputs are
supported within the validated finite positive mixture state. An open reservoir
supplies its own composition in the same species order. The accepted view
contains cell-major partial densities and mass budgets in kg for each species.
Each budget reports accepted total mass, the signed outward transfer on each
face, and the conservation residual. Slip walls and periodic pairs have
zero exterior species transfer. Cancellation or a failed attempt preserves
the accepted species fields and budgets together with the flow fields and clock.

The payload cap includes the fluid arrays, both partial-density buffers,
species properties, reservoir compositions and reusable mass-budget arrays.
The borrowed view and each step reuse these arrays. Reports use
`llf-euler-ideal-gas-mixture-v1` at zero diffusivity and
`llf-ideal-gas-mixture-common-diffusivity-v1` when diffusion is enabled.
HLLC reports the corresponding method IDs with the prefix `hllc-`.

### Gas mixture verification

Run `cargo test --locked --no-default-features --test gas_mixture_contract -- --nocapture`.
The HLLC checks cover stationary contacts along all axes, advection in both
directions, a Sod shock tube interface checked by the jump conditions,
expansion with a shared LLF fallback and species mass balance.
The three-species tests check the equation of state against independent partial
pressure and energy sums. A mixed-face test compares a reservoir and
extrapolated outlet against an independently evaluated one-cell LLF update,
including the acoustic timestep bound and the pressure and temperature after
the composition changes. It also verifies cancellation immediately before
publication. An oblique Fourier mode checks a three-dimensional species
update across all periodic seams, with and without physical diffusion.

The periodic convergence case advects a sinusoidal composition mode with
partial densities between 0.2 and 0.8 kg/m³ at 0.4 m/s, constant pressure
2 Pa, and common `gamma = 1.4`. The analytical solution translates by 0.25 m.
RMS errors are normalized by the 0.3 kg/m³ species amplitude. The three species
budgets close to binary64 roundoff while the grid and CFL timestep refine.

| Axial cells across 1 m | Normalized RMS error | Order from preceding grid |
| ---: | ---: | ---: |
| 32 | 0.345456 | |
| 64 | 0.201785 | 0.78 |
| 128 | 0.109384 | 0.88 |
| 256 | 0.056991 | 0.94 |

For a stationary composition wave with `D = 0.03 m²/s`, the normalized RMS
errors against Fickian decay at `0.15 s` were `6.64e-4`, `1.55e-4`,
`3.76e-5`, and `9.38e-6` on 12, 24, 48, and 96 cells over 1 m. The
manufactured wave uses identical species thermodynamics and a small acoustic
speed to isolate the physical diffusion rate. In smooth flow at fixed
density and pressure, the leading spatial LLF diffusion along an axis is
about `(abs(u) + c) h / 2` before time-discretization effects. A physical
diffusion measurement requires this numerical contribution to be small
relative to `D`. Species masses and total energy closed to roundoff in
the manufactured test. A sealed two-cell comparison with different
species heat capacities and initial temperatures independently checks the
enthalpy carried in both directions, the unchanged net mass flux, and
cancellation before publication.

Validation with independent experiments, three-dimensional convergence,
and GUI and CUDA execution for compressible gas mixtures remain pending.

The independent single-gas periodic reference assessment still checks 171
accepted steps, with byte-identical fields in all 179 exports compared with
the boundary-enabled solver before the mixture change. In six alternating
runs per existing benchmark, median paired single-gas step-time ratios
for the shared timestep versus that solver were 1.01 for the 32³ acoustic
case, 0.96 for the 64×48×1 shock, and 0.94 for the 1×48×24 acoustic case.
The observed paired ranges were 0.94–1.03, 0.83–1.49, and 0.89–1.13.

## Disposable native reference output v1 and prospective refinement

Parent admitted the independent validator's format at commit
`4621d69747740a950a90d78755fe3bb4e220efe4`,
`docs/plans/cpu-cfd-validation/reports/s1-export-proposal.md` in draft PR73.
It is a verification format, with no recording or dataset compatibility promise.
Changed layouts require coordinated producer/validator updates; stale outputs
are disposable and rejected. The producer emits actual fields and reports;
independent acceptance recomputes thermodynamics/budgets from raw U.

```
cargo run --locked --release --no-default-features --example compressible_reference -- \
  --output .generated/compressible-suite-fresh
```

`--output FRESH_DIRECTORY` is required; parent directories must exist.
Optional `--study-id` selects `s1-cell-average-acoustic-8-12-20-v1` or
`s1-cell-average-acoustic-16-24-32-v2`. With no selector, the original study is
unchanged and `study_id` is omitted, retaining its original format meaning.
An explicit selector emits that exact `study_id`. Parent admitted the prospective
methodological revision at canonical plan
`fc2270a85e38080d9943048aaf689d99545d3715`. Fresh clean native capture and separate
origin-pinned verification passed with independent verifier
`94a831770cb96f0c030b15565e2b5f7cbeb6c916` forwarding the explicit selector.
The prospective result does not retroactively pass the original coarse gate.
Existing outputs are preserved. Each selected study contains eight cases:

| Kind | Shape | Geometry | Initial data | Final time |
| --- | --- | --- | --- | --- |
| uniform | 3x2x1 | h=(.2,.3,.4), origin=(.25,-.5,1) | rho=1.7, u=(.2,-.4,.3), p=.9 | .01 s |
| differential | 3x4x2 | same asymmetric geometry | smooth nonuniform all-axis field; bounded rho,p and transverse velocities | .001 s, one step |
| original acoustic | 8³, 12³, 20³ | unit cube, zero origin | two linear conservative cell-average modes | .08 s |
| prospective acoustic | 16³, 24³, 32³ | unit cube, zero origin | same two conservative cell-average modes | .08 s |
| sod | 24x2x2, 48x2x2, 64x2x2 | unit cube, zero origin | face-aligned periodic Sod jump | .08 s |

Gamma=1.4, R=287 and C=.5. Each actual request is the remaining target interval;
accepted steps are capped by CFL/retries. No exact-time overwrite occurs.
At most 10,000 steps per case and a conservative 2GB raw-field budget bound
example output. Failures retain partial files and never publish `suite.json`.
The temporary manifest is `suite.partial.json`; it is renamed only after all
field and manifest writers flush. This is a completion convention, not an
atomic archive, fsync durability or concurrent-writer promise. Only the acquired
fresh output directory belongs to this run; no outputs belong in commits.

`suite.json` contains `schema_version=1`, `method="llf-euler-periodic-v1"`,
gamma/R, SI component units, output bounds, optional `study_id` and `cases`.
The `study_id` is the selected CLI identifier. Missing ID means only the original
8/12/20 population; prospective 16/24/32 requires its explicit ID. Unknown,
malformed or mixed populations must reject at the independent reader. Original
failed receipts stay unchanged; a new ID cannot reclassify them. Each case identifies
kind, id, shape, spacing/origin, periodic boundary, x-fast layout, initialization,
CFL/target and managed capacity. Every accepted frame (including initial) carries
actual native `generation`, `time_s`, `requested_dt_s`, `accepted_dt_s`, a
relative `file` path and accepted diagnostics. Initial generation/time/dt are
zero. Subsequent frames carry actual rate/CFL/control, attempts/rejections,
zero flux fallbacks, step/kernel host seconds, ledger/initial drift and optional
last rejection stage/cell/component/cause. Fields use case-directory six-digit
ordinals; CSV header is exactly `rho,mx,my,mz,E`, followed by one row per x-fast
cell and `.17e` binary64 round-trip values. No index or coordinates duplicate
layout metadata. Primitives are independently derivable from U.

The uniform initializer is `uniform-v1`. Differential `exported-initial-v1`
uses native bounded smooth primitives sampled at centers; this case tests one-step
translation from its exported initial values, not continuum cell-average accuracy.
Its rho/p stay in [.5,2], velocity components in [-1,1], and all axes vary.

Acoustic `linear-conservative-cell-average-v1` uses modes
`(k,w,phi)=((1,1,1),1,0),((1,-1,2),.5,pi/3)`, epsilon=1e-6 and c=sqrt(gamma).
Let each `s=epsilon*w*sin(2*pi*k dot x+phi)` multiplied by
`product(sinc(pi*k_d*h_d))` for its exact cell average. Initial U is
`rho=1+sum(s)`, `momentum=c*sum(s*k/|k|)` and
`E=1/(gamma-1)+gamma/(gamma-1)*sum(s)`.
This is linear conservative initial data: the finite-amplitude nonlinear Euler
residual is O(epsilon²). It has no quadrature error and supplies no finite-amplitude
exact-Euler claim. The validator independently measures its linearization defect.
Prospective grids provide 8/12/16 cells per shortest coordinate wavelength;
the admission does not assert eight cells along an oblique wave normal.
The measured adjacent density orders are .79284710/.85699801, and finest
first-mode phase-speed error is .19113%. These bound this fixture study;
they establish no universal convergence/order or high-Mach accuracy guarantee.

Sod `sod-cell-average-v1` has `(rho,u,p)=(1,0,1)` left of x=.5 and
`(.125,0,.1)` right; the jump aligns to cell faces and a second jump is periodic.
The independent isolated-fan oracle integrates conservative U in each cell,
splitting at waves, then derives pressure. Comparisons use cells centered in
`.2<x<.8` at t=.08 before periodic-image waves reach those cell extents.
The validator measures root/quadrature uncertainty without changing frozen gates.

Origin admission is separate: the validation owner executes a pinned clean
committed binary and externally binds source commit/tree/build/executable,
exact command controls, artifact hashes and actual clocks. Metadata alone cannot
prove which physics ran; copied solver reports are not independent verification.
