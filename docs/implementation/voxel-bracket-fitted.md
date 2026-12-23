# Transient drag on a three-dimensional bracket

**The standard wall rule substantially underestimates the early drag on
this part at 128³.** During the 6 ms after the inlet reaches its target
speed, the surface force averages 32.40 mN. An independent calculation
with grid planes on the actual walls gives a momentum reaction of
74.21 mN. Refining the fluid along the walls brings the surface estimate
to 68.46 mN at 128³ and 73.31 mN at 256³. The refined treatment is
experimental.

These figures describe a single unsteady laminar flow. The numerical
comparison gives no certified error bound or experimental validation.
The inlet is constant during the hold, while the boundary layers and
pressure field continue to evolve. The mean hold force is distinct from
the steady drag, the peak stress and the total startup impulse.

## Test conditions

Use the fixed [bracket](../../examples/scenes/cut-bracket.obj) in a
1 m cube. The solid covers 0.21 to 0.79 m in X and Y except where
both exceed 0.42 m. It spans Z from 0.28 to 0.72 m. Its volume is
0.08778 m³. The fluid starts at rest with density 1 kg/m³, dynamic
viscosity 0.001 Pa·s and zero gravity. The bracket has no slip.
The lateral boundaries have free slip. The X outlet has zero gauge
pressure. The inlet prescribes uniform axial speed
`U = 0.1 s²(3 − 2s)` m/s with `s = min(t / 0.006, 1)` for time in
seconds. The opening model uses zero incoming transverse velocity,
natural tangential stress and extrapolated transverse outlet velocity.

The [voxel driver](../../examples/voxel_wall_refinement.rs) uses
centered momentum transport with [interval-mean inlet flux](voxel-integrated-inlet.md).
All runs end at 12 ms with an accepted boundary at 6 ms. Each time
average weights by the accepted duration. For history comparisons,
[the comparison tool](../../tools/bracket_load_validation.py) integrates
the overlap of the two clocks, treating each reference interval as
piecewise constant and checking each impulse.

## What improves with voxel density?

The table gives mean X forces in mN during the hold. Surface drag sums
pressure and viscous force. Momentum drag follows from the change in
fluid momentum and the exchanges through the openings. Both net
estimates are compared with the fitted momentum balance. Pressure and
shear use their respective fitted surface values.

| Wall treatment | Grid | Steps | Pressure | Shear | Surface drag | Momentum drag | Surface vs fitted momentum |
|---|---:|---:|---:|---:|---:|---:|---:|
| Fitted reference | 72 × 72 × 24 half | 768 | 42.337 | 31.610 | 73.947 | 74.209 | −0.35% |
| Default | 96³ | 12 | 20.078 | 12.000 | 32.078 | 31.874 | −56.77% |
| Default | 128³ | 12 | 20.517 | 11.882 | 32.399 | 33.019 | −56.34% |
| Planar | 96³ | 12 | 32.636 | 27.582 | 60.217 | 59.918 | −18.85% |
| Planar | 128³ | 12 | 41.344 | 35.387 | 76.730 | 76.945 | +3.40% |
| Wall strips | 96³ | 26 | 33.648 | 30.124 | 63.772 | 63.507 | −14.06% |
| Wall strips | 128³ | 26 | 37.121 | 31.334 | 68.455 | 68.752 | −7.75% |
| Wall strips | 192³ | 26 | 39.577 | 31.663 | 71.240 | 70.819 | −4.00% |
| Wall strips | 256³ | 26 | 41.272 | 32.036 | 73.308 | 73.290 | −1.21% |

