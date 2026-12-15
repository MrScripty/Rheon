# Pressure and viscosity on the four fine faces

**For a stationary, single-fluid bracket, try `--subface-pressure` first.**
It reduced the X force history difference from the uniform 128³ solution
in all three short tests. Adding viscous freedom helped in the longer
tests and made the short inlet result worse. If the block can expand to
the inlet and outlet, compare the loads with `--balanced-inlet` as well.

These are experimental Rust and headless options. The defaults and
the single-grid desktop are unchanged. The measured differences below
compare two discretizations of the same model. They cannot establish
physical accuracy of the uniform reference, particularly for
[wall stress](voxel-wall-transient.md).

The [pressure work experiment](voxel-pressure-work.md#pressure-work-at-a-refinement-boundary)
offers `--adjoint-subfaces` in place of `--subface-pressure`. It
tests a fine half-mass pressure update with no reconstructed trace.
At 128³ it reduced the work residual after eight passes but increased
the drag difference. The method described below remains available
with its original flag.

## Selecting the method

Configure a [wall block](voxel-wall-refinement.md#how-the-nested-step-works)
with shared two-way advection. Set a positive number of pressure passes.
Each pass adds a pair of pressure solves on a partial block.

```rust
let mut flow = RefinedCutCells::new(parent, 2, device_limit_bytes)?;
flow.enable_two_way_with_pressure_passes(2, 2, 2);
flow.enable_subface_pressure()?;
flow.enable_viscous_coupling()?;
flow.enable_subface_viscosity()?;
flow.initialize_balanced_inlet(|_| false)?;
flow.enable_adaptive_growth(8, 0.0005)?;
let step = flow.step(dt, |_| false)?;
if let Some(p) = step.subface_pressure {
    println!("raw RMS {} m/s, free RMS {:?} m/s", p.rms_m_s, p.free_rms_m_s);
}
```

- `--subface-pressure` replaces the final limited transverse split
  with the iterated fine normal speeds. It works with local or shared
  viscosity. Each parent rate must still match the four fine rates.
- `--subface-viscosity` needs both `--shared-viscosity` and
  `--subface-pressure`. Omit the corresponding Rust call to hold
  normal speed differences fixed during diffusion.
- `--balanced-inlet` replaces `--coupled-inlet`. Use it only for a
  velocity inlet with subface pressure and positive startup passes.
  Call it before step one. Ordinary coupled initialization clears the
  constraint. Omit both inlet methods for periodic or closed cases.
- Choosing a new two-way configuration resets the options. An
  unsupported combination returns `UnsupportedWallRefinement`.
  Cancellation or failure preserves the last accepted states.
  With full coverage the fine grid advances independently and
  `subface_pressure` is absent. Use the **fine** report for loads.

## Matched force histories

The single-fluid cases use the [bracket setup](voxel-interface-viscosity.md).
A 64³ parent carries one block at 128³ spacing. The growing cases start
with two cells of padding, allow eight and use a 0.0005 m/s threshold.
The fixed case uses four cells. All rows share advection and viscous
stress, with two startup and refresh passes. The inlet uses centered
momentum, 0.1 m/s inflow, 0 Pa outlet, coupled initialization and
twelve 1 ms steps. The periodic runs use incremental pressure for
62.5 ms. Each row uses the reference's accepted times and step sizes.

Force is `100 ‖F − F_ref‖₂ / ‖F_ref‖₂` over accepted intervals, where F
is the sum of pressure and viscous X forces. Shear is the area-weighted
relative vector norm of the endpoint tractions on 25,694 matched wall
patches. Both columns are percentages. The two impulse columns give
signed changes in the time integrals. The last column gives the worst
absolute difference in surface force at any accepted time, in mN.

| Case | Coupling and pressure passes | Force | Shear | Pressure impulse | Viscous impulse | Peak difference |
|---|---|---:|---:|---:|---:|---:|
| Growing inlet | Mean 2 | 0.11852 | 0.00878 | +0.13375 | +0.00364 | 0.11147 |
| | Subface pressure 2 | 0.04729 | 0.00811 | +0.07041 | +0.00312 | 0.02796 |
| | Subface pressure 4 | 0.05142 | 0.00818 | +0.07611 | +0.00314 | 0.03172 |
| | Pressure and viscosity 2 | 0.13054 | 0.00689 | −0.04441 | +0.00283 | 0.14562 |
| | Pressure and viscosity 4 | 0.13145 | 0.00691 | −0.04038 | +0.00285 | 0.14634 |
| | Balanced, pressure 2 | 0.05799 | 0.00991 | +0.08419 | +0.00622 | 0.03598 |
| | Balanced, pressure and viscosity 2 | 0.10203 | 0.00858 | −0.04956 | +0.00581 | 0.11040 |
| Growing periodic, 26 steps | Mean 2 | 0.04949 | 0.03122 | +0.04964 | +0.01201 | 0.05262 |
| | Subface pressure 2 | 0.03801 | 0.02535 | +0.03847 | +0.00951 | 0.03965 |
| | Subface pressure 4 | 0.04477 | 0.02789 | +0.04509 | +0.01154 | 0.04683 |
| Fixed periodic, 26 steps | Mean 2 | 0.03731 | 0.02256 | +0.03843 | +0.00916 | 0.02918 |
| | Subface pressure 2 | 0.03036 | 0.01899 | +0.03135 | +0.00765 | 0.02332 |
| Growing periodic, 40 steps | Mean 2 | 0.04961 | 0.03075 | +0.04937 | +0.01247 | 0.05282 |
| | Subface pressure 2 | 0.03738 | 0.02453 | +0.03753 | +0.00955 | 0.03817 |
| | Pressure and viscosity 2 | 0.03415 | 0.02237 | +0.03441 | +0.00904 | 0.03599 |

The new 40-step reference lets all three methods use the same clock.
Free viscous deviations raised the spectral bound from 403.74 to
638.73 s⁻¹, reducing the maximum viscous step from 2.477 to 1.566 ms.
The three nested runs took 83.85, 85.36 and 87.14 s in table order.
The uniform solve took 109.09 s. These are single Linux x86-64
measurements with an RTX 5090 Laptop GPU, driver 595.84, Core Ultra 9
275HX and release CUDA multigrid. The example timer includes collecting
history. Other jobs were active, so treat these as cost estimates.
Growth occurred on steps 10 and 17 with the mean method and 10 and 16
with subface pressure. The adaptive results include that change.

There is a tradeoff. In the 40-step case the peak internal difference
between surface force and the fluid momentum reaction increased from
0.192 to 0.199 mN. The uniform result itself was 0.192 mN. In the
26-step periodic run, two subface passes raised the worst mean pressure
RMS from 7.41 × 10⁻⁸ to 3.87 × 10⁻⁶ m/s. Four passes reduced it to
2.30 × 10⁻⁷ m/s. More iterations improved the pressure equation while
slightly worsening agreement with the uniform load. The inlet runs
with subface pressure had a maximum step volume imbalance below
7.4 × 10⁻¹⁸ m³. The opening budget excludes pressure and viscous stress.

### Longer transients

These CPU tests use a 16³ parent, fixed padding of two, a uniform 32³
reference and 120 accepted steps. The table gives the same force norm.

| Case | Mean 2 | Subface pressure 2 | Pressure and viscosity 2 |
|---|---:|---:|---:|
| Inlet to 120 ms | 0.77874% | 0.66950% | 0.50135% |
| Periodic to 468.75 ms | 0.26200% | 0.19990% | 0.19636% |

In the periodic run, freeing the viscous deviations reduced the absolute
value of the **signed sum** of normal constraint work from 1.04 × 10⁻⁷
to 2.50 × 10⁻¹⁹ J. Peak absolute pressure work residual still reached
2.09 × 10⁻⁷ J. The peak surface force versus fluid reaction discrepancy
was 3.75 mN. Neither the energy check nor agreement between grids
establishes an engineering load tolerance.

### Growth through the openings

A second CPU comparison at 32³ spacing used twelve 1 ms inlet steps.
The block expanded from 28 × 28 × 24 to the full cube before step two.
ΔP is the change during regridding at constant time. The
[opening analysis](voxel-growth-momentum.md) derives the moment identity
and checks reverse flow and a partially covered pressure outlet.

| Coupling, two passes | ΔPₓ (N·s) | ΔPᵧ (N·s) | Force difference |
|---|---:|---:|---:|
| Subface pressure | +7.366 × 10⁻⁶ | +8.482 × 10⁻⁷ | 0.18211% |
| Balanced, pressure | −1.318 × 10⁻¹⁶ | 0 | 0.19574% |
| Pressure and viscosity | +7.407 × 10⁻⁶ | +8.583 × 10⁻⁷ | 0.08249% |
| Balanced, pressure and viscosity | −1.388 × 10⁻¹⁶ | 0 | 0.11614% |

The two balanced runs had |ΔPz| below 6 × 10⁻²² N·s. Keeping the
smaller block fixed gave 0.62052% with subface pressure and 0.66303%
with balancing. The adjustment influences the flow throughout the run.
Check the transfer in the example log or `transfer_momentum_change_ns`.
Open history CSVs store boundary volumes and forces.

## What the iteration solves

For each tile let A be the coarse face area, H the coarse spacing in
the normal direction and s its outward orientation relative to the
block. The [mean impulse](voxel-interface-momentum.md#pressure-force-and-work)
still advances the shared mean. The child has four equal-area faces.
Subtract their mean speed and write the deviations as w. The predictor
w* comes from the accepted state or, with free viscous modes, the
diffused predictor. Transport applies a common normal increment.

The [pressure update](../../src/voxel_material/step/refinement/pressure/subfaces.rs)
uses pressure differences at matching transverse locations. Let p′f
be the adjacent fine pressure minus the tile mean, and p′o the
variation of exterior coarse pressure reconstructed at ±¼ cell in
each tangent. Use centered slopes with periodic wrapping, and a
one-sided slope at a physical end. Both grids use interval pressure.

```text
target = s Δt (p′f − p′o) / (0.75 ρ H)
r      = target − (w − w*)
p′Γ    = (2 p′f + p′o) / 3
```

Split r into two alternating stripes and a checkerboard on the 2 × 2
tile. Each mode updates w by its component of r times g/(g + m).
For a stripe along tangent t use g = 3(H/Ht)². The checkerboard uses
the sum for both tangents. These factors use the four tangential
connections of the adjacent fine cells. The overlap m is two at a
perpendicular artificial plane and one elsewhere. Reimpose the closed
parent rate and repeat both projections. Existing transport scratch
holds the predictor and iterate. The extra interface work runs on
the host with either CPU or CUDA bulk solves.

With [subface viscosity](../../src/voxel_material/viscosity/interface.rs)
each fine half mass retains its own force deviation. For total normal
force F assign 8F/12 to the coarse half. Distribute its opposite
adjustment equally among the four fine halves. This projects the
accelerations in the mass norm onto equality of the two means. Use
individual half masses in the explicit stability bound. The existing
work, dissipation, finite update and timestep checks still apply.

### Constraint and diagnostics

At a velocity inlet, the [optional constraint](../../src/voxel_material/step/refinement/pressure/moment.rs)
sets the sum of outward rate times transverse displacement from the
parent face centre to zero in each coordinate over the whole artificial
boundary. The corresponding stripe rows C have entries ±s Ht/H after
removing a common volume factor. Apply
`w ← w − W Cᵀ (C W Cᵀ)⁻¹ C w`. The three rows are orthogonal.
Skip absent rows. W is the identity during initialization and uses
the stripe relaxation weights during pressure iteration. The tile
mean and checkerboard are unchanged. The existing interface flux
audit and divergence limits still gate acceptance.

`SubfacePressure` reports the largest absolute r and area-weighted
RMS. With balancing, `moment_correction_max_m_s` gives the largest
correction just before the final projection. `free_rms_m_s` measures
r after removing the component along Cᵀ in the equal-half-mass norm.
This distinguishes a residual that can be reduced from the reaction
required by the constraint. Both norms weight actual face areas.
In the 128³ inlet comparison with both options and balancing, the
largest raw RMS was 7.26 × 10⁻⁵ m/s and the largest free RMS was
5.42 × 10⁻⁷ m/s.

The fine half mass is ρAH/16. The work fields sum the following
per-subface terms with the final w.

| Field | Contribution in joules |
|---|---|
| `applied_work_j` | (ρAH/16) w (w − w*) |
| `residual_work_j` | (ρAH/16) w r |
| `trace_work_j` | s Δt (A/4) p′Γ w |

Their sum recovers the within-tile pressure and velocity covariance.
The step's `pressure_work_residual_j` includes the mean impulse
residual work, residual work on deviations and trace work. A finite
trace can remain even when both impulse equations converge.

### Convergence

The following maxima cover three 1 ms steps at fixed padding two on
the 16³ inlet parent. All residual columns are RMS speeds in m/s.
The first two columns use ordinary coupled initialization and subface
pressure. The last two use balanced initialization with subface
pressure and viscosity.

| Passes | Mean | Subface | Balanced raw | Balanced free |
|---:|---:|---:|---:|---:|
| 1 | 4.16 × 10⁻⁷ | 3.32 × 10⁻⁷ | 3.27 × 10⁻⁶ | 2.95 × 10⁻⁷ |
| 2 | 8.63 × 10⁻⁸ | 7.86 × 10⁻⁸ | 3.26 × 10⁻⁶ | 6.74 × 10⁻⁸ |
| 4 | 4.81 × 10⁻⁹ | 5.35 × 10⁻⁹ | 3.25 × 10⁻⁶ | 4.89 × 10⁻⁹ |
| 8 | 2.65 × 10⁻¹¹ | 6.50 × 10⁻¹¹ | 3.25 × 10⁻⁶ | 6.18 × 10⁻¹¹ |
| 16 | 4.12 × 10⁻¹⁵ | 2.26 × 10⁻¹⁴ | 3.25 × 10⁻⁶ | 2.16 × 10⁻¹⁴ |

At sixteen passes the ordinary case still had 5.72 × 10⁻¹⁰ J peak
trace work. In a separate [stretched-grid test](../../src/voxel_material/step/refinement/pressure_tests/subface.rs)
with 8:1 spacing, one to sixteen passes reduced mean RMS from
8.69 × 10⁻⁶ to 5.50 × 10⁻⁷ and subface RMS from 7.16 × 10⁻⁵ to
3.62 × 10⁻⁶ m/s. A fixed iteration count gives no general guarantee.
The [independent inlet checks](../../tests/voxel_open_refinement_contract/balanced.rs)
reconstruct the moments and free residual from the accepted fields.

## Reproduce the comparisons

Run from the repository root on Linux with GCC 12 and CUDA. For a
CPU-only check, build without the CUDA feature and run just the CPU
groups. The example prints per-step diagnostics and stores the force
history separately from the final wall field. Each HTML report opens
locally. Select a run and an interval to inspect the force components.

```bash
set -e
export RHEON_CUDA_HOST_CXX=/usr/bin/g++-12 RAYON_NUM_THREADS=6
cargo build --locked --release --features cuda,parallel --example voxel_wall_refinement
solver=target/release/examples/voxel_wall_refinement
mkdir -p .generated
out=$(mktemp -d .generated/subfaces.XXXXXXXX)
run_bracket() {
    local name=$1
    shift
    "$solver" "$@" --history-csv="$out/$name.history.csv" \
        --wall-units-csv="$out/$name.csv" >"$out/$name.log"
}
for group in inlet growing fixed periodic40 inlet120 periodic120 openings
do
    edge=128
    backend=cuda-mg
    clock=(--momentum=incremental --steps=16 --end-time=0.0625)
    padding=(2 --grow=8,0.0005)
    variants=(mean2 pressure2 both2)
    case $group in
        inlet|openings) clock=(--inlet=0.1 --steps=12 --end-time=0.012) ;;
        inlet120) clock=(--inlet=0.1 --steps=120 --end-time=0.120) ;;
        periodic120) clock=(--momentum=incremental --steps=120 --end-time=0.46875) ;;
        periodic40) clock=(--momentum=incremental --steps=40 --end-time=0.0625) ;;
    esac
    case $group in
        *120|openings) edge=32; backend=cpu-mg; padding=(2) ;;
    esac
    case $group in
        inlet) variants+=(pressure4 both4 balanced2 balanced-both2) ;;
        growing) variants=(mean2 pressure2 pressure4) ;;
        fixed) padding=(4); variants=(mean2 pressure2) ;;
        openings) variants=(pressure2 both2 balanced2 balanced-both2 fixed2 fixed-balanced2) ;;
    esac
    ref="$group-uniform"
    run_bracket "$ref" "$backend" "$edge" uniform "${clock[@]}"
    files=()
    for mode in "${variants[@]}"
    do
        opts=(--two-way --pressure-passes="${mode: -1}" --shared-viscosity)
        case $mode in mean*) ;; *) opts+=(--subface-pressure) ;; esac
        case $mode in *both*) opts+=(--subface-viscosity) ;; esac
        case $group in
            inlet*|openings)
                case $mode in
                    *balanced*) opts+=(--balanced-inlet) ;;
                    *) opts+=(--coupled-inlet) ;;
                esac ;;
        esac
        case $group-$mode in
            openings-fixed*) ;;
            openings-*) opts+=(--grow=4,0.0005) ;;
        esac
        run_bracket "$group-$mode" "$backend" "$((edge/2))" "${padding[@]}" \
            "${clock[0]}" "${clock[2]}" --schedule="$out/$ref.history.csv" "${opts[@]}"
        files+=("$mode=$out/$group-$mode.csv")
    done
    python3 tools/compare_bracket_walls.py --edge "$edge" --histories \
        --output "$out/$group.html" "$out/$ref.csv" "${files[@]}"
done
echo "$out"
```

For the small convergence study and the separate stretched-grid check
use the following commands after the build.

```bash
solver=target/release/examples/voxel_wall_refinement
for n in 1 2 4 8 16
do
    flags=(--two-way --shared-viscosity --subface-pressure --pressure-passes="$n"
           --inlet=0.1 --steps=3 --end-time=0.003)
    "$solver" cpu-mg 16 2 "${flags[@]}" --coupled-inlet
    "$solver" cpu-mg 16 2 "${flags[@]}" --balanced-inlet --subface-viscosity
done
cargo test --locked --release --lib joint_pressure_converges_on_stretched_cells -- --ignored --nocapture
```
