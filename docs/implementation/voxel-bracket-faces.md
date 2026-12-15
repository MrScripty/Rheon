# Where the bracket drag changes

At 1 ms steps, the mean planar drag rose from **60.217 to 76.730 mN**
between 96³ and 128³. The largest change was on the upstream face.
This resolves an apparent contradiction in the [ramp study](voxel-integrated-inlet.md).
The monitored inner upright had a 4.73% decrease in final shear
magnitude while total drag rose 27.42%. Its normal points along X,
so tangential shear there has **zero X component**. The streamwise
load on this wall is pressure. Its change accounts for less than 1%
of the total change.

The [independent 3D comparison](voxel-bracket-fitted.md) now checks
absolute forces on these faces, splits them by distance from the edges,
and reports explicit wall shear dissipation. It includes a separate
grid series with implicit wall strips through 256³.

The results below use the fixed [bracket geometry](../../examples/scenes/cut-bracket.obj)
in a 1 m cube. Inlet speed rises from rest to 0.1 m/s over 6 ms, with
interval-mean transport. The hold window is the following 6 ms. Both
grids use the same accepted clock, 0 Pa outlet, density 1 kg/m³,
viscosity 0.001 Pa·s and centered momentum with CUDA multigrid.
All values here are computed, short-duration laminar loads.

## Changes by face

Each entry is the 128³ time-weighted mean force minus the 96³ value
in mN along +X over the hold window. The signs in the second column
give the outward normal from the solid and its coordinate in metres.

| Face | Plane | Source | Full cell | Planar |
|---|---|---|---:|---:|
| Upstream | −X 0.21 | Pressure | −0.36888 | +7.60754 |
| Inner upright | +X 0.42 | Pressure | +0.70128 | +0.11864 |
| Tip | +X 0.79 | Pressure | +0.10603 | +0.98185 |
| Underside | −Y 0.21 | Shear | −1.72164 | +2.79538 |
| Inner shelf | +Y 0.42 | Shear | +0.99211 | −0.13560 |
| Top | +Y 0.79 | Shear | −0.81337 | +1.21616 |
| Negative Z cap | −Z 0.28 | Shear | +0.71245 | +1.96464 |
| Positive Z cap | +Z 0.72 | Shear | +0.71245 | +1.96464 |
| **Total** | | | **+0.32043** | **+16.51324** |

The nearly stable full-cell force hides cancellation between opposing
changes. Planar pressure contributes +8.70803 mN and shear contributes
+7.80521 mN. Of the pressure change, +8.02779 mN is already present
using adjoining cell pressures and +0.68025 mN comes from reconstructing
pressure at the wall. During acceleration the corresponding planar
mean changes were +19.3731 mN from the cells, −4.4775 mN from
reconstruction and +6.2468 mN from shear. Changing only the linear
extrapolation cannot explain the difference between these grids.

At 0.5 ms the same comparison gives +16.264 mN of planar drag.
Pressure supplies +8.576 mN, including +7.498 mN on the upstream face.
Shear adds +7.688 mN, including +3.871 mN from the two caps.
The full-cell net change is only +0.306 mN. The main contributions
persist on both clocks.

The two planar caps together contributed +3.92927 mN during hold.
On the portion using the [blended stencil](voxel-planar-traction.md)
the effective sample spacing fell from 4.623 to 3.336 mm. On the
underside it fell from 5.623 to 3.467 mm. These distances depend on
grid alignment. To inspect them, join the wall snapshot to the load
file on patch index within each run and group by plane and
`wall_stencil`. Weight the reported `normal_distance_m` by patch area.
The geometry and phase are fixed here, so the stencil stays constant.
Both velocity and spacing change with the grid. This comparison alone
cannot attribute the force difference to either one.

## What each load represents

