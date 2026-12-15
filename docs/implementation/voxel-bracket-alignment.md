# Grid alignment and wall resolution on the open bracket

**A small change in total drag can hide opposing errors in pressure and
shear.** At 128³, moving the bracket half a cell along Y changes the
mean hold drag by only 0.025 mN relative to the clearance control.
Pressure falls and shear rises. At 96³ the same fractional shift
changes drag by 4.231 mN in the same direction as both components.

Two questions need different experiments.

- Moving the **3D bracket** on a fixed grid measures sensitivity to
  placement, including the pressure response and the effect of corners.
  Whole-cell shifts provide controls for the change in physical clearance.
- An **isolated viscous layer** allows spacing and wall alignment to
  vary independently. It has an exact shear history. It omits normal
  pressure, the wake, edge effects and flow redistribution.

The [original grid comparison](voxel-bracket-faces.md) found a
16.513 mN increase in mean hold drag from 96³ to 128³ with experimental
planar traction. Changing the wall placement accounts for some sensitivity
but neither experiment establishes an engineering error bound.

## Run the placement study

Use Bash from the repository root. This small CPU example compares two
grids and five bracket positions on one axis. Open the printed HTML file
and select **Quantity** to inspect the pressure and shear separately.
The interactive report and CSV are generated together.

```bash
set -e
cargo build --locked --release --no-default-features --example voxel_wall_refinement
exe=target/release/examples/voxel_wall_refinement
out=$(mktemp -d)
for n in 12 16; do
    for y in -1 -0.5 0 0.5 1; do
        name="$out/grid${n}y$y"
        "$exe" cpu-mg "$n" uniform --translate-cells="0,$y,0" \
            --inlet=.1 --ramp-s=.006 --integrated-inlet --planar-traction \
            --steps=12 --end-time=.012 --viscous-csv="$name.viscous.csv" \
            --history-csv="$name.history.csv" --budget-csv="$name.budget.csv" \
            --patch-loads-csv="$name.patches.csv" --wall-units-csv="$name.csv" \
            > "$name.log"
    done
done
python3 -B tools/bracket_alignment.py --split-s=.006 --html "$out/index.html" \
    --csv "$out"/*.viscous.csv > "$out/windows.csv"
echo "$out/index.html"
```

`--translate-cells=X,Y,Z` moves the solid by that vector divided by
the grid edge in the 1 m cube. It uses parent cells on a nested grid.
The coordinates are signed and may be fractional. Scale, orientation,
fluid properties and grid origin stay fixed. The option also applies
to a supplied mesh. The default bracket's inner upright is sampled at
its translated X coordinate. Ordinary geometry and clearance checks
still apply.

Use `--viscous-csv` on uniform grids. It writes the edge and placement,
accepted clock, kinetic energies just before and after viscosity,
instantaneous viscous dissipation in W, prescribed work in J, numerical
work and energy checks, and the spectral bound. Dissipation is the sum
over the entire operator, including bulk strain. The explicit update
adds a nonnegative term quadratic in the velocity increment to the
kinetic energy change. Dividing the observed energy loss by the
timestep therefore does not recover the instantaneous dissipation.

The [comparison](../../tools/bracket_alignment.py) reads the five files
per run. Preserve their common stem. `--jobs=4` enables four concurrent
readers for large patch files. Omit `--csv` for a Markdown summary.
HTML needs a fresh output path. The tool checks these properties.

- Every run has the same accepted times, step lengths, target speed,
  ramp and inlet sampling rule. Split on an accepted time at or after
  ramp completion. Use identical materials and forcing throughout.
- For each wall method and edge use a single centred case. Add both
  whole-cell controls and at least one intermediate shift on each
  axis studied. Only one axis can move in a comparison run.
- Each interval covers the correct eight translated faces. The tool
  checks signed patch areas and owning cells, pressure and viscous
  totals, physical inlet volume, impulse accounting and viscous
  work limits. It joins the final wall samples to the interval data
  by patch and checks the sample distances against the grid.
