# Viscous stress across refinement boundaries

For a stationary part in a single liquid or gas, enable shared viscosity
after [two-way transport](voxel-interface-momentum.md). This experimental
option uses one viscous operator over the exterior parent and the whole
child. It is available in the Rust API and the headless bracket example.
Use the fine report for body loads.

```rust
let mut flow = RefinedCutCells::new(parent, 4, device_limit_bytes)?;
flow.enable_two_way_with_pressure_passes(2, 2, 2);
flow.enable_viscous_coupling()?;
let report = flow.step(dt, |_| false)?;
if let Some(v) = report.interface_viscosity {
    println!("{} W dissipated, {} J from normal constraints",
             v.dissipation_w, v.normal_trace_work_j);
}
```

Choosing a new two-way configuration clears this option. One-way and
independent advection reject it. When the fine grid spans the entire
domain the two grids run independently, and `interface_viscosity` is
absent. The same field is absent when shared stress is disabled.

## What changes in the step

The [paired transport stages](../../src/voxel_material/transport/stages.rs)
supply velocities to both grids before diffusion. In incremental mode
the old pressure gradient and gravity act before evaluating strain.
The first step from rest has no old pressure. It evaluates viscous
loads before gravity just like the single-grid method.

The [CPU assembly](../../src/voxel_material/viscosity.rs) and
[CUDA assembly](../../src/voxel_material/viscosity/cuda.rs) exclude
covered coarse cells and their mixed edge rows. Each physical wall
panel contributes once. Fine geometry owns every cut surface.
Covered parent pressure openings receive the four fine half cells'
mean predictor before the global projection. Prescribed speeds stay
fixed. A partial coupled step has no independent parent body load.
Its coarse viscous report describes just the exterior. The coarse
pressure solve still covers the full domain.

