# Tangential pressure transfer at a 2∶1 refinement boundary

**Keep the new method experimental.** It reproduces a linear transverse
pressure variation and sends the corresponding flux moments back to the
coarse grid. In the short 128³ bracket test it improves velocity
agreement with a uniform reference. The original pressure reconstruction
still gives a closer drag history. The work residual depends strongly on
which velocities carry kinetic energy.

## Two velocity descriptions

A coarse tile of area A normal to direction d faces four fine cells,
each with opening A/4. Use sign s = +1 at the high boundary of the
fine block and −1 at the low boundary. The shared mean normal velocity
retains the [previous pressure correction](voxel-subface-pressure.md).
Let w be the four deviations from this mean, p′ the analogous fine
pressure deviations, H the coarse spacings and ρ the fluid density.

Let S map exterior coarse pressures to the four zero-mean pressure
increments on the tile. For each tangential direction t and subface k
the contribution is σₖ c (p₊ − p₋). Here σₖ is the sign of the
quarter-cell offset. Use c = 1/8 for a centred difference and 1/4 for
a one-sided difference. Opposite periodic cells supply both neighbours.
The [earlier slope method](voxel-subface-pressure.md) uses the same
pressure interpolation over a distance of 3H_d/4.

The new update instead uses the fine half mass m = ρ A H_d/16. Its
target change in w is

```text
Δw = 4 s Δt (p′ − S p) / (ρ H_d).
```

For each coarse tangential link spanned by the pressure difference,
add a velocity contribution from the corresponding fine stripe

```text
(T w)_t = s (H_t / H_d) c Σₖ σₖ wₖ / 4.
```

The coefficient follows from the ratio of subface and tangential areas.
Each contribution transfers equal and opposite flux to two coarse cells.
A constant speed or a checkerboard on the four faces gives zero. The
coarse links lie outside the refined volume. A wrapped link carries
one impulse, and both seam samples receive the same velocity.

For any coarse pressure p and fine velocities w, the work pairing is

```text
Σ links  Δt A_t (p_right − p_left) (T w)_t
  = Σ tiles  s Δt (A/4) Σₖ (S p)ₖ wₖ.
```

The tests compare the two sides on arbitrary data and on individual
pressure basis vectors. The solver computes the left side independently
on coarse links. The fine right side is the trace work in the subface
report. This identity alone says nothing about the energy of the
stored flow.

### What the projection changes

Write U for a stored tangential coarse face velocity and v = U − T w.
Each iteration rebuilds the coarse predictor from its original value
plus T(w − w_start). The ordinary pressure projection enforces continuity
on U. The pressure impulse on v is the ordinary coarse pressure difference.
The transpose therefore pairs fine and coarse pressure impulses in the
kinetic energy based on v and w. Reapplying the full T w every step
would double count the previously represented variation.

The projection uses the same moment constraint as the fine iterate
when the balanced inlet is active. For stripe relaxation the local
response bound includes 1/2 in addition to the existing fine link
overlap. The absolute interpolation weights from a stripe sum to 1/4
and the total at a shared link is at most 1/2. A coarse link weighs
four stripe masses. Their product bounds the added squared mapping
in mass units before the spacing ratio. The checkerboard keeps the
previous relaxation. These are local iteration weights. They do not
prove convergence for arbitrary grids.

The coarse transport buffers already available at projection time
hold the predictor baseline and the actual change after rounding.
No extra mesh-sized storage is allocated by this option. The separate
field comparison example retains three uniform velocity snapshots.

## Audit the stored velocities separately

Write J_c for the pressure impulse on an exterior coarse link. Then
J_c = −Δt A_t (p_right − p_left). The pressure correction uses
v in the paired description, with the transpose contribution Tᵀ J_c
in the fine impulse. The two cross terms cancel when paired with v
and w. This is a change in the kinetic energy metric. Transport,
viscosity and the original momentum ledger still operate on U.

