# Momentum and pressure at a grid interface

Use `--two-way` on a partial [wall grid](voxel-wall-refinement.md)
to exchange advective momentum. Add `--pressure-passes=2` to iterate
the mean pressure force on each group of four fine faces. Each extra
pass costs a global and a fine projection plus volume flux closure on
**every partial step**. Measure the gain on your case. Zero extra passes
is the default. The Rust API and examples support this experiment.
The desktop runs a single grid. This comparison uses separate viscous
operators. See [shared viscous stress and inlet initialization](voxel-interface-viscosity.md)
for the effect of changing those settings. The [subface study](voxel-subface-pressure.md)
also iterates differences between individual fine velocities.

## Matched runs on the bracket

The periodic case used incremental pressure and the same 26 accepted
intervals as the [matched timestep study](voxel-wall-refinement.md#matched-timestep-study).
The inlet case used centered transport with a 0.1 m/s inlet, a 0 Pa
pressure outlet and twelve 1 ms intervals. Each comparison uses its own
uniform 128³ history. Every nested run has a 64³ parent with one block
at twice the resolution on each axis. The fixed block has four parent
cells of padding. The growing block starts at two and can reach eight.

The force column compares the entire X force history using
`100 ‖F − F_uniform‖₂ / ‖F_uniform‖₂`. The shear column compares the
endpoint traction vectors over the whole body in the area-weighted
relative L₂ norm. The last column is the largest absolute difference
between the X surface force and the reaction inferred from the fluid
momentum. The open run lacks a complete physical opening stress budget,
so that comparison is omitted. The periodic uniform run itself has a
0.224 mN gap.

| Case | Two-way transport | Force | Shear | Peak gap (mN) |
|---|---|---:|---:|---:|
| Growing | Independent | 0.11033% | 0.05093% | 0.28367 |
| Growing | Shared | 0.08526% | 0.05440% | 0.19254 |
| Growing | Shared + two pressure passes | 0.06656% | 0.03312% | 0.13082 |
| Fixed | Independent | 0.08798% | 0.04835% | 0.19268 |
| Fixed | Shared | 0.06662% | 0.05055% | 0.14668 |
| Fixed | Shared + two pressure passes | 0.06589% | 0.03898% | 0.12964 |
| Inlet | Independent | 0.48659% | 0.79272% | — |
| Inlet | Shared | 0.48681% | 0.79188% | — |
| Inlet | Shared + two pressure passes | 0.27955% | 0.79818% | — |

The growing periodic runs expanded at steps 6, 7 and 11 to a final
92 × 92 × 76 child. The inlet runs expanded to that size at step 2.
They passed 0.0012 m³ with zero backflow over 12 ms. The maximum absolute
step imbalance was below 8 × 10⁻¹⁸ m³. With two extra passes the inlet
force history improved while the endpoint wall field changed slightly
further from the reference. In the fixed periodic run the X pressure
impulse difference also changed from −0.00838% to −0.04489% when adding
these passes. A better force history can coexist with a worse impulse.

The next table gives the worst per-step RMS velocity residual, the
magnitude of the largest signed X impulse residual per interval, and
the largest absolute work residual over the run. Each row compares
shared advection with zero and two pressure passes, respectively.

| Case | RMS (m/s) | X impulse (N·s) | Work (J) |
|---|---:|---:|---:|
| Growing | 7.82 × 10⁻⁵ → 7.53 × 10⁻⁸ | 7.39 × 10⁻⁷ → 2.24 × 10⁻¹⁰ | 1.02 × 10⁻⁸ → 1.87 × 10⁻⁹ |
| Fixed | 4.64 × 10⁻⁵ → 2.18 × 10⁻⁸ | 5.61 × 10⁻⁷ → 1.87 × 10⁻¹¹ | 1.02 × 10⁻⁸ → 1.87 × 10⁻⁹ |
| Inlet | 5.41 × 10⁻⁵ → 1.06 × 10⁻⁷ | 7.09 × 10⁻⁷ → 4.11 × 10⁻¹⁰ | 4.68 × 10⁻⁸ → 9.52 × 10⁻¹⁰ |

On the RTX 5090 Laptop GPU the growing periodic step loop took 57 s
with shared advection and 96 s with two added pressure passes. The
fixed runs took 49 s and 77 s, and the inlet runs took 20 s and 37 s.
These single observations include
history collection and concurrent workloads. They illustrate cost.
Use repeated trials under controlled load to compare performance.

These are numerical comparisons for short transients. They give no
physical acceptance bound for drag, peak stress or a developed wake.
In particular, the [uniform wall stress](voxel-bracket-resolution.md)
is still sensitive to grid alignment. The [cubic diagnostic](voxel-wall-alignment.md)
also changes substantially with resolution.

## How the momentum transfer works

The [paired stages](../../src/voxel_material/transport/stages.rs)
use the same transport method and clock on both grids. Both finish a
stage before the [interface update](../../src/voxel_material/transport/reflux.rs)
reads the stage sources and corrects the destinations. The next stage
sees the corrected velocities. This applies to donor cell, limited RK2
and both SSPRK3 pressure options. The multiplier for a new impulse is
1 for the first stage, 1/2 for the second RK2 stage, and 1/4 and 2/3
for the second and third SSPRK3 stages. The bulk kernels can run on
CUDA. Pairing runs on the host.

For a parent face of area A and normal spacing H, four fine faces
cover the same area. The following formulas require full fluid in the
buffer and a single phase of density ρ.

- A tangential velocity lives at an endpoint of a mass flux tile.
  Split each fine mass rate equally between its two endpoints. Pair
  each half with the corresponding endpoint on the exterior parent
  cell. Subtract the old fluxes and exchange one common impulse per
  half. Use the upstream speed for donor and limited transport at the
  interface and the arithmetic mean for centered transport. Keep the
  sign of each half rate, including in counterflow. The Courant test
  sums positive outflows before cancellation.
- A normal velocity belongs to a coarse half-cell and four fine
  half-cells. Their combined mass is `M = 3ρAH/4`. Replace the coarse
  advection acceleration using the exterior coarse fluxes, the four
  interior fine fluxes and the lateral half fluxes along the tile
  perimeter. Interior fine contributions cancel. At edges an endpoint
  can belong to the shared normal of a second plane. Count that
  impulse there once. Leave any exterior coarse half in place.
- Each fine normal keeps its deviation from the parent mean within
  the transport stages. In incremental mode the propagated velocity
  change includes the old pressure gradient. Apply the corresponding
  gravity to prescribed fine subfaces before evaluating fine strain.
  Otherwise a hydrostatic head creates a spurious viscous load.
  Final projection uses the [limited split of the closed rates](voxel-wall-refinement.md#how-the-nested-step-works)
  unless subface pressure is enabled.

The [transport tests](../../src/voxel_material/step/refinement/reflux_tests.rs)
integrate the fluid momentum once over the exterior parent and the
whole child. A 0.125 m² strip carries fluid at 0.25 m/s for 1/128 s
at 3.25 kg/m³. An incoming 0.5 m/s transverse pulse must transfer
0.000396728515625 N·s. An outgoing 1 m/s pulse transfers twice that.
Independent advection missed 0.000396728515625 N·s in both tests.
The shared transfers agree within 10⁻¹⁴ N·s on both planes. Two
counterflowing streams with zero mean volume rate still transfer
0.0001983642578125 N·s. Additional cases exercise three-component
circulation at two corners, constant states, cancellation and CUDA.
These checks isolate advection from pressure and wall stress.

## Pressure force and work

In Rust, use `enable_two_way_with_pressure_passes(startup, refresh, pressure)`.
The first two counts control [covered predictor restriction](voxel-wall-refinement.md#pressure-and-velocity-transfer).
The last count controls additional pressure exchanges after that
restriction. Each pass holds the interior predictors fixed. It projects
the parent, supplies closed normal rates to the child and projects the
child. Both incremental solves restore the interval pressure before
computing the [pressure correction](../../src/voxel_material/step/refinement/pressure.rs).
The final pair of projections supplies accepted fields and loads.
An unsuccessful attempt leaves the accepted solution intact.

Write pᵢ and pₒ for the covered and exterior parent pressures and p̄
for the mean of the four immediately adjacent fine pressures. Use
s = +1 on the high side of the block and −1 on the low side. The parent
projection supplies `s Δt (pᵢ − pₒ)/(ρ H)` in the positive axis direction.
The shared mass calls for `s Δt A (p̄ + λ − pₒ)/M`. Their difference is

```text
δ = s Δt (p̄ − 0.75 pᵢ − 0.25 pₒ + λ) / (0.75 ρ H)
```

With a pressure opening on the child, both grids use the physical
reference and λ is zero. Otherwise choose one λ so that the mean of
the bracketed pressure difference weighted by A/H vanishes over all
planes. A linear hydrostatic pressure then needs no correction. Each
pass adds 0.75 times the remaining difference to the parent interface
predictor. This uses the parent conductance. The represented cumulative
change c starts at zero on each attempt and reuses the mass rate
workspace after transport. The update adds no grid-sized arrays.

On partial two-way steps the report includes the following measurements
even with zero correction passes. Other steps have zero pressure passes
and absent residuals.

| Field | Meaning |
|---|---|
| `pressure_passes` | Additional projection pairs in the accepted attempt |
| `pressure_residual_max_m_s` | Maximum absolute value of r = δ − c |
| `pressure_residual_rms_m_s` | Square root of Σ A r² / Σ A |
| `pressure_impulse_residual_ns` | Signed sum of M r along each axis |
| `pressure_work_residual_j` | Adjacent pressure work less the work of the applied mean impulse, using final fine normal speeds |

For speeds uₖ on a tile with mean ū and adjacent pressures pₖ, the
last diagnostic sums
`M r ū + s Δt (A/4) Σ (pₖ − p̄)(uₖ − ū)`.
With `--subface-pressure`, subtract the [applied deviation work](voxel-subface-pressure.md#constraint-and-diagnostics)
as well. The covariance term can survive even when the mean impulse is exact.
This endpoint work measures one interface contribution. It leaves
time integration, viscous work and cut-wall pressure reconstruction
to separate checks. Signed sums can also hide cancellation.

The [pressure tests](../../src/voxel_material/step/refinement/pressure_tests.rs)
reconstruct impulse and pressure work from accepted velocities and
individual pressure samples. They cover anisotropic grids, sealed
hydrostatics, an anchored channel, periodic flow, incremental history,
cancellation, full coverage and CUDA. On the first forced step, two
passes reduced the RMS residual from 2.045 × 10⁻⁶ to 1.407 × 10⁻⁸ m/s
on the periodic fixture and from 3.082 × 10⁻⁶ to 3.775 × 10⁻⁸ m/s on
the channel. No tolerance is enforced on these new diagnostics.
Both grids still enforce their ordinary projection and volume checks.

## Reproduce the comparison

Use the [CUDA prerequisites](voxel-128.md) and run from the repository
root. The control `--independent-advection` reproduces the prior
two-way method, also available as
`enable_two_way_with_independent_advection(startup, refresh)`.
It excludes `--pressure-passes`. A one-way run remains the default
when `--two-way` is absent.

```bash
set -e
cargo build --locked --release --features cuda,parallel --example voxel_wall_refinement
export RAYON_NUM_THREADS=6
mkdir -p .generated
out=$(mktemp -d .generated/interface.XXXXXXXX)
solver=target/release/examples/voxel_wall_refinement
run_bracket() {
    name=$1
    shift
    "$solver" cuda-mg "$@" --history-csv="$out/$name.history.csv" \
        --wall-units-csv="$out/$name.csv" >"$out/$name.log"
}
run_bracket reference 128 uniform --momentum=incremental --steps=16
run_bracket inlet128 128 uniform --inlet=0.1 --steps=12 --end-time=0.012
for variant in independent shared corrected
do
    case $variant in
        independent) mode=--independent-advection ;;
        shared) mode=--pressure-passes=0 ;;
        corrected) mode=--pressure-passes=2 ;;
    esac
    for grid in fixed growing
    do
        if [ "$grid" = fixed ]
        then
            buffer=(4)
        else
            buffer=(2 --grow=8,0.0005)
        fi
        run_bracket "$grid-$variant" 64 "${buffer[@]}" --two-way "$mode" \
            --momentum=incremental --schedule="$out/reference.history.csv"
    done
    run_bracket "inlet-$variant" 64 2 --grow=8,0.0005 --two-way "$mode" \
        --inlet=0.1 --end-time=0.012 --schedule="$out/inlet128.history.csv"
done
for grid in fixed growing inlet
do
    ref=reference
    if [ "$grid" = inlet ]
    then
        ref=inlet128
    fi
    python3 tools/compare_bracket_walls.py --edge 128 --histories \
        --output "$out/$grid.html" "$out/$ref.csv" \
        "Independent=$out/$grid-independent.csv" "Shared=$out/$grid-shared.csv" \
        "Corrected=$out/$grid-corrected.csv"
done
echo "$out"
```

For the CPU-only tests use
`cargo test --locked --release --no-default-features --lib voxel_material::step::refinement`.
For all refinement tests including CUDA use
`cargo test --locked --release --features cuda,parallel --lib voxel_material::step::refinement -- --include-ignored --test-threads=1`.
