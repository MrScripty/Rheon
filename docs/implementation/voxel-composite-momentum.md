# Momentum and drag on a nested open grid

How much does using a coarse outer grid change the force on the bracket?
A useful comparison holds the near-wall spacing, inlet history and every
accepted timestep fixed. Use a uniform fine run as the numerical reference.
Compare surface drag and momentum inferred from the fluid independently.

On a 64³ parent with a fine region capped at eight parent cells of
padding, peak drag differed from uniform 128³ by **0.788 mN** during
acceleration and **0.0196 mN** during the following hold. This comparison
isolates the effect of nesting. The absolute wall model error remains
unknown. The [uniform grid study](voxel-bracket-faces.md) found a much
larger 16.51 mN change in mean hold drag from 96³ to 128³.

## Try a small comparison

From the repository root, use Bash and Python 3. The four CPU runs
take a 16³ parent and a 32³ reference through 6 ms of acceleration
and 6 ms at constant inlet speed. The control uses the coupled inlet
without the boundary moment correction.

```bash
set -e
cargo build --locked --release --no-default-features --example voxel_wall_refinement
out=$(mktemp -d)
exe=target/release/examples/voxel_wall_refinement
args=(--inlet=0.1 --ramp-s=0.006 --integrated-inlet --planar-traction
      --end-time=0.012 --steps=12)
coupling=(--two-way --pressure-passes=2 --subface-pressure --shared-viscosity)
function run_bracket() {
    local path="$out/$1"
    shift
    "$exe" cpu-mg "$@" "${args[@]}" --history-csv="$path.history.csv" \
        --budget-csv="$path.budget.csv" > "$path.log"
}
run_bracket uniform 32 uniform
run_bracket fixed 16 2 "${coupling[@]}" --balanced-inlet
run_bracket growing 16 2 "${coupling[@]}" --balanced-inlet --grow=16,0.000001
run_bracket control 16 2 "${coupling[@]}" --coupled-inlet --grow=16,0.000001
comparison=(--reference "32=$out/uniform.budget.csv" --split-s=0.006
            "Growing=$out/growing.budget.csv" "Fixed=$out/fixed.budget.csv"
            "Control=$out/control.budget.csv")
python3 -B tools/bracket_composite.py "${comparison[@]}"
python3 -B tools/bracket_composite.py "${comparison[@]}" --csv > "$out/windows.csv"
python3 -B tools/bracket_composite.py "${comparison[@]}" --html "$out/index.html"
```

Open the printed HTML path in a browser. Use **Go to growth** and the
step slider to examine the interval before and after a change in grid.
Choose **Growth transfer** to see the spatial jump or **Drag difference**
to see the deviation from the reference. The window CSV includes
separate startup and hold peaks, signed impulse sums, counts of steps
with pressure work and the largest grids in each window.

Use a fresh output path for HTML. The tool reads the matching
`.history.csv` and `.budget.csv` files, with a common run name.
Supply one `--reference` per fine grid edge. The tool checks accepted
times and durations, inlet profile and volume, wall method, force
history, changing grid bounds, momentum continuity and balance
identities. The split must be an accepted interior time at or after
the ramp ends. Uniform CSVs retain their existing format. Set the
correct reference edge and keep geometry, materials and momentum
scheme identical across runs. The CSVs cannot establish those inputs
independently.

## What changes in the solver

