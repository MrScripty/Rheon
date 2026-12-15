# Transient velocity, pressure and shear on a fixed bracket

**Finer grids improved RMS velocity, pressure and wall shear error in
all 12 comparisons with matching wall cuts. Peak velocity error improved
in only two.** At 128³ the standard material solver had 0.095% RMS
velocity error and 8.60% RMS shear error. This test prescribes a smooth
laminar solution inside a sealed cube. It does not establish accuracy
for turbulent separation, an open wake or measured CAD drag.

## What grid refinement buys

The [material solver](../../examples/voxel_cut_stokes/material.rs) used
donor-cell transport, the ordinary cut-wall stress, CUDA viscosity and
CUDA multigrid. Each row covers the same 8 ms oscillation at a 0.5 ms
step with the part at its original position.

| Voxels/m | Velocity RMS, % | Peak velocity, µm/s | Pressure RMS, µPa | Wall shear RMS, % | Peak shear, µPa | Pressure reaction, µN | Pressure from surface, µN |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 32 | 0.1900 | 30.89 | 52.74 | 25.62 | 24.57 | 9,484 | 14.24 |
| 48 | 0.1533 | 34.38 | 38.80 | 17.06 | 17.88 | 2,909 | 8.29 |
| 64 | 0.1341 | 35.93 | 32.67 | 12.12 | 15.59 | 3,337 | 7.04 |
| 96 | 0.1087 | 37.19 | 26.79 | 9.04 | 10.16 | 2,243 | 5.87 |
| 100 | 0.1043 | 37.27 | 26.33 | 5.78 | 8.30 | 4,393 | 5.77 |
| 128 | 0.0949 | 37.08 | 24.43 | 8.60 | 11.28 | 2,394 | 5.39 |
| 132 | 0.0936 | 37.08 | 24.28 | 8.38 | 10.23 | 2,447 | 5.38 |

All quantities are errors. Percentage errors divide the space-time RMS
error by the exact RMS over the same samples. Pressure reaction follows
the applied change in free momentum. The last column integrates a
quadratic surface reconstruction with linear fallback. A precise
surface estimate can coexist with a much larger error in the force
implied by the fluid update.

Wall placement matters. At 100/m the part coincides with cell planes.
The unshifted shear error increases from 5.78% to 8.60% between 100
and 128/m. Adding 100 cells per metre preserves each bracket plane's
fractional position within a cell. From 32 to 132/m the unshifted
shear error drops from 25.62% to 8.38%. With a quarter-cell X shift
it drops from 26.65% to 8.66%. The physical shift changes with spacing,
so each comparison uses the exact solution for that placement.

For all six schemes at both shifts the RMS field errors and both
pressure force errors decreased in these pairs. Peak shear improved
in all 12. Integrated shear force improved in 10. Both exceptions used
planar traction. Only `diagonal6` reduced peak velocity error in both
pairs. A two-grid comparison does not establish a convergence order.

### Where the largest errors occurred

The `donor-peaks` run records the face and patch with the largest
absolute errors at every endpoint. At 32, 64 and 128/m the largest
velocity error over the cycle was in the Y component at 3.5 ms, half
a voxel from the high-X **outer box wall**. At 128/m the face centre
was (0.996094, 0.921875, 0.511719) m. The computed component was
1.2444 mm/s against 1.2073 mm/s. The largest bracket shear error was
11.28 µPa at 6 ms on the face at y = 0.21 m, close to x = 0.602 m.
These are two separate places to check the tangential stress.

Time refinement alone changed little in the wall result. At 64/m
halving the step to 0.25 ms changed velocity error from 1.001 to
0.955 µm/s and pressure error from 32.67 to 28.98 µPa. Shear changed
from 12.12% to 12.11%. At 32/m, 1, 0.5 and 0.25 ms gave 25.64%,
25.62% and 25.61%. A 1 ms step exceeded the weighted viscous stability
limit at 64 and 128/m, with stability numbers of 1.095 and 1.363.
The comparison uses 16 accepted steps on every grid.

## A known solution with reversing flow

