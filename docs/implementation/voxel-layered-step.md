# Graded flow over a backward-facing step

**Increasing the wall-normal resolution from 36 to 108 layers moved
the mean return to forward flow from 3.75 to 5.75 step heights.**
The experiment gives 6.26 ± 0.10. At the same time step, lower-wall
pressure and friction errors fell by about half. At six step heights
downstream the streamwise velocity error grew. This experimental
solver still needs work before using it to predict loads on a part.

## Supported geometry

Use the [graded CPU solver](voxel-layered.md) for one incompressible
fluid. The [constructor](../../src/voxel_material/layered/ledge.rs)
`LayeredSstSimulation::new_with_backward_step(duct, profile, ledge, limit)`
accepts a stationary no-slip `Ledge { lip, height }` covering i < lip
and j < height across periodic Z. Leave at least two cells downstream
and two above. The upper wall may be no slip or free slip. Use
`developed = false`. The step and the upper pressure opening are
separate configurations. This path has no movable or cut CAD walls,
CUDA backend, desktop support or recording format.

Use a full-height profile. U and W below the upstream floor, and V
through the floor index, must vanish. The lower k and ω values seed
the downstream fluid. Velocity faces touching solid and cell fields
inside solid remain zero. The solver can check a custom solenoidal
velocity field before the first step. Memory limits include the
pressure factors. Failed steps leave the public fields, report and
time unchanged.

## How the step enters the equations

- [Pressure](../../src/voxel_material/layered/pressure/band.rs)
  separates the periodic span into real Fourier modes. The wet XY
  graph uses actual face areas and centre distances. A fixed wall
  removes the connection. The zero-pressure outlet contributes a
  half-cell connection. Elimination distributes positive conductances
  between remaining neighbours. This avoids losing a small outlet
  contribution when adjacent thin layers have much higher conductance.
  The banded LDLᵀ factors are built on first use, shared by sine and
  cosine partners, then reused. Factor storage in doubles is
  (Nx Ny − lip × height) × (1 + min(Nx, Ny)) × (1 + floor(Nz / 2)).
  Other fields, scratch and basis tables are additional. After
  projection, thin-layer flux corrections start at each actual floor
  and at the lid, leaving the residual in the widest wet layer.
- [Momentum](../../src/voxel_material/layered/advection.rs) transports
  donor values by default. At the lip one of two volume
  fluxes may remain open beside a constrained velocity. That half
  flux contributes to momentum and energy exchange with constrained
  samples. It is separate from the physical shear force.
- [Stress](../../src/voxel_material/layered/stress.rs) uses the wet
  suffix of each implicit Y column. Bulk XY shear needs all four wet
  neighbours. At the lip only half the U panel lies above the ledge.
  A V panel centred at the same height touches the riser only over
  the lower half cell. V and W feel an implicit wall sink across
  half an X cell. The method uses those same areas for shear, wall
  loss and free impulse. The base and lid forces exclude the step.
- [SST](../../src/voxel_material/layered/closure.rs) uses the closest
  physical wall, including the Euclidean distance to the corner.
  The [scalar equations](../../src/voxel_material/layered/scalars.rs)
  apply molecular wall fluxes with k = 0 and ω = 60ν/(0.075 d²).
  Each face uses its own normal distance d. Riser diffusion in X is
  explicit and enters the stability check. The two Y wall fluxes are
  implicit. All means use wet volume.
- `LayeredReport.step_load` holds the two shear vectors and two
  alternative pressure forces on the solid, all in newtons.
  `pressure_reaction_n` uses the adjacent modified pressure.
  Its negative enters the free fluid momentum balance together with
  the other boundary reactions. `pressure_trace_n` extrapolates the
  first two cell values to the wall using actual distances. Use
  one pressure estimate plus the two shears. The pressure datum
  matters because the step alone is an open surface. Rust callers
  constructing `LayeredReport` literals must supply the new field,
  which is `None` in an unobstructed duct.

## Laminar controls