Use `let (step, audit, loads) = simulation.step_with_open_wall_loads(dt, cancelled)?;`
on a stationary cut mesh satisfying the [open momentum audit](voxel-inlet-startup.md#what-the-momentum-audit-measures).
The method advances the solver once. Pair entries of `loads` with
`simulation.state().cut_cell_geometry().unwrap().walls()` in order.
The returned vector uses 40 bytes per patch during the step and belongs
to the caller on success. For 25,694 patches at 128³ this adds 1,027,760
bytes to the host limit for the call. The ordinary step and the opening
audit without patches retain no such vector.

For each oriented area vector **A**, the signed force on the solid is

```text
F_cell   = −cell_pressure_pa A
F_linear = −(pressure_pa − cell_pressure_pa) A
F_shear  = shear_pa |A|
F_total  = F_cell + F_linear + F_shear
```

The pressure is the same centroid reconstruction used by
[solid loads](../../src/voxel_material/solid_load.rs). Shear uses the
operator velocity after advection and before explicit viscosity. The
wall-units snapshot instead uses the final accepted velocity. The
time-weighted sum of interval forces recovers the reported solid
impulse. Pressure torque also contains the pressure gradient contracted
with the patch covariance. Centroid forces alone omit that contribution.

The surface force excludes additional constraints on normal velocity
and the advective transfers to blocked staggered faces. For this
comparison, divide the following signed X impulses by the window
length to distinguish the effects. The reconstruction column is
`F_linear` summed over patches. The remaining pressure column is
`pressure_discretization` minus that reconstruction. It measures the
difference between the actual gradient impulse and the balance with
cell pressures at the solid. The last column is `residual` from the
opening audit. Rounding aside it equals the two pressure columns minus
the blocked normal reaction plus the remaining advective contribution
in this free-slip example.

| Wall | Edge | Reconstruction (mN) | Remaining pressure (mN) | Normal reaction (mN) | Blocked advection (mN) | Surface residual (mN) |
|---|---:|---:|---:|---:|---:|---:|
| Full cell | 96 | −0.4850 | +1.2744 | +0.2791 | −0.3056 | +0.2047 |
| Full cell | 128 | −0.0452 | +0.7218 | +1.0356 | −0.2607 | −0.6198 |
| Planar | 96 | −0.4762 | +1.3079 | +0.2617 | −0.2706 | +0.2994 |
| Planar | 128 | +0.2041 | +0.7154 | +0.9158 | −0.2182 | −0.2144 |

The residual also includes any difference between staggered exterior
and reported through-flow impulses. For the planar runs the mean drag
inferred from the fluid reaction rose from 59.918 to 76.945 mN. The
large change therefore persists when using the momentum balance.
The [placement and layer experiments](voxel-bracket-alignment.md)
measure the effects of bracket translation and wall-normal spacing
on these faces. A short ramp cannot establish steady or turbulent drag.

## Reproduce the face map

Run from the repository root in Bash. Start with two small CPU grids.
For the main comparison set `edges=(96 128)`, `device=cuda-mg` and build
with `--features cuda,parallel`. Set `steps=24` for 0.5 ms or remove
`--planar-traction` for full cells. Use a fresh directory each time.

```bash
cargo build --locked --release --no-default-features --example voxel_wall_refinement
mkdir -p .generated
out=$(mktemp -d .generated/faces.XXXXXXXX)
device=cpu-mg
edges=(16 32)
steps=12
cases=()
for n in "${edges[@]}"; do
    name="$out/grid$n"
    target/release/examples/voxel_wall_refinement "$device" "$n" uniform \
        --inlet=0.1 --ramp-s=0.006 --integrated-inlet --planar-traction \
        --steps="$steps" --end-time=0.012 --history-csv="$name.history.csv" \
        --budget-csv="$name.budget.csv" --patch-loads-csv="$name.patches.csv" \
        --wall-units-csv="$name.csv"
    cases+=("$n=$name.patches.csv")
done
python3 -B tools/bracket_patches.py --split-s=.006 "${cases[@]}" --html "$out/faces.html"
python3 -B tools/bracket_patches.py --split-s=.006 "${cases[@]}" --csv > "$out/faces.csv"
echo "$out/faces.html"
```

The [comparison tool](../../tools/bracket_patches.py) reads the matching
history and budget, checks the time grids, verifies geometric coverage
and compares integrated patch forces with the recorded history on
every interval. It expects the supplied bracket at its original position.
The solver export works on general fixed cut meshes, while face naming
and coverage checks in this tool are specific to the bracket.
Only use complete exports. A write error can leave a partial file.
The offline report opens on the hold interval. Choose a force component
and select a face by its number, chart row or keyboard.
