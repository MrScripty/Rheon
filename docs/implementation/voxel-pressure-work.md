# Pressure work, voxel density and force on a bracket

**Keep the standard single-grid pressure update.** It preserved still
fluid under a uniform body force in this test. An alternative that
cancels the pressure-work mismatch caused local currents near cut walls.
At a 2∶1 grid boundary the analogous method reduced the work residual
with enough iterations, but usually increased the drag difference from
a uniform reference. Both alternatives are experimental.
The [follow-up study](voxel-hydrostatic-pressure.md) separates a
known gravity field from the remaining pressure gradient. It tests
rest, forced flow and load changes in a transient inlet calculation.

## Compare the same wall alignment

The [bracket](../../examples/scenes/cut-bracket.obj) sits in a sealed
one-metre cube of fluid. We know the exact force on the solid for a
linear pressure field. The table separates two ways of computing that
force. Surface integration extrapolates the computed pressures to wall
fragments. The reaction follows from the pressure impulse on the fluid.
Errors are lengths of three-component force differences.

In all 24 pairs with the same fractional wall alignment, increasing
density reduced the standard reaction error and the sum of absolute
local pressure-work defects. At fixed physical position the result can
reverse over a smaller change in density. For example, the reaction
error increases from 96 to 128 voxels/m while the work mismatch decreases.

| Centred grid | Standard reaction error (mN) | Absolute work defect in flow (nW) | Signed defect (nW) | Alternative RMS drift at rest (µm/s) | Peak drift (mm/s) |
|---:|---:|---:|---:|---:|---:|
| 16³ | 4.8275 | 4900.2 | −497.54 | 94.65 | 2.209 |
| 32³ | 6.8018 | 924.83 | −40.23 | 27.56 | 1.393 |
| 64³ | 2.1558 | 210.38 | −9.095 | 30.84 | 2.978 |
| 96³ | 1.4247 | 72.99 | −2.218 | 22.18 | 3.003 |
| 100³ | 3.2505 | 0 | 0 | < 0.000001 | < 0.000001 |
| 128³ | 1.7477 | 31.81 | −0.356 | 10.15 | 2.677 |
| 164³ | 0.8907 | 30.14 | −0.549 | 12.00 | 2.978 |
| 192³ | 0.6896 | 24.21 | −0.366 | 8.53 | 2.127 |
| 228³ | 0.9893 | 9.90 | −0.063 | 5.68 | 2.677 |
| 256³ | 0.8434 | 12.33 | −0.073 | 3.53 | 1.455 |

The six starting densities are 16, 32, 64, 96, 128 and 156 voxels/m.
Pair each with a grid 100 voxels/m finer. All coordinates of the original
walls are integer centimetres, so every plane has the same fractional
position in the two grids. Repeat at X shifts of −¼, 0, ¼ and ½ cell.
Only zero shift fixes the exact physical position as spacing changes.
Each run builds a stationary mesh. The centred 192³ case and its three
translations, and the centred 100³ case, provide additional controls.
At 100³ all faces align with grid planes. The two projections agree
there. Blocked velocity samples still affect the force.

The alternative's RMS drift also fell in every matched pair. The peak
fell in only seven pairs and changed by less than 0.5% in all 24.
For example, at 64 and 164 voxels/m the
peak is about 2.98 mm/s even as the RMS falls by more than half.
Check both a spatial norm and a local maximum when the flow near the
surface matters.

## What is being tested

Let h be the spacing normal to an interior face, A its open area and
V the mean of the two adjacent wet volumes. The simulator assigns the
velocity mass M = ρV. Write Δp = p_right − p_left. The standard
pressure force on this velocity is −B Δp with B = V/h. Summing cell
pressure times net outward volume flow uses −A Δp on the same face.
The difference is measurable with any admissible test velocity u.

```text
P_free = Σ (−B Δp) u
P_div  = Σ p_cell Σ outward volume rates
P_end  = −Σ p_end A u_out
P_free = P_div + P_end + Σ (A − B) Δp u
```

Use the reservoir pressure at a pressure end or the cell pressure at a
prescribed velocity. Seams count once. In each direction count the wet
halves at blocked internal faces separately from those at prescribed
outer faces. Adding these two volumes to the free velocity volume must
recover the total wet volume. In the sealed cube, the integrated reaction
on the body for an affine pressure with gradient g is

```text
F_exact,d   = −g_d V_solid
F_applied,d = −g_d (V_solid + V_blocked,d)
```