Use the [uniform experiment](voxel-backward-step.md#independent-laminar-check)
in the same 4 × 2 × 1 m box with a 1 × 1 m step. For N cells/m in X
and 2N layers, set r = (j − N)/N. The uniform Y faces are 1 + r
metres. The graded faces are 1 + r(0.25 + 0.75 |r|) metres.
The first velocity field is the same parabola evaluated at the
actual layer centres. The initial wall force from its exact gradient
is 0.040 N. The table compares the first implicit shear sample with
that initial value. Both layer thickness and elapsed time vary here.

| N | Δt (ms) | Uniform shear (N) | Graded shear (N) | Uniform deficit | Graded deficit |
|---:|---:|---:|---:|---:|---:|
| 4 | 6.25 | 0.034978 | 0.037761 | 12.55% | 5.60% |
| 8 | 3.125 | 0.037477 | 0.039087 | 6.31% | 2.28% |
| 16 | 1.5625 | 0.038726 | 0.039580 | 3.19% | 1.05% |
| 32 | 0.78125 | 0.039351 | 0.039787 | 1.62% | 0.53% |

The [independent discrete calculation](../../tools/graded_step_laminar.py)
solves for accelerations and then projects onto the connected wet
cells. It checks both spacings and time divisors 1, 4 and 16. Over
24 runs, maximum differences were 9.16 × 10⁻¹⁶ m/s in velocity,
1.52 × 10⁻¹² Pa in pressure, 1.40 × 10⁻¹² N in pressure force and
1.39 × 10⁻¹⁷ N in shear. This checks one discrete interval.

For a longer comparison the two solvers use donor transport on
identical uniform grids, with a common end time of 25 ms. They
differ in the treatment of diffusion and pressure prediction.
At N = 16 the largest velocity difference at the end fell from
3.88 × 10⁻⁵ to 4.98 × 10⁻⁶ m/s as the interval fell from
1.5625 to 0.1953125 ms. The largest pressure force component
difference fell from 25.51 to 3.19 µN. The pressure forces in this
comparison use the extrapolated trace in both solvers.

### Capacity at 128³

The capacity case uses 128 cells on each axis in the same physical
box, with 64 graded layers per metre, 32 cells/m in X and 128 in Z.
One eighth of the nominal cells are solid. All three 0.78125 ms
intervals passed. Managed arrays took 1,332,450,312 bytes (1.24 GiB).
On a shared Linux machine the first CPU interval took 19.05 s
including factorization and the next two took 9.55 and 9.96 s.
Allocation, control runs and comparisons were outside the timer.
These are observations under load. The [desktop 128³ case](voxel-128.md)
uses a different solver.

Every plane of the span-invariant calculation agreed with the
first plane of a four-plane control to within 4.45 × 10⁻¹⁶ m/s
and 3.14 × 10⁻¹⁵ Pa. The [public tests](../../tests/voxel_layered_step.rs)
also exercise spanwise variation, flow reversal, the pressure
reaction, all three momentum components, scalar balances and rollback.

## Turbulent separation at Re_H = 36,000

Use the [measured inlet and comparison rules](voxel-backward-step.md#refinement-and-sensitivity)
and the [Driver and Seegmiller measurements](voxel-backstep-reference.md).
H = 1 m. The [inlet generator](../../tools/backstep_inlet.py) integrates
the same piecewise linear U and k on the actual layers. There are n
layers in [0, 1] and 8n in [1, 9] metres. Within each segment, a face
at uniform fraction t ≤ ½ moves to ½ expm1(2gt)/expm1(g). Reflect
across the segment midpoint for the upper half. Use uniform spacing
at g = 0. The inlet carries 7.31255 m³/s per metre of span.

The [driver](../../examples/voxel_graded_backstep.rs) saves profiles
and wall samples once per second. It recovers the implicit wall
velocity by subtracting the incremental pressure correction. The
[scorer](../../tools/graded_backstep_compare.py) averages signed
values over each window before finding a crossing or computing an
error. It uses the same 12 friction stations, 17 floor taps and
six roof taps, with pressure relative to 11 H, and 25 common
heights for both velocity components at each of 1, 4, 6 and 10 H.

### What improves with density

All rows below use 31.25 ms steps, an outlet at 14 H, an assumed
inlet length scale of 0.1 H, four span cells over 1 H and the mean
of samples 71–80 s. The first five use g = 3. Errors are dimensionless
RMS differences against the measured samples.

| Nx × Ny | Return x/H | Cf error | Floor ΔCp error | Roof ΔCp error | U error at 6 H | V error at 6 H |
|---|---:|---:|---:|---:|---:|---:|
| 72 × 36 | 3.747 | 0.001033 | 0.05788 | 0.02646 | 0.05821 | 0.04470 |
| 144 × 36 | 3.840 | 0.001027 | 0.05524 | 0.02585 | 0.05926 | 0.04354 |
| 72 × 72 | 5.034 | 0.000724 | 0.03911 | 0.02250 | 0.06229 | 0.03932 |
| 144 × 72 | 5.129 | 0.000716 | 0.03575 | 0.02193 | 0.06468 | 0.03807 |
| 72 × 108 | 5.754 | 0.000551 | 0.02909 | 0.02083 | 0.06652 | 0.03671 |
| 72 × 72, g = 5 | 5.331 | 0.000414 | 0.03974 | 0.02279 | 0.06256 | 0.03997 |

Refining both axes at g = 3 reduced U errors at 1, 4 and 10 H,
but increased the error at 6 H. At 72 × 108 the mean return position
fell from 6.425 H over seconds 21–30 to 5.791 H over 61–70 and
5.754 H over 71–80. The corresponding last two means on 144 × 72
were 5.159 and 5.129 H. The apparent early agreement at 72 × 72
and g = 5 (6.171 H) also disappeared. Time dependence remains visible.

### Other controls

Change one condition from the 72 × 36 run with g = 3 and a 62.5 ms
ceiling. These are again means over seconds 71–80.

| Change | Return x/H | Cf error | Floor ΔCp error |
|---|---:|---:|---:|
| Baseline | 3.748 | 0.001033 | 0.05786 |
| Uniform Y | 4.141 | 0.001321 | 0.05098 |
| g = 5 | 3.776 | 0.000637 | 0.05894 |
| Half the time step | 3.747 | 0.001033 | 0.05788 |
| Outlet at 40 H | 3.760 | 0.001034 | 0.05642 |
| Inlet length 0.05 H | 3.993 | 0.001044 | 0.05168 |
| Inlet length 0.20 H | 3.598 | 0.001026 | 0.06170 |
| Eight span cells over 1 H or 2 H | 3.748 | 0.001033 | 0.05786 |

The span tests retain a spanwise uniform start and inlet. They
check symmetry only. Across 20 runs and 35,897 accepted intervals,
47 attempts required a shorter step. Peak absolute divergence was
9.57 × 10⁻¹⁵ s⁻¹ and peak inlet to outlet imbalance was below
5 × 10⁻¹⁴ m³/s. The maximum interval defect in mean k was below
1.04 × 10⁻¹⁸ m²/s² and in mean ω below 4.60 × 10⁻¹⁶ s⁻¹.

The [paired transport study](voxel-graded-transport.md) uses the
same inlet, layers and windows. With 72 layers and g = 5, limited
transport predicts reattachment at 6.388 H in seconds 71–80.
The floor pressure error falls by more than half while the pooled
streamwise velocity error rises. The study also checks a spanwise
disturbance at startup. The [inlet study](voxel-inlet-gaps.md)
extends the runs to 120 s and checks changes to the unmeasured wall
profiles at equal mass flow on a shared time grid. The example also
records [shear and transport](voxel-graded-shear.md) for comparison
with the measured velocity covariance.

## Reproduction

Use Python 3.10 or newer from the repository root. The fetch obtains
the three pinned experimental files. Reuse an existing reference
directory to run offline. The [series](../../examples/voxel_graded_backstep/series.txt)
lists name, X cells per H, n, grading, mixing length in H, outlet in H,
step ceiling in seconds, samples, Z cells and span in H.

```sh
set -eu
work=$(mktemp -d)
cargo build --release --locked --no-default-features \
    --example voxel_graded_step --example voxel_graded_backstep
bin=target/release/examples
for n in 4 8 16 32; do
    for mode in uniform graded; do
        for d in 1 4 16; do
            "$bin/voxel_graded_step" "$n" "$mode" "$d" > "$work/${mode}_${n}_$d.csv"
        done
    done
done
python3 -B -S tools/graded_step_laminar.py --grading 0 "$work"/uniform_*.csv
python3 -B -S tools/graded_step_laminar.py --grading 1 "$work"/graded_*.csv
for n in 4 8 16; do
    for d in 1 2 4 8; do
        "$bin/voxel_graded_step" "$n" paired "$d" > "$work/pair_${n}_$d.csv"
    done
done
"$bin/voxel_graded_step" 32 capacity
python3 -B -S tools/backstep_reference.py --fetch "$work/ref"
mkdir "$work/cases"
while read -r name x n g length out dt samples nz span; do
    python3 -B -S tools/backstep_inlet.py "$work/ref" "$n" "$length" \
        --grading "$g" > "$work/in.csv"
    "$bin/voxel_graded_backstep" "$work/in.csv" "$work/cases/$name" \
        "$x" "$out" "$dt" "$samples" "$nz" "$span"
done < examples/voxel_graded_backstep/series.txt
for end in 30 70 80; do
    python3 -B -S tools/graded_backstep_compare.py "$work/ref" "$work"/cases/* \
        --mean "$((end-9))" "$end" > "$work/mean_$end.csv"
done
python3 -B -S -m unittest discover -s tools -p 'test_*step*.py'
```
