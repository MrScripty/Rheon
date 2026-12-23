# Pressure accuracy on a refined grid

**Increasing the number of pressure passes can reduce the residual and
increase the drag difference from a uniform grid.** In this periodic
bracket startup, all three pressure methods gave progressively closer
velocity fields as voxel density rose. The two methods using the full
distance between cell centres also gave progressively closer peak drag.
The half-mass method gave the closest peak drag at every density with
two passes. The ordering changes with pass count. All three methods
remain experimental.
The [matched pressure comparison](voxel-matched-pressure.md) adds a
fourth method and tests the short diagonal waves in three dimensions.

## One change to the pressure equation

Use the [fixed cut-mesh slab](voxel-cycle-transport.md#fixed-bracket-in-a-periodic-box)
and the same three-cell advection, shared cubic shear, two startup
exchanges and centered SSPRK3 for every method. Pressure passes are
additional solve pairs after startup. Each parent face of area A
meets four fine faces of area A/4. Denote the normal parent spacing by
H, the fine spacing by h = H/2 and density by ρ. The interface velocity
has a shared mean and four deviations w whose sum is zero.

| CLI method | Distance for pressure variation | Coarse tangential flux return |
|---|---:|---|
| `cycle` | H/4 | Yes, with periodic row means removed |
| `span` | 3H/4 | Yes, with periodic row means removed |
| `slope` | 3H/4 | None |

The old [moment method](voxel-pressure-moments.md) and the new
[full-span method](../../src/voxel_material/step/refinement/pressure/subfaces.rs)
share the same exterior pressure reconstruction S and transpose T.
Take s positive on the high end of the slab and negative on the low
end. Given the fine pressure deviations p′ and the exterior cell
pressures P, the requested change since the pressure predictor is

```text
Δw = s Δt (p′ − S P) / (ρ distance).
```

A pressure field p = x y has a normal derivative varying with Y. With
an X interface the two pressure samples are 3H/4 apart. Dividing the
difference by H/4 triples the exact variation of the normal acceleration.
The [manufactured test](../../src/voxel_material/step/refinement/pressure/subfaces/span_tests.rs)
checks mixed terms on both sides of all three axes, unequal spacings
and independent gauge offsets. Only stencils away from the polynomial's
periodic discontinuity enter this test.

The `span` update uses the full distance for all three zero-mean modes
and the corresponding relaxation conductances. The mean equation
has always used 3H/4. To try it select shared two-way coupling with
positive pressure passes, then call
`flow.enable_full_span_subface_pressure()?`. This requires a single
periodic slab with full exterior fluid. A fixed mesh must use
`new_periodic_cut_slab`. Reconfiguring coupling resets the option.

## Impulse and work

For each tile the mean mass is M = 3ρAH/4. With the fine gauge aligned,
the target impulse is s Δt A (mean fine pressure − exterior pressure).
The applied impulse includes the parent projection on M and the actual
predictor correction. The new `RefinedStepReport::normal_pressure`
reports the sums in world coordinates. The existing impulse residual
accumulates differences locally before summing. Flux closure is separate.
The mean work residual sums the missing impulse times each tile's
final mean normal velocity.

One fine half volume supplies mass m = ρAH/16 per deviation. In
the full-span paired metric the exterior half volume supplies an
additional 2m per deviation. The mean already accounts for the
coarse velocity. Only the variance contributes extra energy. With
coarse tangential velocity U, the paired energy uses U − T w and adds

```text
E_extra = Σ ½ (2m) w²
W_extra = Σ (2m) (w_end − w_predictor) w_end
L_extra = Σ ½ (2m) (w_end − w_predictor)²
```

Here W uses end velocities and L is the loss from the squared
increment. The [energy observer](../../src/voxel_material/step/refinement/energy.rs)
measures the paired and stored metrics separately through the smooth
flow stages. The ordinary staggered masses used for transport and
viscosity are unchanged. In the pressure report,
`subface_pressure.coarse_deviation_work_j` measures W_extra. It is
zero for the older methods. The deviation residual work uses 3m for
`span` and m for the two controls. The following identities use signed
work including the time step.

```text
stored residual = mean residual + deviation residual + trace + extra − staggered
paired residual = stored residual + staggered − returned − extra
```

With flux return, the returned work cancels the trace and the
paired residual is the sum of the two iteration residual contributions.
For `slope` both transfer terms vanish and the trace remains in both
metrics. [Independent quadrature](../../src/voxel_material/step/refinement/periodic/span_tests.rs)
checks the kinetic energy at all four stages, the pressure work and
loss on a stretched grid with both flow directions. The [mean impulse
test](../../src/voxel_material/step/refinement/pressure_tests.rs) uses
accepted pressures and velocities and a control without a correction.

## The 16 ms bracket startup

The periodic unit cube contains the stationary
[bracket](../../examples/scenes/cut-bracket.obj). The fluid starts
at rest with ρ = 1 kg/m³, viscosity 0.001 Pa·s and acceleration
+1 m/s² along X unless specified otherwise. Each calculation advances
one uniform grid and one nested pair in lockstep. Only the fine level
supplies the nested solid load. This comparison excludes physical
inlets and outlets and supplies no experimental reference.

The [example](../../examples/voxel_interface_accuracy/pressure.rs)
borrows accepted velocities for each comparison. Peak absolute drag
difference uses all eight accepted intervals of 2 ms. The interface
velocity difference is the area-weighted RMS on the two artificial X
planes at 16 ms. Every comparison uses a uniform grid with the same
fine spacing, acceleration and time step.

| Fine voxels/m | Half mass, µN | Full span, µN | Slope, µN | Half mass, µm/s | Full span, µm/s | Slope, µm/s |
|---:|---:|---:|---:|---:|---:|---:|
| 32 | 4.326 | 47.996 | 34.798 | 224.09 | 27.10 | 20.75 |
| 48 | 11.115 | 36.487 | 24.191 | 164.57 | 18.76 | 14.51 |
| 64 | 2.591 | 13.378 | 8.639 | 109.36 | 10.75 | 8.23 |
| 80 | 4.615 | 12.210 | 7.891 | 93.65 | 9.12 | 7.21 |
| 96 | 4.673 | 10.417 | 6.679 | 80.58 | 7.90 | 6.37 |
| 112 | 2.209 | 5.775 | 3.584 | 61.69 | 6.02 | 4.72 |
| 128 | 2.426 | 5.294 | 3.320 | 55.51 | 5.40 | 4.35 |

The table uses CUDA multigrid with two passes. At 128/m the uniform
drag reached 68.38114 mN. Its change from 96/m was +329.26 µN,
considerably larger than any difference between methods at 128/m.
The full-span change reduced the interface difference by 90.3%.
Splitting each tile into mean and variation locates most of the gain.
The two RMS components fell from 3.144 and 55.420 to 2.007 and
5.018 µm/s. The interior RMS difference fell from 2.169 to
0.618 µm/s. The slope control reached 0.425 µm/s.

### Pressure pass count

At 32/m on CPU, all first steps start with the same velocity and use
the same two startup exchanges. The numbers below are signed first-step
drag differences in µN, nested minus uniform. Subsequent steps inherit
the different accepted states.

| Passes | Half mass | Full span | Slope |
|---:|---:|---:|---:|
| 1 | −51.12 | +7.85 | −15.57 |
| 2 | −4.33 | +46.39 | +33.06 |
| 16 | +26.45 | +58.36 | +40.55 |

For half mass, the change from two to sixteen passes was +30.77 µN.
At two passes the incomplete iteration partially offsets the spatial
difference. For full span, increasing the passes from two to sixteen
reduced the signed missing impulse over eight steps from 238.67 to
0.0000066 nN·s. Paired residual work fell from 0.502 to below
0.000000020 nJ. Stored residual work changed from 6.787 to 6.917 nJ.
The final interface velocity difference changed from 27.10 to
27.60 µm/s. A converged paired residual leaves both a spatial difference
and work on the stored velocities.

### Changing the time step and reversing flow

Keep the two pressure passes and the final time fixed. Reducing the
time step from 2 to 1 to 0.5 ms changed the full-span peak drag
difference from 47.996 to 47.985 to 47.978 µN at 32/m. At 64/m it
went from 13.378 to 13.427 to 13.452 µN. The respective final
interface differences changed by less than 0.06 µm/s between the
longest and shortest steps. Comparing the three methods at a single
time step produced larger changes.

With acceleration +16 and −16 m/s² the full-span peak drag differences
were 799.03 and 797.10 µN at 32/m. They fell to 219.87 and 218.87 µN
at 64/m. The corresponding final interface differences went from
428.28 and 439.22 to 170.87 and 175.50 µm/s.

The [auditor](../../tools/slab_pressure.py) checked 78 paired runs
with 816 accepted intervals. The largest discrepancy in the impulse
identity was below 8.67 × 10⁻¹⁹ N·s. The two work identities closed
within 3.42 × 10⁻²¹ J. Repeating all three baseline 32/m cases on
CPU and CUDA gave differences below 5.83 × 10⁻¹⁶ N in drag and
4.44 × 10⁻¹⁷ m/s in interface RMS. These are consistency checks.

## Smooth velocity controls

Use the [same analytic flows](voxel-cycle-transport.md#error-against-exact-velocities)
and compare the two methods with flux return. At the first step,
full span reduced the total RMS error in the rate of velocity change
in 39 of 39 CPU comparisons. These include forward, reverse and zero
translation and three time steps at 32, 64 and 128/m. Advection and
viscosity were unchanged. At 128/m with a translation speed of
+0.25 m/s and step of 1/2048 s the error fell from 0.002711 to
0.002592 m/s². Pressure error alone rose slightly in that case.

The final velocity tells a different story. Here are vector RMS
errors in µm/s against the sampled exact velocity. The vortex runs
for 128 steps to 62.5 ms on CPU. The wave runs for 16 steps to
7.8125 ms with CUDA pressure.

| Fine voxels/m | Vortex, half mass | Vortex, full span | Wave, half mass | Wave, full span |
|---:|---:|---:|---:|---:|
| 16 | 3981.31 | 3351.75 | 1320.23 | 1338.68 |
| 32 | 1059.37 | 955.63 | 495.22 | 495.81 |
| 64 | 254.87 | 246.11 | 161.95 | 160.76 |
| 128 | 64.68 | 64.82 | 47.17 | 48.13 |

At 128/m the accumulated projection work on stored velocities fell
from 26.70 to 14.23 nJ for the vortex. With 512 steps, velocity RMS
errors were 56.86 and 56.85 µm/s. The two methods are close at this
density. Neither the pressure work nor the first-step improvement
predicts which method will have lower final velocity error.

The [direct pressure calculation](voxel-pressure-modes.md) removes
time stepping and iteration error from the comparison. It tests a
possible change to the velocity masses before attempting a 3D solve.

## Repeat a sample of the study

Run from the repository root on a CUDA system with the configured
host compiler. The bracket and vortex commands below use CPU pressure.
The last command needs NumPy. Change the bracket method to `cycle`
or `slope` for the controls. Keep the final time fixed by choosing
8, 16, 32 or 64 steps after `--pressure-study`.

```sh
set -eu
cargo build --locked --release --features parallel,cuda \
    --example voxel_interface_accuracy --example voxel_vortex \
    --example voxel_oblique_wave
bin=target/release/examples
out=$(mktemp -d)
export RAYON_NUM_THREADS=3
"$bin/voxel_interface_accuracy" cpu-mg 32 2 1 --pressure-study 8 span > "$out/bracket.csv"
python3 -B tools/slab_pressure.py "$out/bracket.csv" > "$out/pressure.csv"
RAYON_NUM_THREADS=2 "$bin/voxel_vortex" cpu-mg 32 128 span 2 > "$out/vortex.csv"
RAYON_NUM_THREADS=2 "$bin/voxel_vortex" cpu-mg 32 128 span 2 --rates -0.25 > "$out/first.csv"
"$bin/voxel_oblique_wave" cuda-mg 32 span > "$out/wave.csv"
python3 -B tools/vortex_decay.py "$out/vortex.csv" > "$out/summary.csv"
python3 -B tools/vortex_rates.py "$out/first.csv" > "$out/rates.csv"
python3 -B tools/oblique_wave.py "$out/wave.csv" > "$out/waves.csv"
OPENBLAS_NUM_THREADS=1 python3 -B tools/slab_pressure_modes.py > "$out/modes.csv"
echo "$out"
```