Use `report.subface_pressure.and_then(|s| s.moment_transfer)`. Let R₀
be the previous interface residual before the return to coarse links.
It includes the mean impulse residual work and fine pressure covariance
less the pressure work applied to the fine deviations.

| Diagnostic | Meaning |
|---|---|
| `returned_work_j` | −Σ J_c (T w), also the independently measured fine trace |
| `impulse_ns` | Sum of coarse mass times the represented predictor change, in XYZ |
| `change_max_m_s` | Peak absolute change on a coarse link after accumulation |
| `staggered_work_j` | Sum of the tangential impulse times the stored end velocity U |
| `paired_residual_j` | R₀ less the returned work, using the paired velocity coordinates |
| `RefinedStepReport::pressure_work_residual_j` | R₀ less the staggered work, in the same metric as the other solver modes |

Each term has its own sign. In particular the difference between the
two residuals must equal the corresponding difference in work at each
step. Peak magnitudes may occur at different steps. The reported work
uses end velocities, as in the earlier interface audit. It is one part
of the energy balance. The change in kinetic energy alone also depends
on the squared velocity increment.

For an open domain, `RefinedOpenMomentum::moment_transfer_ns` is included
once in pressure discretization. The separate normal impulse defect
retains its sign and definition. Agreement of the full impulse budget
shows that the additional change is accounted for. It does not make
the net applied impulse vanish. The balanced inlet variant constrains
the first moments at initialization and during pressure iteration.
It can remove net impulse in the measured cases while still redistributing
velocity and doing work locally.

## Bracket results