Use the [pressure test's bracket, polynomial curl U and quadratic
pressure p](voxel-wet-projection.md#test-with-a-known-answer)
in a 1 m cube with density ρ = 2 kg/m³, dynamic viscosity μ = 0.002 Pa·s
and all walls at rest. The pressure gradient is g + Hx. The curl
potential vanishes quadratically at every wall plane. Thus U is
divergence free and satisfies no slip. Prescribe u = a(t) U with
a(t) = sin(2πt/P), P = 8 ms. Start from rest. The interval-mean
acceleration in m/s² is

```text
b = (a_end − a_start) U / Δt + (∇p − μ mean(a) ∇²U) / ρ
    + mean(a²) (U · ∇) U
```

Omit the final term for unsteady Stokes flow. The forcing comes from
the continuous equations and is independent of the numerical solution.
Use trigonometric integrals in time and [polynomial integrals](../../examples/voxel_cut_stokes/exact.rs)
over each actual opening, including products through degree 20.
Tests compare them with quadrature and independent derivatives.
The pressure force is −V(g + H x̄), with part volume V = 0.08778 m³
and solid centroid x̄. The integrated shear follows by integrating
μ∇²U over the two solid arms and applying the divergence theorem.
Tests also integrate the stress over the six sides and both caps.

[Field errors](../../examples/voxel_cut_stokes/bracket.rs) use open
area for component velocities, wet volume for pressure at nominal
cell centres after removal of a constant gauge, and patch area for
tangential traction vectors at patch centroids. Peak velocity is the
largest component error. Peak shear is the largest vector error.
The endpoint comparison uses the accepted state. The integrated
viscous reaction uses the velocity entering the viscosity step, after
transport when enabled, compared to the exact start of the interval.
Load errors use Euclidean distance. Cycle RMS weights all equal steps
equally, including the return to rest.

## Isolating the outer wall

The [one-dimensional control](../../tools/stokes_wall.py) takes the
Y velocity profile through the worst 128³ face. Fix y = 118/128 m and
average over 65/128 ≤ z ≤ 66/128 m. Keep those coordinates on every
grid. Integrate the resulting polynomial F(x) exactly over each slab.
Solve only for tangential diffusion between stationary walls at x = 0
and x = 1 m, with the same sine in time. Apply the prescribed mean
acceleration Δa F / Δt − (μ/ρ) mean(a) F″. This removes pressure,
transport, the bracket and transverse derivatives.

At the low wall let a and b now denote the first two velocity averages
inward from the wall. The usual derivative is 2a/h. Fitting a quadratic
that vanishes at the wall to the two **slab averages** gives
(3.5a − 0.5b)/h. Reverse the sign at the high wall. Apply each wall
flux to its adjoining slab and use first differences for interior
fluxes. These coefficients depend on how the velocity is sampled.

| Slabs | Steps | Peak velocity error, half-cell / quadratic, µm/s | Peak high-wall shear error, half-cell / quadratic, µPa |
|---:|---:|---:|---:|
| 32 | 16 | 39.06 / 20.37 | 829.4 / 325.1 |
| 64 | 16 | 41.82 / 16.50 | 465.9 / 96.4 |
| 128 | 16 | 40.86 / 13.97 | 248.5 / 19.9 |
| 128 | 128 | 38.30 / 5.91 | 251.7 / 27.4 |
| 256 | 128 | 30.65 / 2.75 | 128.5 / 4.91 |

Time refinement at 128 slabs further reduced velocity error but raised
the quadratic stress error. Cancellation of errors can make the
coarser time step look better. Across 32 histories, wall impulse and
viscous energy defects per unit area stayed below 1.59 × 10⁻²² N·s/m²
and 1.21 × 10⁻²¹ J/m².

The quadratic update is nonsymmetric. Write the unforced step as
u⁺ = u − rKu, with r = μ Δt / (ρ h²). Each end of uᵀKu includes the
wall term and the first interior difference. Together they give
Q = 4.5a² − 2.5ab + b² = (b − 1.25a)² + 47a²/16. The rest is a sum
of squared interior differences. Bound each interior row square by
twice the sum of its two squared differences. At each end,
(4.5a − 1.5b)² + 2(a − b)² ≤ 6Q. Each remaining difference occurs
at most four times. Thus ‖Ku‖² ≤ 6uᵀKu and r ≤ 1/3 is sufficient for
non-increasing viscous energy in this control. The [3D wall
comparison](voxel-outer-wall.md) derives a separate stability limit
including mixed strains, then checks both channels and the bracket.
The exterior option is independent of planar traction on the part.

## What the six methods changed

The table uses the same unshifted 128³ grid and 16 steps. Each entry
is an error. The first three runs isolate viscous and pressure effects.
The last three include advection and its matching forcing term.

| Method | RMS velocity, µm/s | RMS pressure, µPa | RMS shear, % | Pressure reaction, µN | Surface pressure force, µN | Shear force, µN |
|---|---:|---:|---:|---:|---:|---:|
| `mac` | 0.7104 | 24.41 | 8.60 | 2,394 | 5.392 | 0.210 |
| `diagonal6` | 0.7361 | 34.49 | 8.40 | 5.348 | 5.339 | 0.203 |
| `split6` | 0.7104 | 24.43 | 8.61 | 5.373 | 5.383 | 0.210 |
| `donor` | 0.7116 | 24.43 | 8.60 | 2,394 | 5.391 | 0.210 |
| `centered` | 0.7104 | 24.45 | 8.60 | 2,394 | 5.392 | 0.210 |
| `planar` | 0.6965 | 24.44 | 16.36 | 2,394 | 5.404 | 0.452 |

The six-link pressure mass sharply reduced reaction error but raised
pressure and velocity errors. `split6` divides just the known
divergence-free acceleration by the stored-to-aperture speed ratio.
It requires information normally unavailable in a general flow.
The planar option improved velocity RMS slightly and nearly doubled
shear error here. At 132/m it reached 45.44% shear error. Keep all
three changes experimental. These small velocities and short duration
also give a weak test of advection accuracy.

## Solver contracts and balances

[CutStokesSimulation](../../src/voxel_material/stokes.rs) starts from
rest in a sealed single-fluid cut domain. `None` selects standard
staggered mass and `Some(6)` selects [six-link weights](voxel-wet-projection.md).
Stored speed v carries momentum. With weights, physical speed u = T v,
mass M = ρhAT and pressure force −AT Δp for opening area A and normal
spacing h. Apply viscous strain and body acceleration to v, project
the resulting aperture speeds, then recover v. Pressure runs on CPU
or CUDA. Viscosity runs on CPU.

The same symmetric strain matrix K acts on both mass choices.
If Rᵢ bounds each absolute row sum after normalizing with the ordinary
masses mᵢ, then 2|xy| ≤ x² + y² gives K ≤ diag(Rᵢ mᵢ) as quadratic
forms. The [explicit step](../../src/voxel_material/viscosity.rs)
requires Δt maxᵢ(Rᵢ mᵢ / Mᵢ) ≤ 1. The [balance check](../../src/voxel_material/stokes/balance.rs)
sums normal reactions at fixed samples, tangential loads, constrained
samples, pressure and body impulse before accepting an interval.
With fixed walls the kinetic energy change is

```text
ΔE = −Δt D + ½‖Δv_visc‖²_M + W_body + W_pressure − ½‖Δv_projection‖²_M
```

Here D is the viscous dissipation rate. Body work uses the average of
speeds bracketing the acceleration. Pressure work uses the final speed
and pressure impulse. On weighted runs this must equal Δt times the
sum of pressure times outgoing volume flux over cells. Across 1,080
Stokes intervals the absolute work mismatch was below 1.30 × 10⁻²³ J
with weights and reached 1.22 × 10⁻¹² J with ordinary MAC inertia.
The largest energy and impulse defects were below 1.18 × 10⁻¹⁸ J and
2.44 × 10⁻¹⁹ N·s across all three methods.

[ForcedCutSimulation](../../src/voxel_material/step/forced.rs) takes a
fresh sealed single-fluid material simulation. It uses standard
transport, viscosity, gravity, projection and acceptance checks.
It adds the supplied acceleration after gravity. Reported extra
impulse and work cover only this additional source. The CSV supports
a viscous energy check. It omits the full Stokes energy budget because
transport changes the velocity first. CUDA runs use CPU transport for
donor cells and the CUDA bulk path for centered and planar cases.
The wrapper excludes thermal coupling, species diffusion, periodic
and open boundaries, capillarity, incremental pressure, wall strips
and pressure response probes.

Both APIs accept `step(dt, [ax, ay, az], cancelled)` with three
finite face arrays in staggered grid order, zero on blocked and
exterior faces. A failed or cancelled step preserves the last accepted
fields and time. Neither wrapper shortens a step because the interval
mean can depend on its duration. These are headless verification
paths. Ordinary runs, recording and desktop selection are unchanged.

## Independent checks and reproduction

The [SciPy reference](../../tools/stokes_reference.py) assembles a
separate discrete system and factors its pressure matrix directly.
It checks four reversing steps on a 20³ grid with a centred 4³ solid
for standard and weighted Stokes flow. Both CPU and CUDA differed
from the reference by less than 9.6 × 10⁻¹⁶ m/s in peak speed,
5.2 × 10⁻¹⁴ Pa in RMS pressure and 9.2 × 10⁻¹⁸ N in shear components.
These are aggregate comparisons on an aligned box. They do not
independently verify local stresses at arbitrary cuts.

The bracket study covered 120 histories and 2,160 accepted intervals.
Each method used seven CUDA grids at two placements, four additional
time refinements or coarsenings and two CPU runs at 32³. On the
paired CPU and CUDA steps the largest differences in reported peak
velocity and pressure reaction errors were below 1.05 × 10⁻¹⁷ m/s
and 4.0 × 10⁻¹⁷ N. Projected divergence stayed below 3 × 10⁻¹² s⁻¹.

From the repository root, use a CUDA build for both backends. For
CPU only, build with `--no-default-features` and use `cpu-mg`.
The sparse box check requires NumPy and SciPy. The [history
checker](../../tools/stokes_history.py) needs only Python.

```sh
out=$(mktemp -d)
export RAYON_NUM_THREADS=3 OPENBLAS_NUM_THREADS=1
cargo build --locked --release --features cuda,parallel --example voxel_cut_stokes
bin=target/release/examples/voxel_cut_stokes
"$bin" cuda-mg 128 0 16 > "$out/stokes.csv"
"$bin" cuda-mg 128 0 16 material > "$out/material.csv"
"$bin" cuda-mg 128 0 16 donor-peaks > "$out/locations.csv"
python3 -B tools/stokes_history.py "$out/stokes.csv"
python3 -B tools/stokes_history.py --material "$out/material.csv"
"$bin" cpu-mg --box > "$out/cpu.csv"
"$bin" cuda-mg --box > "$out/gpu.csv"
python3 -B tools/stokes_reference.py --compare "$out/cpu.csv" "$out/gpu.csv"
cargo test --locked --release --features cuda,parallel --test voxel_cut_stokes_contract \
    --test voxel_forced_cut_contract --example voxel_cut_stokes -- --include-ignored
python3 -B tools/stokes_wall.py > "$out/wall.csv"
PYTHONPATH=tools python3 -B -m unittest test_stokes_history test_stokes_reference test_stokes_wall
```

The example accepts 32–164 cells/m, an X displacement of −0.5 to
0.5 cells and 4–4,096 steps subject to stability. Omit the final
argument for all three Stokes methods, use `material` for all three
transport methods or select one method by name. `donor-peaks` adds
12 location and value fields to each donor row. Axis 0, 1 or 2 means
X, Y or Z. Face coordinates are nominal centres and velocities are
opening averages. Wall coordinates are patch centroids and normals
point out of the part. The first 28 columns match the regular donor
history. Use the ordinary CSV for the strict history checker.
