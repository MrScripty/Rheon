# Three-cell momentum exchange on a periodic slab

**The new exchange improved smooth-flow velocity accuracy. It barely
changed drag on the bracket.** At 128 voxels/m it cut the vortex RMS
error by 83% and the 3D wave error by 45% against the reference slab.
Both uniform 64/m controls still gave lower RMS errors than the 128/m
slab in these two comparisons. Keep the method experimental. Desktop
and solver defaults are unchanged.

## What changes in the solver

The [earlier study](voxel-tangential-transport.md) derived a three-cell
correction in one dimension. The new `cycle` option applies the correction
to the two tangential velocity components during all three stages of
centered SSPRK3. Each exchange reads the immutable stage velocities and
uses a single signed mass rate. The mass flux itself stays unchanged.

For a shared half tile, A is the nearest exterior coarse sample, B is
the adjacent fine sample and C is the next exterior sample, wrapping
through the periodic seam if necessary. Let P interpolate the coarse
layer to the transverse coordinates of B. Along the velocity axis it
selects the aligned endpoint or averages two endpoints. In the other
transverse direction it adds ±1/8 of the difference between neighbours.
Write e for a unit coordinate vector and m for the signed rate out of
the fine region. The [interface rule](../../src/voxel_material/transport/reflux/trace.rs)
adds the following momentum rate to the midpoint update.

```text
p = e_A − e_B
q = (e_A − e_C)/8 + (Pᵀ − e_A)/2
ΔF = m (p qᵀ − q pᵀ) u
```

The speed carried across the interface changes by qᵀu. Returning the
transpose term to the sampled velocities closes the exchange. Both
vectors sum to zero, so the added force sums to zero and vanishes for
constant velocity. Its dot product with the current velocity is zero
even when adjacent half tiles carry opposite flows.

For [exterior coarse triples](../../src/voxel_material/transport/reflux/cycle.rs)
with both neighbours outside the slab, use the mean of the two signed
normal rates oriented along the positive axis. Multiply that rate by
3/32 and by (u_R − u_C, u_L − u_R, u_C − u_L) in left, centre, right
order. This is the interior coarse coefficient from the same derivation.
No correction is needed on all-fine triples. These are instantaneous
properties of the added transport term. Time integration, viscosity,
pressure and boundary forcing also affect energy.

### Signed flow and stability

The [ring tests](../../src/voxel_material/step/refinement/periodic/trace_tests.rs)
compare the solver with an independent 12-layer matrix in each orientation.
At 16/m and fine Courant number 0.25 the shear wave RMS error fell by
more than a factor of four at both half and full transit against midpoint
transport. The [counterflow test](../../src/voxel_material/step/refinement/periodic/cycle_tests.rs)
puts −1/64 and +3/64 m/s on neighbouring child rows of one tile.
It recovers the local ramp derivative from three step sizes and checks
momentum, power, rotation and cancellation.

The [independent matrix](../../tools/slab_counterflow.py) advances one
spanwise component with prescribed normal flow varying across the slab.
It sums the signed rates of fine strips sharing a coarse unknown before
mass scaling. Test both smooth reversal and alternating opposite signs
at 16, 24 and 32/m. At fine Courant number 0.5 the largest one-step
gain in the mass norm was one to roundoff for the three-cell exchange.
The symmetric defect was zero and the largest absolute row sum of the
scaled generator times Δt was 0.575 or less. Direct interpolation
reached a gain of 1.133. These frozen transport tests cannot establish
stability of the coupled 3D equations.

## Error against exact velocities