The [transient bracket](voxel-hydrostatic-pressure.md#transient-bracket)
has a 0.1 m/s inlet, a zero pressure outlet and a stationary solid in a
one metre cube. Use three steps of 1 ms, density 1 kg/m³ and viscosity
0.001 Pa·s. Use the same fine spacing in the uniform reference and the
nested block. The parent grid has half the stated density and the
padding is one eighth of a metre on each side before rounding to the
bounding cells. Parent and child each use shared advection and viscous
stress. The comparison covers the following options.

| Label | Pressure option | Inlet initialization |
|---|---|---|
| Slope | `--subface-pressure` | Coupled |
| Split | `--hydrostatic-subfaces` | Coupled |
| Moment | `--moment-subfaces` | Coupled |
| Balanced | `--moment-subfaces` | Balanced |

The first three start from the same velocities. The balanced comparison
changes the initialization and constrains the iteration. It is a separate
load and impulse check. Standard simulation and GUI settings are unchanged.

### Work, momentum and drag

The table shows the largest absolute work residual over three steps
at 128 voxels/m. The two stored work columns have X accelerations of
zero and +1 m/s². The paired column uses zero acceleration. The drag
column is the relative L² distance between the three total X force
samples and the zero-gravity uniform reference, both without gravity.

| Mode | Passes | Drag gap (%) | Stored, 0 (nJ) | Stored, +1 (nJ) | Paired (nJ) |
|---|---:|---:|---:|---:|---:|
| Slope | 2 | 0.01713 | 0.2592 | 0.4947 | — |
| Split | 2 | 0.28186 | 7.2012 | 6.2692 | — |
| Moment | 2 | 0.02003 | 1.2519 | 0.5448 | 0.32162 |
| Balanced | 2 | 0.02211 | 0.4318 | 0.4318 | 0.09092 |
| Slope | 8 | 0.01768 | 0.1441 | 0.5688 | — |
| Split | 8 | 0.26830 | 0.0144 | 1.4237 | — |
| Moment | 8 | 0.02217 | 1.2028 | 0.4943 | 0.00316 |
| Balanced | 8 | 0.02344 | 0.4105 | 0.4105 | 0.00077 |

At eight passes the largest component of the moment impulse reached
6.38 nN·s on this grid. The balanced constraint reduced it below
3 × 10⁻²⁰ N·s in the zero-gravity case. It left over 0.4 nJ of stored
work residual. A pressure pairing that is accurate to 0.001 nJ under
its own metric is insufficient to establish conservation for the
whole step.

For 72 histories (eight uniform and 64 nested), the nested X impulse
budgets closed within 7.86 × 10⁻¹⁷ N·s. On adding +1 m/s² along X,
the predicted pressure load changes by −ρgV = −0.08778 N. The largest
error in this change across nested runs was 7.26 × 10⁻¹³ N. The net
momentum change between corresponding samples stayed below
1.75 × 10⁻¹⁵ N·s. These checks cover CPU multigrid at 32³ and CUDA
multigrid at 32³, 64³ and 128³.

### What gets better with density

Compare the same open velocity faces in the nested and uniform solutions
at the end of each millisecond. The weights are the mean of the two
adjacent wet volumes in the interior and the open area on the artificial
boundary. Exclude physical end faces and blocked samples. At 128³ the
comparison has 2,643,372 interior samples and 63,072 boundary samples
per step. The uniform reference is recomputed at each spacing.

Each entry is the largest difference over the three steps, with no
gravity, using the moment transfer and CUDA multigrid. Velocities
are in µm/s and the last column is absolute total X force difference
in µN. The two numbers in each cell use two and eight passes in order.

| Voxels/m | Interior RMS | Interior peak | Boundary RMS | Boundary peak | Drag |
|---:|---:|---:|---:|---:|---:|
| 32 | 51.220 / 51.173 | 541.67 / 541.29 | 276.18 / 275.71 | 1768.37 / 1767.79 | 69.06 / 70.46 |
| 48 | 24.810 / 24.769 | 334.22 / 333.95 | 161.91 / 161.41 | 914.16 / 913.29 | 41.28 / 43.45 |
| 64 | 9.845 / 9.825 | 133.52 / 133.04 | 66.99 / 66.67 | 432.70 / 432.06 | 20.10 / 21.02 |
| 80 | 7.511 / 7.488 | 115.50 / 115.35 | 57.47 / 57.07 | 313.51 / 312.96 | 15.68 / 16.88 |
| 96 | 5.263 / 5.239 | 82.88 / 82.61 | 43.06 / 42.59 | 222.48 / 222.02 | 13.75 / 15.04 |
| 112 | 3.223 / 3.208 | 52.14 / 52.02 | 26.25 / 25.90 | 151.51 / 151.04 | 9.20 / 10.05 |
| 128 | 2.564 / 2.548 | 48.04 / 47.87 | 21.97 / 21.63 | 122.79 / 122.10 | 7.00 / 7.69 |

The four velocity differences, peak pressure force difference and
peak total drag difference decreased at every increase of density
for both moment and slope. The viscous force alone improved on three
of the six increases. With two passes it rose from 0.624 to 0.930 µN
from 32 to 48 voxels/m and fell to 0.167 µN by 128 voxels/m. The
gravity split gave less consistent improvement even in total drag.

At 128 voxels/m and two passes, the interior RMS difference was
2.564 µm/s with the transfer, 2.631 with the slope and 5.228 with
the split. Increasing density made a much larger difference than
increasing the pass count. The fixed solid changes alignment with
each grid. The comparison measures sensitivity to refinement on
this geometry. Both grids may share a physical bias. Neither a
convergence order to the continuum nor an accuracy bound for drag,
turbulence or local wall stress follows from these data.

### Independent tests

The sealed oblique pressure head test gave peak CPU speeds of
6.88 × 10⁻¹³ and 7.42 × 10⁻¹⁴ m/s over two steps. The hardware tests
compare the accepted CPU and CUDA results for a sealed block, a
channel and a periodic block. They include one-sided differences,
wrapped fluxes and the effect of an existing fine velocity variation.
On a channel with 4∶1 cells, increasing the pass count from one to
32 reduced the maximum mean velocity residual from 3.91 × 10⁻⁶ to
4.52 × 10⁻⁹ m/s. The maximum subface residual fell from 6.32 × 10⁻⁵
to 1.58 × 10⁻⁷ m/s. The transferred net impulse remained nonzero.

### Timing and memory at 128 voxels/m

A separate series ran one case at a time with no gravity, CUDA
multigrid on a GeForce RTX 5090 Laptop GPU and three Rayon threads.
The elapsed times in seconds cover all three steps with the open
momentum audit and CSV logging. They exclude initialization. All
seven histories and budgets matched their earlier runs byte for byte.

| Extra passes per step | Uniform | Slope | Split | Moment |
|---:|---:|---:|---:|---:|
| 2 | 11.49 | 16.95 | 16.00 | 15.82 |
| 8 | 11.49 | 24.14 | 24.08 | 24.16 |

The uniform run serves as the common reference. For this large child
block (108 × 108 × 92 on a 64³ parent) the added projections cost
more time than the smaller grid saves. The reported device arrays
shrank from 407.1 to 259.6 MB and host allocations from 829.4 to
531.1 MB. These are solver counters at setup, excluding process
overhead. The three nested methods reported identical sizes.
The timings are single observations. Small differences between them
need repeated measurements on a quiet system.

### Decision

For this bracket, use the uniform grid when time matters and memory
permits. If testing the new transfer, start with two extra passes.
At 128 voxels/m eight passes reduced interior RMS difference by 0.63%
and increased peak drag difference by about 10%. More pressure
iterations did reduce the paired residual. The work on the velocities
used by transport and viscosity remained appreciable. The subsequent
[viscous decay study](voxel-viscous-decay.md) measures both energies
through complete steps. The impulse correction tested there requires
full periodic rows and cannot be applied directly to the bracket.

## Reproduce

From the checkout on a CUDA build host, run the following commands.
For the small field test alone, omit the CUDA feature and use CPU
multigrid. The field example accepts multiples of 16 from 32 through
128, one to 32 extra pressure passes and an optional X acceleration
in m/s². These bounds apply to this comparison fixture.

```bash
export RAYON_NUM_THREADS=3
cargo build --locked --release --features cuda,parallel \
    --example voxel_interface_accuracy --example voxel_wall_refinement
out=$(mktemp -d)
bin=target/release/examples
"$bin/voxel_interface_accuracy" cpu-mg 32 2 0 > "$out/cpu.csv"
for n in 32 48 64 80 96 112 128; do
    for k in 2 8; do
        "$bin/voxel_interface_accuracy" cuda-mg "$n" "$k" 0 > "$out/grid-$n-$k.csv"
    done
done
python3 -B tools/bracket_moment.py "$out/cpu.csv" "$out"/grid-*.csv > "$out/summary.csv"
```

Use the wall example for the step-by-step impulse and work ledger.
For the balanced case, replace `--coupled-inlet` with `--balanced-inlet`.
For the other coupled comparisons, replace `--moment-subfaces` with
`--subface-pressure` or `--hydrostatic-subfaces`.

```bash
"$bin/voxel_wall_refinement" cuda-mg 128 uniform \
    --inlet=.1 --steps=3 --end-time=.003 --gravity-m-s2=1,0,0 \
    --history-csv="$out/uniform.csv" --budget-csv="$out/uniform-budget.csv"
"$bin/voxel_wall_refinement" cuda-mg 64 8 \
    --inlet=.1 --schedule="$out/uniform.csv" --end-time=.003 --gravity-m-s2=1,0,0 \
    --two-way --shared-viscosity --pressure-passes=8 --moment-subfaces \
    --coupled-inlet --history-csv="$out/moment.csv" --budget-csv="$out/moment-budget.csv"
cargo test --locked --release --features cuda,parallel --lib -- \
    pressure::transpose pressure_tests::subface::moment \
    --include-ignored --nocapture --test-threads=1
```