Normal strain in each cell uses the usual difference of the two
opposing face speeds divided by their spacing. A coarse normal on an
artificial plane normally shares one increment with four child normals. With
coarse cell volume V and fluid density ρ, the five half masses are
`ρV/2` and four copies of `ρV/16`. Sum their forces and divide by
`3ρV/4`. The force apportioned to each half cell then gives the same
acceleration. This retains the four pre-existing differences between
fine normal speed and the tile mean during viscosity. The optional
[subface update](voxel-subface-pressure.md#what-the-iteration-solves)
shares only the mean acceleration. It uses the separate half masses
for the explicit stability limit.

### Shear and corners

A [mixed edge](../../src/voxel_material/viscosity/interface/shear.rs)
for components a and b uses a single strain

```text
S = ∂b u_a + ∂a u_b
D = μ Δa Δb Δc S²
```

With b normal to a refinement plane, the coarse and fine tangential
samples are H_b/2 and H_b/4 from that plane. Use their difference
across Δb = 3H_b/4. In the other direction use adjacent fine normal
speeds at Δa = H_a/2. Each edge segment has length Δc = H_c/2.

Evaluate the coarse tangential velocity at the fine edge. An even
fine endpoint uses the coincident coarse endpoint. An odd endpoint
uses half of each neighbouring coarse velocity. Along c, add or
subtract one quarter of a centred coarse difference, with a one-sided
difference at a physical end. The two values average to the original
coarse velocity. Where two artificial planes meet, both derivatives
cross levels. The edge then owns 9/16 of a coarse cross-section and
is visited once. Physical ends and periodic seams retain their own
topology.

For every participating speed uᵢ the fluid receives
`−μ Δa Δb Δc S (∂S/∂uᵢ)`. This transpose of the sampling operation
returns the force to every contributing endpoint, including the ones
used for interpolation. It cancels opposite impulses, gives power
−D on a free row and gives zero strain for a rigid rotation.
The interface work runs on the host. The CUDA bulk kernels use their
existing cell coefficients and face masses. No new mesh-sized arrays
are allocated.

### Stability and work

For each positive weighted strain with coefficients cᵢ and weight w,
accumulate the row bound `w αᵢ Σαⱼ` with `αᵢ = |cᵢ| / √mᵢ` on active
speeds. Shared normal increments use the combined mass in each
occurrence of the row, and their five row bounds add before taking the
maximum. Applying the triangle inequality before merging duplicate
coefficients is conservative. Kinetic energy and the actual split
impulses still use each half cell's own mass.

The [paired update](../../src/voxel_material/viscosity/interface.rs)
requires `dt × spectral_bound_s_inv ≤ 1`. Either grid can shorten the
attempt. The new attempt starts from the same accepted states. Time
and reports advance together after both projections pass. Cancellation
also discards an in-progress expansion.

The report checks the instantaneous power and the finite update

```text
Σ uᵢ Fᵢ = P − D
K_after − K_before = dt (P − D) + ½ Σ mᵢ (Δuᵢ)²
```

Here F is force on active fluid and P is prescribed power, including
the work of keeping the normal deviations fixed. The stable step
requires `K_after − K_before − dt P ≤ 0` within the arithmetic budget.
One region can gain energy from the other. Each regional report
includes that exchange in prescribed work. The joint report
independently sums physical boundary work and normal constraint work.
Holding offsets fixed can produce nonzero constraint work.
Final pressure projection uses a limited split unless subface
pressure is enabled. The [matched comparisons](voxel-subface-pressure.md#matched-force-histories)
measure the changes in work and force when both options are enabled.
The energy check covers the viscous stage alone.

| `InterfaceViscosity` field | Interpretation |
|---|---|
| `impulse_into_fine_ns` | Signed XYZ viscous impulse delivered to fine fluid, including shared normals |
| `kinetic_before_j`, `kinetic_after_j` | Energy of disjoint active half masses |
| `dissipation_w`, `shear_dissipation_w` | Total loss rate and its contribution from mixed rows across levels |
| `prescribed_work_j`, `normal_trace_work_j` | Total prescribed work and its part from holding fine offsets fixed |
| `work_error_w`, `work_budget_w` | Power identity discrepancy and arithmetic allowance |
| `identity_error_j`, `arithmetic_budget_j` | Energy identity discrepancy and arithmetic allowance |
| `spectral_bound_s_inv` | Upper bound used for the common stable timestep |

## Independent checks

The [planar and corner tests](../../src/voxel_material/step/refinement/viscous_tests.rs)
integrate the two disjoint volumes. The Z-normal case has an exterior
plate moving along X at 0.375 m/s. With viscosity 1/256 Pa·s and
timestep 1/65536 s, the two planes deliver 1.589457194 × 10⁻⁶ N·s to
the child and dissipate 0.0390625 W. The other orientations exercise
a reversed speed and a different aspect ratio. A normal pulse checks
the shared mass separately. Alternating subface deviations give a
positive prescribed work even at zero mean normal speed.

A one-step derivative of a periodic cosine mode has exact decay rate
0.137077839 s⁻¹ in the sampled fluid strip. The measured rates at 16,
32 and 64 parent layers were 0.135709844, 0.136842909 and 0.137026748
s⁻¹. These are spatial checks on a prescribed smooth mode. They do
not establish long-time decay in an evolving wake.
The [vortex and diagonal wave](voxel-viscous-decay.md) extend the
comparison to evolving periodic solutions. The vortex tracks kinetic
energy through transport, shared stress and projection on every step.

The [three-axis test](../../src/voxel_material/step/refinement/viscous_edges.rs)
uses the actual bracket at 24³ with a buffer of two parent cells.
CPU and CUDA gave an interface loss of 8.44251844618 × 10⁻⁵ W under
constant stress. The largest change in a sampled velocity in the
interface layers was below 5 × 10⁻¹⁹ m/s. Rigid rotation dissipated
less than 10⁻³² W there. The [open-boundary tests](../../tests/voxel_open_refinement_contract.rs)
follow a growing block through contact with the inlet and outlet,
rollback and full-domain coverage.

## Coupled inlet initialization

For a partially refined domain with an imposed inlet speed, the
default [initialization](../../src/voxel_material/step/refinement/open.rs)
projects the parent first. The child receives the resulting fluxes,
but the coarse flow around the part has already been set. Errors
in that initial velocity field can persist into the load history.

After enabling two-way shared advection and before advancing either
grid, call `flow.initialize_coupled_inlet(|_| false)?` or add
`--coupled-inlet` to the bracket example. This works with either
viscosity setting. Both grids start from rest except for prescribed
inlet speeds. Each provisional pair projects the parent, closes its
volume rates, supplies the split boundary velocities, projects the
child and [returns the interior predictor](../../src/voxel_material/step/refinement/feedback.rs)
to the parent. A final pair supplies the two initial velocity fields.
The method checks the interface volume rates before publishing either
field. It reuses the two trial states, including after cancellation.

These solves use homogeneous outlet data, no gravity and a unit scale
for the velocity potential. They do not advance time, create pressure
history or add load or flux to the first interval. The first physical
step still applies its own startup iterations. The startup count
(default two) sets the extra pairs in each operation. With zero pairs
or complete fine coverage the initialization call leaves the initial
fields unchanged. The pressure force passes apply only in physical
steps. The method returns the number of extra initialization pairs.
The [tests](../../tests/voxel_open_refinement_contract.rs) check
invariance to the specified outlet pressure and acceleration, reject
calls after the first accepted step and compare CPU and CUDA.

## Matched bracket measurements

All 64³ parent runs used the [same clocks and reference fields](voxel-interface-momentum.md#matched-runs-on-the-bracket)
as the earlier advection study. The periodic case uses 26 incremental
steps to 62.5 ms. The inlet case uses centered transport, 0.1 m/s at
the inlet, 0 Pa at the outlet and twelve 1 ms steps. Force is the
relative L₂ difference in the sequence of total X forces. Shear is the
area-weighted relative L₂ difference in endpoint wall traction vectors
over the whole part. Each comparison uses a uniform 128³ run on the
same clock. These measure differences between numerical methods. The
[resolution study](voxel-bracket-resolution.md) shows how much local
stress can still change on the uniform grid.

### Periodic flow

All runs use shared advection. Local means separate viscous operators.
The growing block starts with two parent cells of padding and expands
at steps 6, 7 and 11. The fixed block has four cells of padding.

| Block | Pressure passes | Force, local | Force, shared | Shear, local | Shear, shared |
|---|---:|---:|---:|---:|---:|
| Growing | 0 | 0.08526% | 0.09749% | 0.05440% | 0.05501% |
| Growing | 2 | 0.06656% | 0.04949% | 0.03312% | 0.03122% |
| Fixed | 0 | 0.06662% | 0.07842% | 0.05055% | 0.04758% |
| Fixed | 2 | 0.06589% | 0.03731% | 0.03898% | 0.02256% |

Adding shared viscosity alone increased both force differences.
With two pressure passes, it reduced the largest absolute force
difference from 0.08858 to 0.05262 mN on the growing block and from
0.08998 to 0.02918 mN on the fixed block. The signed pressure impulse
difference on the growing block moved from −0.03967% to +0.04964%.
A better force history need not give a better pressure impulse.

On the growing grid with two passes, the peak gap between surface
force and reaction inferred from fluid momentum increased from
0.13082 to 0.22399 mN. The uniform grid gave 0.22378 mN. The
time-integrated signed gap changed from −4.6444 to −7.7897 µN·s,
compared with −7.7797 µN·s on the uniform grid. Agreement here
includes the uniform method's own imbalance. The open case lacks
a complete physical opening stress budget for this reaction check.

### Inlet transient

With growth enabled the block expanded at step 2. Compare the four
combinations at two pressure passes before attributing a gain to
either change alone.

| Start | Stress | Force | Pressure impulse change | Viscous impulse change | Shear |
|---|---|---:|---:|---:|---:|
| Parent first | Local | 0.27955% | −0.47966% | +0.37172% | 0.79818% |
| Parent first | Shared | 0.82301% | +1.07288% | +0.37700% | 0.81757% |
| Coupled | Local | 0.93923% | −1.43462% | −0.00162% | 0.02143% |
| Coupled | Shared | 0.11852% | +0.13375% | +0.00364% | 0.00878% |

With both options enabled the largest absolute force difference was
0.11147 mN at expansion. Omitting the two pressure iterations with
both options enabled gave 0.25732% force and 0.00691% shear differences.
All variants passed 0.0012 m³ from inlet to outlet without backflow.
The largest absolute interval volume discrepancy in the nested runs
was below 8 × 10⁻¹⁸ m³. That closure alone says little about traction.

### Inlet buffer and resolution

These fixed blocks use two pressure passes at each step. Each cell
in the four result columns gives **force / shear** differences in
percent from a uniform run at the stated fine resolution. The first
three rows use a buffer of 1/8 of the domain length before rounding
the block out to grid lines. The last row halves the nominal buffer
on the finest grid.

| Uniform | Parent | Padding | Parent first, local | Parent first, shared | Coupled, local | Coupled, shared |
|---|---|---:|---:|---:|---:|---:|
| 32³ | 16³ | 2 | 0.96302 / 1.08932 | 2.03885 / 1.09670 | 0.09473 / 0.04641 | 0.71706 / 0.05173 |
| 64³ | 32³ | 4 | 0.35054 / 0.08383 | 0.00517 / 0.07909 | 0.27982 / 0.00780 | 0.09976 / 0.01187 |
| 128³ | 64³ | 8 | 0.21940 / 0.10111 | 0.12347 / 0.10727 | 0.29500 / 0.00495 | 0.02073 / 0.00326 |
| 128³ | 64³ | 4 | 0.61263 / 0.32116 | 0.37324 / 0.34228 | 0.87186 / 0.02064 | 0.05070 / 0.00569 |

The closest total force history at 64³ hides offsetting component
changes. Pressure impulse increased by 0.03928% while viscous impulse
fell by 0.05791%. The report shows the separate norms and signed
impulse changes to expose this. Neither option wins at every resolution.

**Agreement with a uniform run is only an interface check.** Between
64³ and 128³ the uniform impulse changed by +58.47% and mean inner
shear by +49.11%. The [intermediate 96³ run](voxel-bracket-resolution.md)
also shows sensitivity to wall position. The mean shear changed by
+96.32% from 96³ to 128³. See the [inclined and concave wall tests](voxel-wall-oblique.md)
for a separate measure of the error even with prescribed velocities.

### Work and timestep check

The following rows integrate dissipation as Σ D Δt. The shear column
is the contribution of the mixed rows. Trace work is signed and
included in prescribed work. Each run uses two pressure passes.

| Case | Loss (µJ) | Mixed shear (nJ) | Trace work (nJ) | Other prescribed work (nJ) |
|---|---:|---:|---:|---:|
| Periodic growing | 15.24724 | 36.9693 | −1.4718 | 0 |
| Periodic fixed | 15.24414 | 35.6557 | −1.3910 | 0 |
| Growing inlet, parent first | 38.33843 | 76.0048 | −2.1664 | +0.1154 |
| Growing inlet, coupled | 37.81729 | 73.7024 | −2.1790 | +0.1172 |
| Fixed inlet, coupled, pad 8 | 37.81067 | 13.4657 | −0.2472 | +0.1171 |

The largest power and energy discrepancies across these five runs
were below 6 × 10⁻¹⁶ W and 9 × 10⁻¹⁶ J respectively. The spectral
bound was 403.74161 s⁻¹. The periodic runs kept the uniform schedule
including its 2.47683 ms intervals. Log lines beginning with
`viscosity_step=` give the signed work, separate tolerances, impulse,
energy and bound at each accepted step.

## Reproduce the measurements

Run the following in Bash from the repository root on a CUDA machine.
The examples use GCC 12 for the CUDA host compiler. For the CPU path
build without the CUDA feature and replace `cuda-mg` with `cpu-mg`.
Use a new directory on each run. Each HTML file opens locally.

```bash
set -e
export RHEON_CUDA_HOST_CXX=/usr/bin/g++-12 RAYON_NUM_THREADS=6
cargo build --locked --release --features cuda,parallel --example voxel_wall_refinement
solver=target/release/examples/voxel_wall_refinement
mkdir -p .generated
out=$(mktemp -d .generated/stress.XXXXXXXX)
run_bracket() {
    local name=$1
    shift
    "$solver" cuda-mg "$@" --history-csv="$out/$name.history.csv" \
        --wall-units-csv="$out/$name.csv" >"$out/$name.log"
}
run_bracket periodic 128 uniform --momentum=incremental --steps=16
run_bracket u128 128 uniform --inlet=0.1 --steps=12 --end-time=0.012
inlet=(--inlet=0.1 --end-time=0.012 --schedule="$out/u128.history.csv")
for edge in 32 64
do
    run_bracket "u$edge" "$edge" uniform "${inlet[@]}"
done
for grid in growing fixed inlet pad4 pad8 small32 small64
do
    edge=128
    ref=u128
    flow=("${inlet[@]}")
    variants=(local2 shared2 coupled-local2 coupled-shared2)
    case $grid in
        growing|fixed)
            ref=periodic
            flow=(--momentum=incremental --schedule="$out/periodic.history.csv")
            variants=(local0 shared0 local2 shared2) ;;
        inlet) variants+=(local0 shared0 coupled-shared0) ;;
        small*) edge=${grid#small}; ref=u$edge ;;
    esac
    case $grid in
        growing|inlet) pad=(2 --grow=8,0.0005) ;;
        fixed|pad4) pad=(4) ;;
        *) pad=("$((edge/16))") ;;
    esac
    files=()
    for variant in "${variants[@]}"
    do
        flags=(--two-way --pressure-passes="${variant: -1}")
        case $variant in *shared*) flags+=(--shared-viscosity) ;; esac
        case $variant in coupled*) flags+=(--coupled-inlet) ;; esac
        run_bracket "$grid-$variant" "$((edge/2))" "${pad[@]}" "${flow[@]}" "${flags[@]}"
        files+=("$variant=$out/$grid-$variant.csv")
    done
    python3 tools/compare_bracket_walls.py --edge "$edge" --histories \
        --output "$out/$grid.html" "$out/$ref.csv" "${files[@]}"
done
python3 tools/bracket_resolution.py 32="$out/u32.csv" 64="$out/u64.csv" 128="$out/u128.csv"
echo "$out"
```

In the generated labels, `coupled-` selects the initial velocity
exchange and the final digit counts pressure iterations in each
physical interval. Both startup and refresh use the default two
interior exchanges. For the non-CUDA contracts, run

```bash
cargo test --locked --no-default-features --lib voxel_material::step::refinement
cargo test --locked --no-default-features --test voxel_open_refinement_contract --test voxel_wall_refinement_contract
python3 -B tools/test_compare_bracket_walls.py
```