- Distances use area-weighted `normal_distance_m` across the whole
  face, including fallback patches. Both caps have the same area.
  Loads use interval pressure and explicit shear. The final snapshot
  is used for placement and spacing only.

## Whole-cell controls

For a shift s in cells, let L = floor(s), H = ceil(s). The clearance
control for a measured quantity F is

```text
C(s) = F(L) + (s − L) [F(H) − F(L)]
Δ(s) = F(s) − C(s)
```

Moving by one cell changes each opposing clearance by ±1/N m but keeps
the fraction cut by each planar face fixed. The interpolation removes
a locally linear response to clearance. Δ is zero at every integer by
construction. Nonlinear confinement effects, changes near corners
and grid alignment all remain possible contributors. A positive
translation increases the low-side clearance. Read the physical
distances before comparing two grids. The CSV includes actual values
and `control_` and `delta_` columns in SI units. The inferred reaction
uses the [surface residual](voxel-inlet-startup.md#what-the-momentum-audit-measures).
All force components are signed along +X.

### Three-dimensional cases

Use the [unit-cube bracket](../../examples/scenes/cut-bracket.obj),
1 kg/m³ fluid, 0.001 Pa·s viscosity, centred advection, a prescribed
velocity inlet at low X, 0 Pa at high X and free slip on all other
faces. The cubic speed ramp reaches 0.1 m/s at 6 ms. Use interval-mean
transport, 12 steps of 1 ms, and separate the first and last six
steps. The hold still includes transient flow.

For the larger runs use `--features cuda,parallel` in place of
`--no-default-features` and `cuda-mg` in place of `cpu-mg`. Move
one component of `--translate-cells` at a time. Repeat the following
matrix with unique file stems.

| Wall | Grid edge | Offsets on each axis besides the centre |
|---|---:|---|
| Planar | 32 | ±0.5, ±1 |
| Full cell | 64 | ±0.5, ±1 |
| Planar | 64 | ±0.25, ±0.5, ±0.75, ±1 |
| Planar | 96 | ±0.5, ±1 plus −0.28 and +0.72 on X and Y, ±0.04 on Z |
| Planar | 128 | ±0.5, ±1 plus +0.28 and −0.72 on X and Y, ±0.04 on Z |

For full cells omit `--planar-traction`. Use one centred run per
method and resolution. The same run appears once on each axis in
the report. The asymmetric offsets match the fractional position of
the upstream face or underside on the other grid. Their unshifted
coordinates in cells are 20.16 and 26.88. The cap comparison needs
opposite shifts to match each cap separately.

### What changes at fixed spacing

All 89 CUDA cases accepted the same clock. Each admitted 0.900 L
and had zero measured outlet backflow. The largest unexplained X
impulse was below 1.72 × 10⁻¹⁷ N·s. The table gives the departure from
the clearance control at **+0.5 cell** during hold. All columns are in
mN except the last in mW. Normal is the blocked normal reaction.

| Edge | Axis | Drag | Pressure | Shear | Normal | Inferred reaction | Dissipation |
|---:|:---:|---:|---:|---:|---:|---:|---:|
| 96 | X | +0.914 | +0.637 | +0.277 | +0.254 | +0.870 | +0.069 |
| 96 | Y | +4.231 | +1.705 | +2.525 | +0.018 | +4.397 | +0.399 |
| 96 | Z | −1.052 | −0.701 | −0.352 | −0.027 | −1.182 | −0.162 |
| 128 | X | +0.721 | +1.012 | −0.291 | −0.415 | +0.365 | +0.049 |
| 128 | Y | +0.025 | −0.406 | +0.430 | −0.045 | −0.151 | +0.046 |
| 128 | Z | −3.053 | −1.514 | −1.538 | −0.075 | −3.384 | −0.133 |

On the 96³ grid the Y shift adds 2.187 mN of underside shear
and 1.481 mN of upstream pressure force. At 128³ the largest of
these half-cell departures is on Z. The two caps lose 1.343 mN
of shear while the upstream face loses 1.516 mN of pressure force.
The opposite Z shift swaps the two cap loads and reproduces the
same total to the displayed precision. At ±0.04 cell, total drag on
128³ changes by only −0.016 mN relative to the control, yet the
individual cap loads move in opposite directions by about 0.26 mN.

As a check on **nonlinear clearance effects**, remove the centre
sample and interpolate it from the unshifted alignment at −1 and
+1 cells. The largest absolute hold drag discrepancy across these
six rows is 0.0211 mN. This checks one alignment and does not bound
curvature for the other positions. On the 64³ planar Y sweep, a
quarter-cell shift produced a much larger departure than a half-cell
shift. Report peaks only over the sampled positions.

### Matching the location of a single face within its cell

An additional control asks how much of the 96³ to 128³ change
persists if one face cuts its cell at the same fraction f. Use the
measured centre load on the grid already at the desired fraction.
Interpolate between two measured translations a cell apart on the
other grid. Both have the desired fraction, and the weighted average
has zero translation. For a measured quantity F use

```text
F₉₆ at f = 0.88   ≈ 0.72 F₉₆(−0.28) + 0.28 F₉₆(+0.72)
F₁₂₈ at f = 0.16  ≈ 0.28 F₁₂₈(−0.72) + 0.72 F₁₂₈(+0.28)
```

These are changes in mean hold force in mN, 128³ minus 96³.
Use X shifts for the upstream face and Y shifts for the underside.

| Matched face | f | Force on this face | Total drag | Inferred reaction |
|---|---:|---:|---:|---:|
| Upstream pressure | 0.16 | +6.409 | +15.773 | +16.122 |
| Upstream pressure | 0.88 | +6.747 | +15.188 | +15.342 |
| Underside shear | 0.16 | +1.581 | +15.916 | +16.221 |
| Underside shear | 0.88 | +1.822 | +14.211 | +14.532 |

The upstream change using only the adjacent cell pressures is
+6.565 and +6.622 mN respectively. The sensitivity is already in
the pressure solution. A change to the pressure extrapolation alone
would miss it. Matching one face leaves changes at other faces,
corners and edges. These comparisons cannot assign a unique fraction
of the total difference to alignment or wall-normal resolution.

## Isolated wall layer

The [column calculation](../../tools/bracket_layer.py) replaces each
Y or Z face with a flat plate in an identical outer stream. The only
bracket inputs are area and the wet fraction f in the first layer.
The X faces have no tangential X load. Spacing is h = 1/N m. Hold
the wet fractions fixed across grids to isolate spacing. Treating
the five plates independently can produce positions incompatible with
a single rigid bracket.

The physical reference is a viscous half-space in the wall frame.
Velocity starts at zero, vanishes at the plate and tends to U(t) far
away. A uniform acceleration U′(t) drives the flow. For s = t/R up
to R = 6 ms, use U = 0.1 s² (3 − 2s) m/s. Thereafter U = 0.1 m/s.
The viscous deficit relative to U satisfies the diffusion equation.
Superposing infinitesimal steps of outer velocity gives the shear
impulse per unit area at time T

```text
I(T) = 2 μ / sqrt(π ν) ∫₀^min(T,R) U′(t) sqrt(T − t) dt
```

With ν = 0.001 m²/s, I(R)/R = 31.58804 mPa. The mean over the next
6 ms is [I(2R) − I(R)]/R = **24.67179 mPa**. The characteristic
distance sqrt(νR) is only 2.45 mm, about 0.31 of a cell at 128³.
This is one diffusion length, without a prescribed boundary-layer edge.

The numerical column has mass ρfh per unit area for the first layer
and ρh thereafter. It uses the [planar wall rows](voxel-planar-traction.md)
or the first full cell, and the harmonic first bulk link
(μ/h) 2f/(1+f). Each row dissipates a nonnegative quadratic form.
At each interval the provisional profile receives the interval-mean
increment of the imposed outer speed. Viscosity advances explicitly
and the endpoint speed increment replaces the provisional one.
An independent [Rust check](../../src/voxel_material/viscosity/cut/reconstruction/alignment/startup/ramp.rs)
uses the actual 3D viscosity update and resets lateral translation
symmetry around the central column. It checks the shear, momentum
loss and energy change. The 12-step startup and hold means matched
the reduced calculation within 10⁻¹² Pa at the tested positions.

### Vary one input at a time

Entries below are time-averaged +X shear force in mN on 0.9094 m²
of independent plates during hold. Use 12 steps for direct comparison
to the 3D clock. Columns change alignment at fixed spacing. Rows change
spacing at fixed alignment.

| Wall | Normal spacing | Wet fractions from 96³ | Wet fractions from 128³ |
|---|---:|---:|---:|
| Planar | 1/96 m | 20.97578 | 21.40267 |
| Planar | 1/128 m | 24.91639 | 25.38431 |
| Full cell | 1/96 m | 8.64447 | 7.06865 |
| Full cell | 1/128 m | 11.05498 | 9.12944 |

For planar traction, refining at fixed fractions increases shear
force by 3.94–3.98 mN. Changing the fractions adds 0.43–0.47 mN.
With full cells the two changes partly cancel. The observed planar
shear increase in 3D is 7.805 mN. These controls predict the sign
of the change at each tangential face in both methods. Subtracting
the control from the 3D result would conflate different outer speeds,
pressure response, corners and geometry fallback.

```bash
python3 -B tools/bracket_layer.py 96 128
python3 -B tools/bracket_layer.py 96 128 --wet-from-edge=96
python3 -B tools/bracket_layer.py 96 128 --wet-from-edge=128 --method=full-cell
python3 -B tools/bracket_layer.py 96 128 --translate-cells=0,0,0 --translate-cells=0,-.28,0
cargo test --locked --release --features cuda,parallel --lib \
    voxel_material::viscosity::cut::reconstruction::alignment -- --include-ignored
```

### How far the transient shear is from convergence

Use the [resolution sweep](../../tools/bracket_layer_resolution.py)
to compare mean shear with the analytical solution. The two clocks
use 512 and 1024 equal steps over 12 ms to keep explicit integration
stable at the smallest spacing. These are 1D columns. The largest
3D run in this study remains 128³.

```bash
out=$(mktemp -d)
python3 -B tools/bracket_layer_resolution.py --html "$out/layer.html" > "$out/resolution.csv"
echo "$out/layer.html"
```

The table gives the percentage error of the area-weighted mean
planar shear at 1024 steps. The last column is the largest absolute
hold error over the individual plates in either control.

| Normal spacing | Startup, 96 fractions | Startup, 128 fractions | Hold, 96 fractions | Hold, 128 fractions | Worst plate during hold |
|---|---:|---:|---:|---:|---:|
| 1/96 m | −59.42 | −58.54 | −7.51 | −5.64 | 18.04 |
| 1/128 m | −47.92 | −46.81 | +9.45 | +11.49 | 26.53 |
| 1/256 m | −16.69 | −15.16 | +19.73 | +20.82 | 27.74 |
| 1/512 m | −0.72 | +0.38 | +1.75 | +1.33 | 4.38 |
| 1/1024 m | +0.20 | +0.55 | −0.36 | −0.60 | 1.98 |
| 1/2048 m | +0.009 | +0.090 | −0.050 | −0.106 | 0.44 |

The hold error initially grows under refinement. Early agreement
can therefore be misleading. A global increase in cell count would
be costly. The next useful test is targeted wall-normal resolution
under the same transient forcing, with conservative exchange and
separate checks on pressure, shear and work. The follow-up
[finite plate experiment](voxel-wall-strip.md) tests that approach
at two refined depths. The spacings here cannot be used as acceptance
thresholds for a 3D engineering model.
