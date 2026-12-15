# Matching pressure response across a 2:1 grid change

**Keep the option experimental.** At 128 voxels/m on a fixed periodic
bracket, changing the pressure mass reduced the peak drag difference
from the uniform grid from 5.29 to 1.56 µN. It slightly increased the
velocity difference at the interface. In a translating vortex the
final RMS error increased by 2.9%. The uniform grid itself still
changes with resolution. These comparisons do not establish accuracy
against a physical part.

## How the update works

Start with the [full-span equations](voxel-pressure-span.md). They use
the shared normal mean, the four normal deviations w and a tangential
return T w with zero mean on each periodic row. In the paired velocity
coordinates, subtract T w from the stored exterior tangential velocity.
The mean normal velocity keeps its full change. Write D for the diagonal
mass in these coordinates. In the exterior, each link has the mass of a
coarse cell m = ρV, except for the two interface means with 3m/4.
The new mass is M = D − L. Each edge of L exchanges equal and opposite
impulses between two samples of the same component.

| Component relative to the slab | Pairs on the exterior coarse grid | Edge weight |
|---|---|---:|
| Normal | The two normal faces of each exterior coarse cell | m/8 |
| Either tangent | Neighbours along its own periodic axis | m/16 |
| Either tangent | Neighbours across the slab normal, including the periodic seam | m/16 |

Each undirected edge contributes its weight times the squared velocity
difference to the quadratic form of L. The exterior stops at the fine
region. There is no edge across the fine interior. Unlisted velocities
retain the full-span mass. Constants give zero exchange. From
`(a − b)² ≤ 2(a² + b²)` and the edge counts, twice the incident weight
at every sample is at most half its diagonal mass. At an interface mean
there is only one edge of weight m/8. Thus `D/2 ≤ M ≤ D` as quadratic
forms. This proves positivity for this mass and geometry. It gives no
stability guarantee for a complete time step.

The [Rust implementation](../../src/voxel_material/step/refinement/pressure/matched.rs)
uses the existing pair of pressure solves on each pass. If δ is the
last projected change since the pressure predictor, form D⁻¹Lδ in
paired coordinates. Rebuild the velocity from the predictor, direct
interface corrections and this exchange before projecting again.
Tangential increments exclude the direct T Δw contribution. The fixed
point uses M. A finite pass count leaves a measurable difference
between the applied exchange and the target computed from the final
increment. The implementation reuses centered transport scratch.

Select `enable_matched_subface_pressure()?` instead of
`enable_full_span_subface_pressure()?` on a homogeneous periodic slab
with centered momentum, shared two-way coupling and positive pressure
passes. A fixed solid requires `new_periodic_cut_slab` and fluid at
both slab ends. Changing the coupling resets the option. The examples
select it with `matched`. The usual pressure and desktop defaults stay
unchanged.

## Impulse and kinetic energy

`RefinedStepReport::matched_pressure` gives the net world impulse,
largest remaining exchange speed, applied work on both velocity fields
and target work on the paired field. The existing `normal_pressure`
accounts for the shared normal impulse separately. The bracket CSV adds
`mass_stored_j`, `mass_paired_j`, `mass_target_j`, `mass_max_m_s` and
`mass_net_ns` in this mode. The last value is the largest absolute net
component. The [reader](../../tools/slab_pressure.py) checks the two
work identities with the same sign convention as the full-span study.

```text
stored residual = mean + subface residual + trace + extra − staggered − mass_stored
paired residual = mean + subface residual + mass_target − mass_paired
```

For paired kinetic energy subtract half the edge sum at each sampled
stage. For the projection loss use the same subtraction on the velocity
increment. The [observer](../../src/voxel_material/step/refinement/energy.rs)
and [independent checks](../../src/voxel_material/step/refinement/periodic/span_tests.rs)
cover the stored and paired descriptions. A small signed work total can
include cancellation. The separate [cut-wall study](voxel-wet-mass.md)
concerns velocity masses at solids on a single grid.

## Independent pressure calculation

The [3D calculation](../../tools/slab_pressure_modes_3d.py) extends the
[planar study](voxel-pressure-modes.md) to both transverse directions.
The periodic unit cube contains a fine slab over the middle half of X.
Each transverse harmonic has four fine samples per coarse tile. Exact
volume averages of pressure and face averages of its gradient give
the reference. At density 1 kg/m³ the imposed acceleration should
cancel exactly after pressure projection. The direct solve removes
iteration error from the comparison.

Six methods, seven densities from 16 to 128/m and 38 harmonics gave
1,596 solves. On the 84 oblique cases, matched pressure lowered RMS
pressure error relative to each of half mass, slope and full span in
all 84. It reduced RMS acceleration against full span in 81 and
against slope in 70. The uniform fine grid gave lower acceleration
error in all 84. At (3,3,3) with 16, 24 and 32/m the remaining
acceleration exceeded full span by up to 17.4%. The corresponding
short planar waves also remain adverse.

The [solver tests](../../src/voxel_material/step/refinement/pressure/matched/tests.rs)
inject the averaged gradient into the real slab projection. They cover
(2,−1,3) at 16/m with 48 passes and both methods on (3,3,3) with 64
passes, rotating the normal through X, Y and Z at 16, 24 and 32/m.
Across these seven comparisons the largest discrepancies in RMS errors
were 5.75 × 10⁻¹² m/s² and 2.71 × 10⁻¹³ Pa. This checks the converged
response. It does not establish that two passes suffice.

## Fixed bracket over 16 ms