On a [stationary, single-fluid open block](voxel-wall-refinement.md#open-bracket),
call `let (step, audit) = refined.step_with_open_momentum(dt, cancelled)?;`.
The first result is the usual `RefinedStepReport`. The second is a
[`RefinedOpenMomentum`](../../src/voxel_material/step/refinement/momentum.rs)
in world XYZ. The bracket exports the X component for each accepted
step. Use `--budget-csv` only with `--inlet`. Per-patch exports still
require a uniform grid. The desktop remains single-grid.

The audit works with one-way and two-way coupling, abrupt, ramped
or interval-mean inlet histories and a fixed or expanding block.
It requires global stepping. Closed domains and local transport
subcycling return `UnsupportedOpenMomentum`. Both levels must succeed
before publication. Rejected trials discard their measurements.
Cancellation also rolls back a provisional expansion. The optional
reductions run on the CPU even with CUDA and require no additional
grid-sized audit fields.

### Ownership and transfer

Sum each wet cell's mass times the average speed on its two opposing
faces for each component. Use all fine cells and only parent cells
outside the block. An interface normal speed carries a parent half cell
and four fine half cells. With cell volume V on the parent their joint
mass is 3ρV/4. At a physical plane use only the adjacent half mass.
In this unit cube at 1 kg/m³, when the fine grid covers a fraction f of
the inlet, the prescribed impulse is (1 − f/2) Δu / (2N) in N·s for
parent edge N. Use the new footprint after expansion.

Measure momentum three times. P₀ is the last accepted value before
growth, P₁ is the result of spatial transfer and P₂ is the end of the
accepted step. Check P₁ − P₀ against the independent
[shell transfer](voxel-growth-momentum.md) T. Store their difference
in `transfer_closure_ns`. A whole-domain child uses the uniform audit
after transfer. Use the following identities component by component.
Here S is reconstructed impulse **on the solid**, B sums the physical
inputs to the fluid and R is `balance.residual_ns`.

```text
R = P₂ − P₀ − T − B + S
fluid-inferred mean reaction on solid = (S − R) / dt
R = transfer_closure + transport_residual + viscosity_residual + pressure_residual
```

B includes convected momentum through openings, gravity on active
masses, prescribed half-cell changes, normal pressure, viscous traction
and external wall shear. Each portion of a physical boundary belongs
to exactly one grid. Constrained faces use adjacent cell pressure,
pressure outlets use the prescribed value. The extrapolated inlet
pressure is an additional diagnostic. Both R and the discrete closure
already subtract T once.

### Why closure can be small while the force changes

- **Advection.** Compare net convected momentum with the actual
  [staggered transport](../../src/voxel_material/transport/impulse.rs)
  through exterior, blocked and coarse/fine links at each weighted
  transport stage. Exchange into the fine region may be substantial
  even when opposite impulses cancel. Perimeter advection on prescribed
  endpoints is included in exterior advection.
- **Viscosity.** Recompute the [stress impulses](../../src/voxel_material/step/refinement/stress.rs)
  from the fields entering diffusion. Account for blocked normal
  stress and constrained shear separately. The latter includes
  [blocked solid samples](voxel-wall-regions.md#momentum-at-a-corner)
  from the child once, alongside exterior constraints on each level.
  The net intergrid impulse
  includes prescribed endpoints on shared perimeter stencils.
  Adding the perimeter terms again would double count them.
- **Pressure.** Compare the [applied gradient and feedback](../../src/voxel_material/step/refinement/momentum/pressure.rs)
  on the joint mass with the area integral of the adjacent cell jump.
  Align the fine pressure reference if the block has no pressure
  boundary. The applied minus matched impulse is already included in
  `pressure_discretization_ns`. Its sign is opposite to the missing
  impulse in the two-way report. The reset of normal velocities is
  separate. It tracks the change in the difference between the fine
  mean and parent normal speed, weighted by ρV/4, after removing the
  provisional inlet sample. Pressure work is an energy in joules.
  It is available on partial two-way steps only.

For the bracket CSV, omit the common `_x_ns` suffix below. The
discrete balance replaces the surface approximations with the
operators applied to momentum. Small closure checks the accounting.
It provides no bound on the surface discrepancy or pressure work.

```text
operator_residual = residual − pressure_discretization
                  + solid_normal + constrained_shear
                  − interface_viscosity − trace_reset
closure = operator_residual + transport
        − dual_exterior − dual_blocked − interface_advection
```

## Matched bracket runs

All 31 CUDA runs use centered momentum, planar traction, the integrated
cubic inlet ramp to 0.1 m/s, 0 Pa outlet and free-slip transverse
walls in the [unit cube](voxel-wall-refinement.md#open-bracket). All
accepted twelve 1 ms intervals and admitted 0.900 L. Use the CPU
recipe above with `--features cuda,parallel` in place of
`--no-default-features` and `cuda-mg` in place of `cpu-mg`. The
reference runs use edges 24, 32, 64 and 128. Nested runs start with
padding two. For an edge N use these settings in addition to the
common startup and wall options.

| Case | Parent edges | Coupling and growth |
|---|---|---|
| One way | 12, 16, 32 | Default |
| Independent | 16, 32 | `--two-way --independent-advection` |
| Paired | 16, 32 | `--two-way` |
| Local | 12, 16, 32 | Paired plus `--pressure-passes=2 --subface-pressure` |
| Shared | 12, 16, 32, 64 | Local plus `--shared-viscosity --balanced-inlet` |
| Free | 12, 16, 32 | Shared plus `--subface-viscosity` |
| Capped growth | 16, 32, 64 | Shared plus `--grow=P,0.000001` with P = 3, 4, 8 respectively |
| Growing | 12, 16, 32, 64 | Shared plus `--grow=N,0.000001` |
| Unbalanced growth | 16, 32, 64 | Growing with `--coupled-inlet` in place of `--balanced-inlet` |

### Accuracy and size at 128³ fine spacing

Select **Hold** in the report to rescale the axes after the inlet stops
accelerating. The peak gap is the largest absolute difference in total
X force at corresponding accepted steps. The two means cover the 6 ms
hold. The flow is still developing.

| Grid | Peak grid cells | Peak gap during ramp (mN) | Peak gap during hold (mN) | Mean hold drag (mN) | Mean hold reaction (mN) |
|---|---:|---:|---:|---:|---:|
| Uniform 128³ | 2,097,152 | 0 | 0 | 76.7304 | 76.9448 |
| Shared 64 | 741,952 | 1.7820 | 0.07374 | 76.7994 | 77.0223 |
| Capped growth 64 | 1,335,232 | 0.7883 | 0.01962 | 76.7485 | 76.9638 |
| Growing 64 | 2,359,296 | 0.7883 | 0.00838 | 76.7377 | 76.9523 |
| Unbalanced growth 64 | 2,359,296 | 0.7044 | 0.00866 | 76.7371 | 76.9517 |

The fixed child has 84 × 84 × 68 cells. The cap stops growth at
108 × 108 × 92 on step four. The unrestricted child reaches 128³
on step nine. Grid cells include the covered parent and dry cells.
For C covered parent cells the solver retains N³ + 8C cells on the
two current grids. The physical composite contains N³ + 7C cells
before removing solids. Temporary grids during expansion, multigrid
levels and work arrays add memory. At the cap the solver reports
584.9 MB of host and 259.6 MB of device payload against 913.7 MB and
407.1 MB for uniform. These are allocation estimates for the current
grids, without a peak memory measurement.

### Which terms matter

Across 372 accepted steps and 30 expansions the maximum unexplained
X impulse was 1.944 × 10⁻¹⁶ N·s. The largest difference between the
shell calculation and the change in total momentum during growth was
1.041 × 10⁻¹⁷ N·s. These small values coexist with appreciable changes
in drag. In particular, the capped hold surface discrepancy was
−1.292 µN·s against −1.287 µN·s on uniform 128³.

- On the 32³ parent, pairing the advective flux reduced the peak
  advection imbalance from 1.77 × 10⁻⁸ to 2.06 × 10⁻²¹ N·s.
  The peak hold drag gap increased slightly from 0.214 to 0.219 mN.
  The one-way, shared and growing configurations produced gaps
  of 7.747, 0.0829 and 0.00501 mN. Several settings change across
  those three cases.
- For the shared 12³ case the fine block spans 5/6 of the X opening.
  Perimeter advection and viscosity reach 4.00 × 10⁻⁸ and
  1.93 × 10⁻⁹ N·s. Omitting the prescribed endpoints would leave
  a measurable imbalance even with common fluxes and stress.
- On growing 16³, 32³ and 64³ parents the largest signed X jumps
  without moment balancing were +0.768, +0.969 and +0.952 µN·s.
  With balancing the largest magnitude was below 7.31 × 10⁻¹⁵ N·s.
  On the 64³ parent balancing increased the peak startup gap from
  0.704 to 0.788 mN. Momentum preservation alone cannot select an
  accurate force model.
- During startup the summed pressure work residual on the 64³
  parent was 244 nJ on the fixed block and 53.3 nJ with capped growth.
  Both had six partial steps. During hold only two unrestricted
  growth steps had an artificial interface. Blank work entries mean
  unavailable. Separate the pressure response on free velocities
  from the reaction enforcing the boundary moments before judging
  a change in the pressure transfer.

The [contract tests](../../tests/voxel_open_refinement_contract/momentum.rs)
also check all components against separate cell integrals, including
gas, gravity, a split inlet, a shortened step, rollback and whole-domain
agreement. This short single-fluid experiment does not establish
physical accuracy for engineering loads, turbulence or moving geometry.

### Cost without the momentum audit

Two sequential passes in opposite order on a GeForce RTX 5090 Laptop
GPU used the same CUDA release binary, six Rayon workers and the same
histories and wall exports, omitting `--budget-csv`. Step times cover
12 accepted steps. One interrupted capped run was restarted and its
incomplete files excluded. Every completed run matched the audited
history and wall snapshot byte for byte.

| Configuration | First pass (s) | Reverse order (s) |
|---|---:|---:|
| Uniform 128³ | 28.11 | 28.22 |
| Shared 64 | 27.41 | 27.01 |
| Capped growth 64 | 44.24 | 44.58 |

The fixed block used 35.38% of the uniform grid cells but saved only
0.70–1.21 s. The capped block reduced the drag gap at higher runtime.
Prefer uniform 128³ for this comparison if it fits. For lower memory,
start with a fixed block and check the load against the fine reference.
Two passes on a short accelerating flow cannot predict sustained
throughput. Profile projection passes, transfer and stress evaluation
separately before choosing a growth policy for a longer simulation.