The [pressure balance derivation](voxel-pressure-balance.md#why-the-sum-differs-from-surface-pressure)
explains why the extra term comes from constrained fluid. It cannot
safely be subtracted from a general unknown load. In particular, correcting
the force display would leave the velocity update unchanged.

The [alternative projection](../../src/voxel_material/pressure/metric.rs)
uses the transpose of the integrated divergence in the velocity mass
inner product. Its force is −A Δp, its acceleration is −A Δp/M and
its symmetric pressure coefficient is A²/M. The usual matrix builder
receives M/(Ah) in the face density scratch. Material properties stay
unchanged. The solver keeps its convergence, cancellation and final
divergence checks on CPU and CUDA. The projection returns a borrowed
candidate and cannot change a simulation step. The two work reports
require stationary single-grid cut geometry with one pure fluid.

```rust
let p = projected.pressure();
let u = [Axis::X, Axis::Y, Axis::Z].map(|axis| projected.velocity(axis));
let report = state.cut_pressure_work_for(p, u)?;
let watts = report.defect_power_w.iter().sum::<f64>();
```

Use `cut_mass_adjoint_work_for` with a projection from
`MaterialProjectionWorkspace::project_cut_mass_adjoint`. The
[work report](../../src/voxel_material/pressure_work.rs) sums the
cell fluxes independently from the pressure jumps. A further check
uses the velocities before and after projection, u* and u, with the
power evaluated at the final velocity.

```text
K(u) − K(u*) + ½ Σ M (u − u*)² = Δt P_free(u)
```

This identity uses a single projection. It does not account for the
work of transport, viscosity or a moving body over a full timestep.

## Analytical forcing and controls

The solid volume is 0.08778 m³. Use ρ = 2 kg/m³, Δt = 0.01 s and
g = (1.1, −0.43, 0.61) Pa/m. Compare pressure at the Cartesian cell
centres after removing the wet-volume mean of the error. Velocity RMS
uses all free component samples weighted by V. The peak is the largest
absolute component error. The solver uses a relative pressure residual
of 10⁻¹¹, absolute residual of 10⁻¹³ and divergence limit of 10⁻⁷ s⁻¹.

1. **Rest.** Set each free predictor component to Δt g_d/ρ. The target
   pressure is g·x up to a constant and the target velocity is zero.
2. **Accelerating flow.** Add Δt (∂ψ/∂y, −∂ψ/∂x, 0) to that predictor.
   This added velocity is the target. The [face integrals](../../examples/support/pressure_flow.rs)
   use ψ = 3000 f(x) f(y) for the centred part, with
   f(q) = q(q − 0.21)(q − 0.42)(q − 0.79)(q − 1).
   Translate just the three interior X roots along with the bracket.
   ψ is constant on the vertical walls, and the flow has zero Z
   component. Integrating over the wet apertures makes every cell flux
   close, including thin gaps. A separate Gauss rule tests the integrals.
3. **Matched control.** Scale only the uniform component in the second
   predictor by Ah/V. The alternative should then recover the same
   analytical pressure and velocity. This is a different forcing. It
   tests the implementation and cannot demonstrate physical equilibrium.

Both projections use identical input arrays in the first two cases.
The matched control and the standard projection recovered the pressure,
velocity and linearly reconstructed force within 10⁻¹¹ in Pa, m/s and N
respectively. The pressure-work mismatch in the alternative vanishes by
construction. The independent kinetic energy check and recovery under
matched forcing are important for interpreting this result.

The 53 CUDA placements give 265 projections. An additional 105 CPU
multigrid projections cover 16, 32, 64, 96, 100 and 128 voxels/m at
the same shifts. The maximum CPU versus CUDA difference in the
reaction error norm was below 10⁻¹³ N. These checks isolate a pressure
operator on a manufactured field. They supply no tolerance for a
transient turbulent load.

## Reproduce a single-grid comparison

On a CPU-only host omit the CUDA feature and use `cpu-mg`. The example
accepts 16–256 voxels/m and an X translation of at most one voxel.
The largest tests need a 64-bit host and substantial memory for the
state, two sets of velocity fields, geometry and projection workspace.

```bash
set -e
export RHEON_CUDA_HOST_CXX=/usr/bin/g++-12
cargo build --locked --release --features cuda,parallel --example voxel_pressure_work
solver=target/release/examples/voxel_pressure_work
mkdir -p .generated
out=$(mktemp -d .generated/pressure.XXXXXXXX)
for n in 16 32 64 96 100 116 128 132 156 164 192 196 228 256
do
    for x in 0 -0.25 0.25 0.5
    do
        if [[ $n == 100 && $x != 0 ]]; then continue; fi
        "$solver" cuda-mg "$n" "$x" > "$out/cuda-mg-$n-$x.csv"
        case "$n" in
            16|32|64|96|100|128)
                "$solver" cpu-mg "$n" "$x" > "$out/cpu-mg-$n-$x.csv" ;;
        esac
    done
done
python3 -B tools/pressure_work.py "$out"/*-mg-*.csv > "$out/summary.csv"
```

The [checker](../../tools/pressure_work.py) requires one complete CSV
per placement and backend. It verifies volume, end force, flux force,
blocked-volume reaction, work and energy in each direction before
reporting totals. The files preserve signed XYZ quantities, including
the power terms that cancel in a closed domain.

## Pressure work at a refinement boundary

The second experiment keeps the standard cut-cell gradient. Only the
four fine velocities on an artificial coarse/fine boundary change.
The [existing pressure transfer](voxel-subface-pressure.md) resolves
a mean and three deviations. Let w be one normal velocity minus the
tile mean, w* the same quantity before projection, H the parent spacing
normal to the tile, A the parent face area and s the outward fine-grid
normal sign. Write p′ for pressure relative to a tile mean. The exterior
cell sees only the total rate through the tile. With one coarse and
four fine half masses, each fine deviation carries ρAH/16.

| Method | Target change in w | Pressure variation used for trace work |
|---|---|---|
| Reconstructed | s Δt (p′fine − p′outer) / (0.75 ρH) | (2 p′fine + p′outer)/3 |
| Mass adjoint | s Δt (A/4) p′fine / (ρAH/16) | 0 |

The first row interpolates the exterior pressure at the matching
transverse position. In the second row the contribution from the
exterior mean vanishes when paired with deviations. This delivers
the full pressure and velocity covariance to the fine half masses
at convergence. The mean equation stays the same. The ratio of
normal to tangential length in the stripe relaxation now gives
(H/Ht)² in place of 3(H/Ht)². The [balanced inlet constraint](voxel-subface-pressure.md#constraint-and-diagnostics)
uses the same changed weights in its pressure updates.

Zero trace work does **not** imply zero work residual. The solver
independently integrates the mean impulse residual and the pressure
covariance, then subtracts the deviation impulse actually delivered.
The [interface tests](../../tests/voxel_open_refinement_contract/adjoint.rs)
reconstruct those quantities from accepted fields and a zero-pass
control. They check relaxation along tangential links, including
shared links at edges. These are contributions at an internal
boundary. The rest of the flow retains the single-grid discrepancies
described above.

### Matched inlet runs

Use the stationary single-fluid [inlet setup](voxel-interface-viscosity.md)
with centred transport, a 0.1 m/s inlet, 0 Pa outlet and ordinary
cut-wall viscosity. The fixed block has two, four or eight parent cells
of padding on a 16³, 32³ or 64³ parent. Both options use shared
advection and viscosity with two startup and refresh passes. Normal
viscous deviations stay fixed. Match three 1 ms intervals to a uniform
grid at the fine spacing. Each row below uses eight pressure passes
and CUDA multigrid.

Work is the largest absolute interface work residual in one step.
Drag is the relative Euclidean difference of the pressure plus viscous
X force history from the corresponding uniform run, in percent. Reaction
uses the same norm on the force inferred from fluid momentum. Here the
reference is another numerical solution at the same spacing.

| Fine grid | Inlet | Work, reconstructed (pJ) | Work, adjoint (pJ) | Drag, reconstructed | Drag, adjoint | Reaction, reconstructed | Reaction, adjoint |
|---|---|---:|---:|---:|---:|---:|---:|
| 32³ | Coupled | 571.84 | 62.85 | 0.6181 | 0.7760 | 0.5899 | 0.7254 |
| 64³ | Coupled | 269.73 | 27.20 | 0.0889 | 0.4901 | 0.0897 | 0.4926 |
| 128³ | Coupled | 144.10 | 14.40 | 0.0177 | 0.2683 | 0.0174 | 0.2627 |
| 32³ | Balanced | 497.1 | 6.47 | 0.6596 | 0.1846 | 0.6297 | 0.1718 |
| 64³ | Balanced | 227.9 | 2.50 | 0.0978 | 0.2192 | 0.0987 | 0.2209 |
| 128³ | Balanced | 119.06 | 1.52 | 0.0204 | 0.1274 | 0.0201 | 0.1249 |

The uniform mean drag itself changes from 10.42 to 20.83 to 34.41 mN.
The small nested difference at 128³ says little about the resolution
needed to predict the actual force. In particular, a method choice
based on balanced 32³ alone would give the wrong ranking at both
higher densities.

The peak volume imbalance across all 56 nested runs was below
7.6 × 10⁻¹⁸ m³ per step. The largest absolute closure error in the
[composite momentum budget](voxel-composite-momentum.md) was below
2.3 × 10⁻¹⁷ N·s. The momentum budget includes a measured difference
between the surface force and the fluid reaction. These small closure
values check accounting. They do not estimate the error in drag.
The ten paired CPU and CUDA 32³ runs agreed in mean drag and mean
reaction to within 10⁻¹³ N and in peak residual work within 10⁻¹⁸ J.

### Convergence and limits

With two passes and a 128³ fine grid the ordinary coupled inlet gave
259 pJ for the reconstructed pressure and **7201 pJ** for the
alternative. The ranking reverses with eight passes. On a 32³ fine
grid the alternative dropped from 8774 pJ at two passes to 62.85 pJ
at eight and 0.45 pJ at sixteen. The reconstructed method approached
572 pJ as its impulse residuals vanished. The pressure variation
at the interface accounts for this limit.

Halving the time step on the 64³ coupled run approximately halves
the peak work per step. Over the same 3 ms, the sum of absolute
residuals changes only from 807.7 to 806.6 pJ for the reconstructed
method and 80.6 to 80.4 pJ for the alternative. The respective drag
differences change from 0.08894% to 0.08909% and from 0.49013% to
0.48974%. Compare a common physical interval when studying time steps.

For balanced runs, inspect both the raw residual and the residual
after the moment constraint reaction is removed. For example, at
128³ with eight passes the mass-adjoint method had a worst raw
RMS of 3.14 × 10⁻⁵ m/s and a free RMS of 3.80 × 10⁻⁸ m/s.
The [stretched-cell and hydrostatic tests](../../src/voxel_material/step/refinement/pressure_tests/subface.rs)
exercise the same method with a separate geometry.
With 8∶1 cell stretching the alternative's deviation RMS fell from
3.67 × 10⁻⁴ to 3.13 × 10⁻⁵ m/s in going from one to sixteen passes,
and to 5.53 × 10⁻⁶ m/s at 32 passes. The reconstructed update reached
3.62 × 10⁻⁶ m/s at sixteen passes. A lower work residual can require
many more pressure solves on stretched cells.

In a sealed hydrostatic test with gravity (1, −0.5, 0.25) m/s² the
mass-adjoint option produced **2.34 mm/s** peak interface speed
after one 1/512 s interval and eight pressure passes. The ordinary
two-pass reconstruction held every speed below 10⁻¹⁰ m/s. The
constant exterior mean cannot cancel pressure variation along a
tile in hydrostatic equilibrium. This is why the mass-adjoint
option remains an experiment.

### Run the boundary experiment

Call `RefinedCutCells::enable_mass_adjoint_subface_pressure()` after
`enable_two_way_with_pressure_passes` with shared advection and a
positive pass count. Calling `enable_subface_pressure()` restores
the slope reconstruction. A new two-way configuration resets the
choice. The CLI accepts one of the two flags. Neither method is
enabled by default.

```bash
set -e
export RHEON_CUDA_HOST_CXX=/usr/bin/g++-12 RAYON_NUM_THREADS=3
cargo build --locked --release --features cuda,parallel --example voxel_wall_refinement
solver=target/release/examples/voxel_wall_refinement
mkdir -p .generated
out=$(mktemp -d .generated/transfer.XXXXXXXX)
bracket_run() {
    local name=$1
    shift
    "$solver" cuda-mg "$@" --inlet=0.1 --end-time=0.003 \
        --history-csv="$out/$name.history.csv" \
        --budget-csv="$out/$name.budget.csv" > "$out/$name.log"
}
for n in 32 64 128
do
    bracket_run "$n" "$n" uniform --steps=3
    cases=()
    for inlet in coupled balanced
    do
        for mode in subface-pressure adjoint-subfaces
        do
            label=$n-$inlet-$mode
            bracket_run "$label" "$((n/2))" "$((n/16))" --two-way --shared-viscosity \
                --pressure-passes=8 --"$mode" --"$inlet"-inlet --schedule="$out/$n.history.csv"
            cases+=("$label=$out/$label.budget.csv")
        done
    done
    python3 -B tools/bracket_composite.py --reference "$n=$out/$n.budget.csv" \
        --split-s 0.001 "${cases[@]}"
done
cargo test --locked --release --features cuda,parallel --lib \
    pressure_tests::subface -- --include-ignored --nocapture --test-threads=1
```

Use two passes to check iteration sensitivity, or six steps over the
same 3 ms for the time refinement at 32³ and 64³. On 32³ the CPU study
also used 1, 4 and 16 passes with the coupled inlet. Use a fresh
directory for each clock. The normal solver, desktop configuration,
recordings and replay formats are unchanged.