The [wall strips](voxel-pressure-balance.md#four-grids-on-the-same-clock)
come from the earlier series with acceleration forcing, 7.8125 mm depth
and 3,072 nominal layers per metre. The total moves closer at every
tested density. At 256³ the pressure difference is −2.52% and the shear
difference is +1.35%. At 128³ planar traction gives a smaller total
difference than the strips, yet its shear is 11.95% high and the strips
are 0.87% low. Comparing methods at different step counts also includes
time discretization error.

### Keeping all eight wall planes at matching positions within cells

Each bracket coordinate in metres is an integer number of centimetres.
Adding 100 voxels per metre leaves every fractional plane position
unchanged. The 100³ and 200³ grids align exactly. Compare each pair
at a common step count. Power is the time average of explicit viscous
loss on the bracket, in mW.

| Grids | Default drag (mN) | Default power (mW) | Planar drag (mN) | Planar power (mW) |
|---|---:|---:|---:|---:|
| 32³ → 132³ | 10.37 → 32.95 | 0.437 → 2.012 | 24.67 → 81.80 | 1.855 → 5.456 |
| 64³ → 164³ | 20.47 → 44.70 | 1.254 → 2.900 | 43.63 → 84.23 | 3.429 → 5.105 |
| 100³ → 200³ | 51.86 → 77.87 | 3.780 → 4.560 | 62.63 → 81.59 | 4.447 → 4.015 |

Both treatments reduce the absolute net discrepancy across all three
pairs. The planar method overshoots on each finer grid. The 200³
planar run shortened its first requested 1 ms step, so the aligned
planar pair uses 14 equal intervals. All other pairs use 12. Repeating
the 32³, 64³, 132³ and 164³ runs with 24 intervals changed mean hold
drag by at most 0.170 mN for the default rule and 0.616 mN for planar
traction. This is small relative to the measured spatial changes.

### Which walls account for the missing force?

At 128³ the largest deficit occurs on broad faces. These differences
subtract fitted **surface** loads over identical physical areas. The
four signed differences therefore sum to the surface gap. The net
comparison in the first table also includes the reference's 0.262 mN
difference between the two ways to calculate drag.

| Region | Default pressure Δ (mN) | Default shear Δ (mN) | Default drag Δ (mN) | Planar drag Δ (mN) | Default / planar loss (mW) |
|---|---:|---:|---:|---:|---:|
| Face interiors | −15.715 | −12.399 | −28.114 | +3.739 | 1.143 / 2.823 |
| Convex edges | −5.478 | −6.554 | −12.032 | −0.700 | 0.786 / 2.149 |
| Reentrant corner | −0.189 | −0.190 | −0.379 | −0.087 | 0.051 / 0.096 |
| Convex vertices | −0.438 | −0.585 | −1.023 | −0.168 | 0.054 / 0.152 |

The [geometric split](../../tools/bracket_edge_regions.py) uses a
31.25 mm band in the maximum coordinate distance. The reentrant line
includes both endpoints. Each clipped face within a voxel has uniform
force and power per area for this allocation. The [fitted integration](../../tools/bracket_fitted_regions.py)
uses the same bands. Summing absolute differences over all eight faces
and four regions gives 6.902 mN for planar traction, compared with a
signed difference of +2.784 mN. Local errors can cancel.

For wall strips the same sum of absolute differences falls from 11.106
to 6.134, 3.342 and 1.504 mN at 96³, 128³, 192³ and 256³. Thus the
improvement with density also appears within the wall regions. At
256³ the upstream face alone contributes −0.824 mN of the −1.065 mN
pressure difference. All five faces carrying streamwise shear contribute
positive differences totalling +0.426 mN. By region, convex edges now
give the largest net deficit at −0.429 mN.

The [patch audit](../../tools/bracket_power.py) checks areas, complete
coverage, clocks, flow balance, forces and nonnegative power against the
explicit viscous budget. Power measures the loss through the wall shear
operator before the diffusion update. Bulk strain, external boundaries
and implicit wall strips are excluded. A stationary solid does no
mechanical work through its own motion. Neither the implicit series nor
the fitted reference supplies a comparable per-patch power history.

## Independent calculation and its limits

The [reference solver](../../tools/bracket_fitted_flow.py) advances
incompressible flow independently of the Rust pressure, transport and
wall implementations. Its [graded mesh](../../tools/bracket_fitted_reference.py)
places planes on the solid, grows cell widths geometrically away from
those planes and reflects the lower half across Z = 0.5 m. It reads
no voxel pressure, velocity or load. The symmetry assumption excludes
antisymmetric flow.

Pressure is cell-centred. Velocities occupy faces with dual volumes
formed from the adjoining half cells. Explicit midpoint advances the
centered transport and symmetric viscous stress. Each cross derivative
uses quarter volumes where two open faces meet. A wall derivative
spans the half fluid cell to the no-slip boundary. Both stages solve
a seven-point pressure system, separating the harmonic response to
prescribed acceleration from the remaining projection.

For this unit duct, incompressibility gives total X momentum equal
numerically to the inlet speed. The discrete momentum reaction integrates
inlet pressure, the prescribed half-cell acceleration and incoming
minus outgoing momentum flux, then subtracts the rate of change of fluid
momentum. The first free control volume receives flux at half the first
cell width. Using the exterior inlet trace instead gives 74.171 mN.
The discrete reaction also equals cell pressure force plus tangential
wall shear plus the reaction on constrained normal faces. The latter
contributes 0.465 mN. Extrapolating pressure linearly to the wall gives
the separate surface estimate.

### Reference sensitivity

The primary grid uses 103,680 wet cells in the half domain and a
0.5 mm first cell. Decreasing the first width at a fixed band count
coarsens the interior. The table separates this tradeoff from adding
cells within each band.

| Cells per band | First width (mm) | Steps | Hold momentum (mN) | Hold pressure (mN) | Hold shear (mN) |
|---:|---:|---:|---:|---:|---:|
| 10 | 1 | 192 | 74.621 | 42.470 | 31.771 |
| 12 | 1 | 192 | 74.737 | 42.385 | 31.975 |
| 8 | 0.5 | 768 | 74.246 | 42.934 | 31.043 |
| 10 | 0.5 | 768 | 74.152 | 42.501 | 31.387 |
| 12 | 0.5 | 768 | 74.209 | 42.337 | 31.610 |
| 8 | 0.25 | 3072 | 73.686 | 42.985 | 30.513 |
| 10 | 0.25 | 3072 | 74.086 | 42.724 | 31.177 |

At six cells per band and 0.5 mm, doubling 768 to 1,536 intervals
changed hold drag by 0.000053 mN or less. At eight and 1 mm, doubling
192 to 384 changed it by less than 0.00052 mN. These checks give no
formal bound on spatial error.

**Use care during the ramp.** The primary mean momentum drag is
3.236970 N. Its pressure response to unit acceleration is
0.188654 m³, above the [independent variational interval](voxel-inlet-inertia.md)
of 0.186754 to 0.186757 m³. The difference from the interval midpoint
contributes approximately +31.64 mN at mean acceleration 0.1/0.006
m/s². This term vanishes during the hold. The comparison retains the
raw reference throughout. Correcting that one term would leave errors
in the rest of the flow.

## Reproduce a comparison

Run from the repository root with Python 3, NumPy and SciPy. The larger
optional grids above 105,000 wet cells also use PyAMG. Use a fresh
directory for each run. The following commands compare a small CPU
case with a short reference calculation.

```sh
out=$(mktemp -d)
cargo run --locked --release --features parallel --example voxel_wall_refinement -- \
  cpu-mg 32 uniform --inlet=0.1 --ramp-s=0.006 --integrated-inlet \
  --steps=12 --end-time=0.012 --history-csv="$out/run.history.csv" \
  --budget-csv="$out/run.budget.csv" --patch-work-csv="$out/run.patches.csv" \
  --viscous-csv="$out/run.viscous.csv"
OPENBLAS_NUM_THREADS=1 python3 -B tools/bracket_fitted_reference.py 4 4 24 \
  --fields "$out/ref.npz" > "$out/ref.json"
python3 -B tools/bracket_load_validation.py "$out/ref.json" \
  "$out/run.patches.csv" > "$out/comparison.json"
```

Use `12 0.5 768` for the primary reference. For the main voxel
series use `--features cuda,parallel` and replace `cpu-mg 32` with
`cuda-mg 128` or another listed edge. Add `--planar-traction` for the
second explicit method. Pass `--strips DIR` to the comparison tool
for a [26-step wall-strip export](voxel-pressure-balance.md#four-grids-on-the-same-clock).
Include `patches.csv` in that directory to recover local strip loads.
The raw patch file, history, viscous and budget exports must share a
prefix. Use either `--patch-work-csv` or `--patch-loads-csv`. Only the
former supplies the dissipated power needed here.