Use the [analytic solutions](voxel-viscous-decay.md) and the
[previous controls](voxel-tangential-transport.md#comparison).
The fine grid occupies the middle half of X. All slabs have shared
viscosity, zero-mean pressure transfer and two additional pressure
passes. Reference uses midpoint transport and linear shear. Direct,
balanced and three-cell use cubic shear. CPU and CUDA refer to the
pressure backend. The refinement exchange runs on the host.

### Translating vortex

Vector RMS velocity error in mm/s at 62.5 ms, with 128 equal steps
on CPU. N is the fine density along X and Y. The flow is invariant in Z
with eight fine layers. The uniform column uses the row's density.

| N per m | Uniform | Reference | Direct | Balanced | Three-cell |
|---:|---:|---:|---:|---:|---:|
| 16 | 0.86576 | 6.95463 | 4.13167 | 4.81381 | 3.98131 |
| 24 | 0.38757 | 4.42143 | 1.93544 | 2.33473 | 1.85650 |
| 32 | 0.21911 | 3.25014 | 1.10745 | 1.41604 | 1.05937 |
| 48 | 0.10011 | 2.01013 | 0.49035 | 0.74324 | 0.46623 |
| 64 | 0.06078 | 1.33173 | 0.26789 | 0.49577 | 0.25487 |
| 96 | 0.03744 | 0.66309 | 0.11303 | 0.29035 | 0.10940 |
| 128 | 0.03223 | 0.37961 | 0.06571 | 0.19586 | 0.06468 |

At 128/m the maximum error was slightly higher with three-cell
transport than with direct interpolation, 0.297 versus 0.266 mm/s.
Holding the final time fixed and increasing the steps to 256 and 512
reduced three-cell RMS error to 0.05863 and 0.05686 mm/s. Uniform
128/m reached 0.01970 and 0.01523 mm/s. Uniform 64/m reached 0.05597
and 0.05494 mm/s.

### Oblique wave

Vector RMS velocity error in µm/s after 16 steps of 1/2048 s with
CUDA multigrid. Here N applies to all three directions.

| N per m | Uniform | Reference | Direct | Balanced | Three-cell |
|---:|---:|---:|---:|---:|---:|
| 16 | 576.93 | 1479.30 | 1424.01 | 1460.07 | 1320.23 |
| 32 | 157.47 | 612.43 | 545.48 | 561.98 | 495.22 |
| 64 | 40.11 | 234.17 | 174.68 | 181.22 | 161.95 |
| 128 | 9.95 | 85.80 | 50.54 | 54.23 | 47.17 |

At 128/m the wave slab used about 62.5% of the uniform 128³ device
array storage. That comparison excludes other memory and gives no
timing advantage by itself.

### First-step error and pressure work

Across 39 matched CPU cases, three-cell transport reduced the first-step
vector rate error in all 39 against the reference, 33 against balanced
and seven against direct. The tests use −0.25, 0 and +0.25 m/s mean
speeds on all seven densities and two extra step sizes at 32, 64 and
128/m. The Y transport error fell in all 39 against balanced.

In X at 128/m and +0.25 m/s, the RMS errors in the transport,
viscous and pressure rates were 0.03319, 0.00511 and 0.02846 m/s²
at Δt = 1/2048 s. Their signed fields largely cancel, leaving
0.000990 m/s² in X and 0.002711 m/s² over all components. At
1/32768 s the transport and pressure terms rose to 0.03375 and
0.03339 m/s² while their total with viscosity fell to 0.000888 m/s²
in X. A small final velocity discrepancy can hide large opposing terms.

Across 90 histories and 16,640 accepted steps the largest discrepancy
in either pressure work identity was below 1.88 × 10⁻¹⁶ J per step.
The largest accumulated energy discrepancy was below 2.07 × 10⁻¹⁴ J.
At 128/m over 128 steps the three-cell slab still accumulated 26.70 nJ
of pressure work on stored velocities and 14.10 nJ on paired velocities.

## Fixed bracket in a periodic box

The [comparison](../../examples/voxel_interface_accuracy.rs) starts from
rest with the [bracket](../../examples/scenes/cut-bracket.obj) in a
periodic unit cube. Use density 1 kg/m³, dynamic viscosity 0.001 Pa·s,
acceleration +1 m/s² along X and eight steps of 2 ms. The fixed slab
spans Y and Z and pads the wall by N/16 parent cells in X. It uses a
parent at N/2 per metre and one fine grid at N per metre. At N = 128
the two grids store 64³ + 108 × 128² cells, 96.875% of the uniform
cell count. The comparison also retains eight uniform velocity snapshots.
This setup offers little room to save memory.

Each row compares the three-cell solution with the same-density uniform
solution at 16 ms using CUDA multigrid and two pressure passes. Drag is
the sum of pressure and viscous X force on the part. Δ is slab minus
uniform. Interior RMS uses the wet dual volumes of active fine velocity
samples, excluding the two artificial normal planes. Periodic duplicates
count once. Interface RMS uses open face area on those planes.

| Fine voxels/m | Uniform drag (mN) | Δ drag (µN) | Interior RMS (µm/s) | Interface RMS (µm/s) |
|---:|---:|---:|---:|---:|
| 32 | 65.83140 | −2.693 | 17.344 | 224.09 |
| 48 | 65.80336 | +10.947 | 10.571 | 164.57 |
| 64 | 66.92080 | +2.455 | 5.870 | 109.36 |
| 80 | 67.09660 | +4.606 | 4.575 | 93.65 |
| 96 | 68.05188 | +4.673 | 3.641 | 80.58 |
| 112 | 68.19736 | +2.209 | 2.540 | 61.69 |
| 128 | 68.38114 | +2.426 | 2.169 | 55.51 |

Velocity differences decreased with every increase in density. Drag
differences varied in sign and size. Holding cubic shear fixed and
switching midpoint to three-cell transport changed final 128/m drag
by only +0.000388 µN. The uniform 96³ to 128³ change was +329.258 µN,
about 136 times the difference between the two 128/m methods. A close
match at one resolution supplies no physical uncertainty bound. This
short periodic startup is separate from the [open-flow hold test](voxel-wall-forcing.md).

### Sensitivity to pressure passes

At +1 m/s² the smallest peak absolute drag difference over eight
samples occurred at two additional passes. One pass gave closer final
velocities. The uniform solution and the time step stayed fixed.

| Passes | Peak Δ drag at 32/m (µN) | Peak Δ drag at 64/m (µN) | Interface at 32/m (µm/s) | Interface at 64/m (µm/s) |
|---:|---:|---:|---:|---:|
| 1 | 57.20 | 11.87 | 100.74 | 46.80 |
| 2 | 4.33 | 2.59 | 224.09 | 109.36 |
| 4 | 20.04 | 10.42 | 308.32 | 150.60 |
| 8 | 26.14 | 12.45 | 329.71 | 160.85 |

With two passes at +16 and −16 m/s², the peak absolute drag difference
was 69.22 µN in both directions at 32/m. It fell to 41.41 and 41.44 µN
at 64/m. Separate the remaining pressure iteration error from the
discretization of the normal momentum equation before choosing a pass
count. The [pressure study](voxel-pressure-span.md) repeats the
comparison at matched final time with smaller steps and measures the
work residual and load history as well as velocity.

## Scope and reproduction

Use the [periodic cut slab](../../src/voxel_material/step/refinement/periodic.rs)
only with a stationary resolved cut mesh, one pure fluid, centered
transport, periodic boundaries and no local subcycling. Both ends must
leave exterior parent cells and full fine layers clear of the wall.
The block cannot grow. The unforced energy observer remains limited to
the smooth solid-free cases. This study does not validate wall stresses,
turbulent flow, mixed phases or moving geometry.

The 21 matching CPU and CUDA vortex histories differed in RMS velocity
error by at most 9.18 × 10⁻¹⁷ m/s. In 21 paired first-step profiles the
maximum difference in plane total RMS was below 8.67 × 10⁻¹⁴ m/s².
The largest drag difference between backends at 32/m was below
4.58 × 10⁻¹⁶ N across all three bracket methods.

Run from the repository root with Bash and Python 3.11 or newer.
NumPy is needed for the two matrix checks. For a CPU-only bracket
or vortex build, use the parallel feature alone and omit the wave.

```sh
out=$(mktemp -d)
cargo build --locked --release --features parallel,cuda \
    --example voxel_vortex --example voxel_oblique_wave \
    --example voxel_interface_accuracy
bin=target/release/examples
"$bin/voxel_vortex" cpu-mg 32 128 cycle 2 > "$out/vortex.csv"
"$bin/voxel_vortex" cpu-mg 32 128 cycle 2 --rates -0.25 > "$out/rates.csv"
"$bin/voxel_oblique_wave" cuda-mg 32 cycle > "$out/wave.csv"
"$bin/voxel_interface_accuracy" cpu-mg 32 2 1 --periodic-slab > "$out/bracket.csv"
python3 -B tools/vortex_decay.py "$out/vortex.csv"
python3 -B tools/vortex_rates.py "$out/rates.csv"
python3 -B tools/oblique_wave.py "$out/wave.csv"
python3 -B tools/bracket_moment.py --periodic-slab "$out/bracket.csv"
export OPENBLAS_NUM_THREADS=1
python3 -B tools/periodic_shear_modes.py > "$out/shear.csv"
python3 -B tools/slab_counterflow.py > "$out/counterflow.csv"
```

For the periodic bracket the numeric arguments are fine density, passes
and signed acceleration in m/s². Each run emits 24 rows covering
`zero-mean`, `cubic` and `cycle`. Omitting the flag selects the existing
open-flow study with a different clock and pressure comparison.