Use the [periodic bracket](voxel-cycle-transport.md#fixed-bracket-in-a-periodic-box)
with the same material, mesh, startup and transport as the full-span
study. The parent has N/2 voxels/m. The slab and uniform reference
have N voxels/m. The following runs used CUDA multigrid, two pressure
passes, acceleration +1 m/s² along X and eight steps of 2 ms. Drag
includes viscous force. Peak means the maximum absolute difference
over accepted steps. Velocity columns give final RMS differences.

| N per metre | Matched peak drag, µN | Matched interior, µm/s | Matched interface, µm/s |
|---:|---:|---:|---:|
| 32 | 16.840 | 2.470 | 21.485 |
| 48 | 11.586 | 1.582 | 16.056 |
| 64 | 3.831 | 0.732 | 10.261 |
| 80 | 3.812 | 0.594 | 8.808 |
| 96 | 3.225 | 0.479 | 7.739 |
| 112 | 1.619 | 0.312 | 6.088 |
| 128 | 1.557 | 0.270 | 5.462 |

At 128/m the full-span interior and interface results were 0.618 and
5.404 µm/s. Matching improved the interface mean from 2.007 to
0.602 µm/s while increasing the variation from 5.018 to 5.429 µm/s.
Half mass gave peak drag differences of 4.326 µN at 32/m and 2.426 µN
at 128/m. The ranking changes with resolution. **Uniform final drag
changed by 329.3 µN from 96³ to 128³**, over 200 times the matched
difference at 128/m. Closeness to one reference grid says little
about the absolute physical error.

Changing only the step to 0.5 ms gave matched peak differences of
16.790 and 3.883 µN at 32 and 64/m. At 2 ms and +16 m/s² the
corresponding results were 292.09 and 64.69 µN. With −16 m/s² they
were 304.37 and 68.09 µN.

| CPU at 32/m | Peak drag, µN | Interface, µm/s | Missing mean impulse, nN·s | Stored residual, nJ | Paired residual, nJ |
|---:|---:|---:|---:|---:|---:|
| 1 pass | 36.061 | 55.74 | 1465.19 | 4.096 | 3.985 |
| 2 passes | 16.840 | 21.49 | 183.09 | 1.531 | 0.146 |
| 16 passes | 26.829 | 15.37 | 0.0000072 | 2.083 | 0.000000024 |

The impulse and work entries sum signed values over the run. At 64/m
on CUDA the peak differences were 11.05, 3.83 and 7.17 µN for one,
two and eight passes. Incomplete iteration can offset spatial error.
Across the matched bracket runs, the largest net exchanged impulse
component was 4.24 × 10⁻²⁰ N·s, peak divergence was below 3.05 × 10⁻⁹
s⁻¹ and peak flux mismatch was below 7.60 × 10⁻¹⁹ m³/s.

## Smooth flow and cost

In the translating vortex, the initial total rate error fell in 36 of
39 CPU comparisons against full span. At 128/m and +0.25 m/s it fell
from 0.002592 to 0.002534 m/s² for a step of 1/2048 s. After 128 steps
to 62.5 ms at two passes the RMS speed error rose from 64.82 to
66.71 µm/s. At 512 steps it rose from 56.85 to 58.86 µm/s. With
128 steps and eight passes, paired projection work fell to about
0.0018 nJ for both methods. The RMS errors remained 64.75 and
66.58 µm/s. In the oblique 128³ wave at 7.8125 ms, RMS error fell from
48.13 to 47.53 µm/s. Half mass gave 47.17 µm/s.

For timing, repeat full span, matched, matched and full span with a
fresh uniform control in each run. The matched slab took 1.78–1.83
times the uniform time on CPU at 32/m and 2.24–2.25 times on CUDA
at 128/m. Full span took 1.83–2.06 and 2.09–2.12 times respectively.
The matched CUDA slab took 51.27 and 52.14 seconds for eight steps.
The large slab stores 96.875% as many cells as the uniform box and
requires repeated solves. Other jobs ran concurrently. These trials
show no speed advantage from refinement in this case.

## Repeat selected checks

Use the repository root with CUDA configured. The direct calculation
uses NumPy. The CPU examples also run with the parallel feature alone.

```sh
cargo build --locked --release --features parallel,cuda \
    --example voxel_interface_accuracy --example voxel_vortex --example voxel_oblique_wave
bin=target/release/examples
out=$(mktemp -d)
export RAYON_NUM_THREADS=3 OPENBLAS_NUM_THREADS=1
"$bin/voxel_interface_accuracy" cpu-mg 32 2 1 --pressure-study 8 matched > "$out/bracket.csv"
python3 -B tools/slab_pressure.py "$out/bracket.csv" > "$out/pressure.csv"
RAYON_NUM_THREADS=2 "$bin/voxel_vortex" cpu-mg 32 128 matched 2 > "$out/vortex.csv"
RAYON_NUM_THREADS=2 "$bin/voxel_vortex" cpu-mg 32 128 matched 2 --rates -0.25 > "$out/first.csv"
"$bin/voxel_oblique_wave" cuda-mg 32 matched > "$out/wave.csv"
python3 -B tools/vortex_decay.py "$out/vortex.csv" > "$out/summary.csv"
python3 -B tools/vortex_rates.py "$out/first.csv" > "$out/rates.csv"
python3 -B tools/oblique_wave.py "$out/wave.csv" > "$out/waves.csv"
python3 -B tools/slab_pressure_modes_3d.py > "$out/modes.csv"
cargo test --locked --features cuda,parallel --release --lib pressure::matched \
    -- --include-ignored --nocapture --test-threads=1
```
