# Grid and timestep checks for the open bracket

**The local wall stress is unresolved on these grids.** At 12 ms the
area-weighted shear magnitude on the inner face nearly doubled from
96³ to 128³, even though the final X forces differed by just 0.0023 mN.
Halving the timestep on 128³ changed that shear by 0.25%.

This is a short numerical startup study. It uses the [open bracket
setup](voxel-wall-refinement.md#open-bracket) with a projected 0.1 m/s
inlet, 0 Pa outlet and centered momentum in a 1 m cube. The fluid has
density 1 kg/m³ and dynamic viscosity 0.001 Pa·s. All grids are uniform.
The solver measures forces independently on each grid.

The [experimental planar calculation](voxel-planar-traction.md#open-bracket-at-12-ms)
repeats this study. Keep the wall method fixed across a grid or
timestep comparison. The resolution tool checks the exported columns
and reports the mean effective distance used in y+.
The [inlet startup comparison](voxel-inlet-startup.md) adds a ramp
from rest and checks pressure, viscous load and momentum by interval.

## Grid sensitivity

All five runs accepted the same twelve intervals of approximately 1 ms.
The impulse integrates X pressure and viscous force over the whole solid.
The other columns are area-weighted endpoint means on the 0.1628 m²
inner face at x = 0.42 m. Distance is the normal spacing from the
wall to the full-cell velocity sample used by the viscous operator.

| Grid | X impulse (mN·s) | Distance (mm) | Shear (mPa) | y+ |
|---|---:|---:|---:|---:|
| 32³ | 0.124495 | 33.12500 | 1.71058 | 1.32272 |
| 48³ | 0.235608 | 27.91667 | 2.11714 | 1.23508 |
| 64³ | 0.245747 | 9.68750 | 6.88600 | 0.76152 |
| 96³ | 0.385194 | 12.29167 | 5.23016 | 0.84252 |
| 128³ | 0.389440 | 5.78125 | 10.26769 | 0.54999 |

The relative position of the wall inside a cell changes with grid
size. The nearest visible full-cell centre on this face is 0.62 cell
widths from the wall at 64³, 1.18 at 96³ and 0.74 at 128³. The
operator divides tangential speed by this distance when estimating
the velocity gradient. Changing the grid also changes the computed
speed. This experiment cannot attribute the discrepancy to distance
alone.

Between the two finest grids, total impulse changed by +1.10%, pressure
impulse by +2.30%, viscous impulse by −0.90% and inner shear by +96.32%.
The earlier refinement from 64³ to 96³ changed total impulse by +56.74%.
The small difference in the last pair provides insufficient evidence
of convergence. The [nested comparison](voxel-wall-refinement.md#open-bracket)
tests agreement at the same finest spacing. It cannot detect errors
common to the fine grid and its uniform reference.

A [fixed inset comparison](voxel-wall-alignment.md#a-fixed-area-on-the-open-bracket)
checks a cubic wall derivative on patches supported at every resolution.
The 96³ to 128³ change there was +56.90% with the cubic estimate
and +83.46% with the applied operator evaluated at the endpoint.
Both results leave local shear unresolved.

## Timestep sensitivity

Each pair below ends at the same time. The refined runs took 24
intervals of approximately 0.5 ms. The percentages use the corresponding
12-interval result as the denominator.

| Grid | Change in X impulse | Change in inner shear |
|---|---:|---:|
| 64³ | −0.107% | +0.031% |
| 128³ | −0.247% | +0.251% |

Before using these loads for design, test sensitivity to grid alignment
and compare the reconstructed traction with an independent wall-flow
reference. A low [y+](voxel-wall-units.md) alone cannot certify the
wall stress or the drag.

## Reproduce both comparisons

These commands use the CUDA multigrid example. For a CPU run build
with `--features parallel` and replace `cuda-mg` with `cpu-mg`.

```bash
cargo build --locked --release --features cuda,parallel --example voxel_wall_refinement
export RAYON_NUM_THREADS=6
mkdir -p .generated
out=$(mktemp -d .generated/resolution.XXXXXXXX)
solver=target/release/examples/voxel_wall_refinement
uniform_bracket() {
    edge=$1
    name=$2
    shift 2
    "$solver" cuda-mg "$edge" uniform --inlet=0.1 --end-time=0.012 "$@" \
        --history-csv="$out/$name.history.csv" --wall-units-csv="$out/$name.csv"
}
uniform_bracket 128 u128 --steps=12
for edge in 32 48 64 96
do
    uniform_bracket "$edge" "u$edge" --schedule="$out/u128.history.csv"
done
python3 tools/bracket_resolution.py 32="$out/u32.csv" 48="$out/u48.csv" \
    64="$out/u64.csv" 96="$out/u96.csv" 128="$out/u128.csv"
for edge in 64 128
do
    uniform_bracket "$edge" "half$edge" --steps=24
    python3 tools/bracket_resolution.py --vary-time \
        "$edge=$out/u$edge.csv" "$edge=$out/half$edge.csv"
done
```

The [reader](../../tools/bracket_resolution.py) checks the wall area,
inner face coverage, uniform sample coordinates, endpoint, inlet speed
and accepted schedules. It displays the percentage change from each
preceding row. A dash indicates a missing or zero denominator.
Use files from the same study. The CSVs cannot verify all settings,
including the fluid properties and momentum method.
