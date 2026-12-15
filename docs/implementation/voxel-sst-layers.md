# Wall-normal refinement and turbulent duct ends

**Thinner wall layers improve the numerical solution at a fixed cell
count. The turbulence model still has a measurable error.** With 32
layers in a half-channel, grading the mesh reduced the mean speed
profile error from 1.16% to 0.31% against a much finer calculation
with the same equations. Against independent data, the wall stress
changed from 10.81% low to only 0.74% low. The apparent agreement
was partly cancellation. The finest calculations give a wall stress
about 5% high.

The [new column solver](../../src/voxel_material/sst_column/mod.rs)
works across the full gap between smooth stationary walls. It provides
a developed inlet for a **uniform** 3D channel. It does not change the
3D grid limit, refine the interior of a CAD simulation or supply a
wall function. The API is experimental and outside the desktop.
A separate [3D solver with persistent layers](voxel-layered.md)
now carries those widths through the pressure, velocity and turbulence
updates in a straight duct.

## Solver and checks

Use `SstColumn::new` with a sequence of strictly increasing face
positions starting at zero, one `SstLayer` per interval, a fluid
with positive viscosity, a production rule and a host memory limit.
The layer fields are signed streamwise velocity u in m/s, turbulent
kinetic energy k in m²/s² and specific dissipation rate ω in s⁻¹.
The wall distances, scalar fluxes and volume integrals use the
physical layer widths. Symmetry is optional.

- `advance(dt, drive)` takes a physical backward Euler step with
  lagged [SST-2003m coefficients](voxel-sst-law.md), implicit diffusion
  and sinks. It samples production using the new velocity and the
  frozen limiter. A positive cross term is explicit. A negative one
  is an implicit sink. The two scalar equations remain coupled to the
  same viscosity used for the momentum update.
- `equilibrate(drive, tolerance, max_iterations, cancelled)` solves
  the stationary equations using under-relaxation of 0.45. Each
  convergence check reevaluates the closure at the relaxed iterate,
  checks every momentum, k and ω row and checks prescribed bulk speed.
  A failed or cancelled solve leaves the last accepted fields, fluxes
  and report intact.
- `ChannelForcing::Acceleration(a)` prescribes uniform acceleration.
  `ChannelForcing::BulkSpeed(u)` solves for the required acceleration
  using the response to a unit drive. It includes implicit wall drag.
  The [tridiagonal solver](../../src/voxel_material/sst_column/implicit.rs)
  combines conductances in series to avoid subtracting nearly equal
  large diagonal terms. Both time and storage per iteration scale
  linearly with layer count.

The [finite-volume operator](../../src/voxel_material/sst_column/operator.rs)
uses a single flux on each internal face. For adjacent widths a and b
and total kinematic viscosities A and B the momentum face viscosity
is H = (a + b)/(a/A + b/B). Use the velocity jump divided by the
centre distance (a + b)/2 for the slope s. Wall diffusion uses
molecular viscosity and the actual half-width. Both walls impose
u = k = 0 and [the specified ω value](voxel-sst-law.md#smooth-wall).
The scalar diffusivity interpolates to the shared face with weights
b/(a + b) and a/(a + b). Gradients for the local closure average the
two face slopes.

With `StrainWork`, a face contributes Hs²/(2A) to squared strain
in the first cell and Hs²/(2B) in the second. Multiply each by
its local turbulent viscosity and width and add. This recovers
(H − ν)s²(a + b)/2, the turbulent part of the momentum loss per
unit density and area. Apply the physical production cap afterwards.
Purely molecular wall work supplies no turbulent energy. The
`CellGradient` control instead squares the cell gradient.

The [tests](../../tests/voxel_sst_column.rs) check every face and
implicit scalar balance on an asymmetric grid. The velocity energy
balance includes the additional backward Euler loss from the squared
speed increment. Other checks include a 100 nm wall layer, exact
discrete laminar pressure flow, a decaying laminar sine mode with
known velocities and wall tractions, reversed velocities, a stopped
channel, allocation limits and rollback. The [3D periodic control](../../examples/voxel_sst_layers/periodic.rs)
runs both production rules on uniform grids with 16–128 layers per
half-gap. Across 1,024 CPU and CUDA steps the largest speed drift
was below 2.76 × 10⁻¹⁰ m/s. Relative drift stayed below 7.89 × 10⁻¹⁰
for k and 5.07 × 10⁻¹¹ for ω.

## Resolution study

Use the [Lee and Moser DNS](https://arxiv.org/abs/1410.7809) and
[LM180 scaling](../../tools/channel_dns.md). Half-height is 1 m,
density is 1 kg/m³, ν = 1/182.088 m²/s and prescribed bulk speed is
15.690975649174892 m/s. The reference wall shear is 1 Pa. The
[driver](../../examples/voxel_sst_layers.rs) solves the full channel,
checks reflected profiles and writes the lower half.

For N layers per half-gap, the lower face locations are
(expm1(g i/N)/expm1(g)) m for i from 0 to N. At g = 0 use i/N.
Mirror the positions across the centre. For g = 3 at 32 layers the
largest width is 18.3 times the smallest. The first centre moves from
y⁺ = 2.845 to 0.469 using the DNS wall scale.

The [analysis](../../tools/channel_layers.py) reconstructs the closure,
the face fluxes and all equation balances independently. It uses
volume-weighted relative RMS errors in U and k against DNS slab
averages. For the numerical comparison, it conservatively transfers
a 2,048-layer g = 5 solution with the same production law onto each
coarser grid. The reference must be finer locally. It does not
serve as a physical measurement. The table uses matched production.

| N | g | Wall bias vs DNS | U vs DNS | k vs DNS | Wall bias vs fine SST | U vs fine SST | k vs fine SST |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 16 | 0 | −19.18% | 2.20% | 45.20% | −23.36% | 1.426% | 24.99% |
| 16 | 3 | −5.79% | 1.46% | 39.34% | −10.65% | 0.641% | 12.16% |
| 32 | 0 | −10.81% | 1.89% | 42.44% | −15.42% | 1.161% | 18.30% |
| 32 | 3 | −0.74% | 1.36% | 36.17% | −5.87% | 0.309% | 7.11% |
| 64 | 0 | −6.21% | 1.48% | 39.99% | −11.06% | 0.660% | 13.69% |
| 64 | 3 | +2.31% | 1.36% | 34.19% | −2.97% | 0.145% | 3.69% |
| 128 | 3 | +3.91% | 1.38% | 33.17% | −1.46% | 0.068% | 1.83% |
| 256 | 3 | +4.70% | 1.39% | 32.67% | −0.71% | 0.032% | 0.89% |
| 1,024 | 3 | +5.28% | 1.40% | 32.31% | −0.16% | 0.007% | 0.20% |

The matched numerical reference still differs from DNS by +5.45%
in wall stress, 1.40% in U, 32.20% in k and 8.27% in turbulent
shear. The cell-gradient reference differs from that wall bias by
less than 0.00004 percentage points. At 2,048 layers with uniform
spacing, matched wall bias is +4.89%. There is still sensitivity
to the wall spacing. This is one Reynolds number and one geometry.

The 342 steady runs required 168–771 iterations. For N up to 256,
multiplying the initial k by 0.1 or 10 changed converged wall
stress by less than 1.02 × 10⁻⁹ Pa. Both uniform 2,048-layer solves
failed the initial 10⁻¹⁰ relative row tolerance after 6,000 iterations,
with residuals around 5 × 10⁻¹⁰. The final series uses 10⁻⁹ at
2,048 layers and 10⁻¹⁰ elsewhere. The largest independently
reconstructed local residual was 9.84 × 10⁻¹⁰. The maximum absolute
difference from the linear total shear profile was 6.06 × 10⁻⁹ Pa.

## Transfer into the 3D solver

The [inlet constructor](../../src/voxel_material/step/column_inlet.rs)
accepts a matching gap height. The [overlap calculation](../../src/voxel_material/sst_column/remap.rs)
integrates piecewise constant u, k and ω from the source layers onto
the 3D grid. Initial cell values preserve the three volume integrals.
For each inlet panel, the reservoir instead uses the integrals of
uk and uω divided by the integral of u. A stagnant panel uses its
volume means. This preserves the two advected scalar rates. Reverse
flow within the inlet is rejected, even if a coarse average hides it.
The pressure outlet has a separate reservoir for backflow.

Velocity averaging preserves the mass rate. The incoming momentum
flux involves u², so its lost subcell variance matters. The mean ω
also depends strongly on the near-wall sampling distance. Matching
the fluxes does not guarantee recovery of the same wall gradient.

### What belongs at the ends

Default open faces apply no tangential viscous traction. That is a
different physical boundary from a section through a long duct. For
streamwise velocity U varying across the gap and no axial variation,
the shear μeff ∂U/∂y acts in the transverse direction on both X
sections, with opposite outward signs. Omitting it drives transverse
motion even in a fully developed flow.

Call `enable_developed_end_shear()` before stepping to [continue
this shear](../../src/voxel_material/viscosity/channel_end.rs). It is
restricted to a straight X inlet and pressure outlet, no-slip Y walls,
periodic Z and no embedded geometry. Each end adds two half-volume
strain contributions for the Y and Z derivatives of U. Each uses the
harmonic effective viscosity of the adjacent cells. The transverse
traction acts on the adjacent tangential velocity. Its work enters
the boundary work ledger separately from viscous dissipation and
production. The scalar work calculation includes the same half-volume
rows. Inspect `OpenMomentum.channel_end_shear_ns` for the two signed
impulses. Do not use this assumption at a separating lip or where
the axial derivatives of transverse velocity are significant.

The [periodic comparison](../../tests/voxel_sst_end_shear.rs)
checks both signed transverse impulses, including the periodic seam,
and the production and scalar balances. For stationary profiles with
identical source and receiver grids at 8, 16, 32 and 64 layers per
half-gap, the largest speed drift with the developed end rule stayed
below 9.70 × 10⁻¹⁰ m/s. At 32 layers with the reservoir ends it
reached 1.19 m/s. The reference here is a solution of the discrete
equations. Its wall stress is 0.89185 Pa on the 32-layer grid.

### How much survives coarsening

Transfer the 128-layer g = 3 profile to an 8 × 2N × 4 grid in a
4 × 2 × 2 m box. The input wall shear is 1.03913 Pa. The following
results use limited linear transport, matched production and
snapshots at 0.32 s, about 1.26 flow-through times. The first stress
is the area average of the lower-wall shear before the first viscous
update. Pressure drop uses the extrapolated inlet pressure and the
imposed outlet pressure.

| N | Lost momentum flux | First stress (Pa) | Developed ends (Pa) | Reservoir ends (Pa) | Developed Δp/L (Pa/m) | Reservoir Δp/L (Pa/m) |
|---:|---:|---:|---:|---:|---:|---:|
| 8 | 0.630% | 0.7122 | 0.6966 | 0.6933 | 0.8643 | 0.9439 |
| 16 | 0.209% | 0.9238 | 0.8809 | 0.8652 | 0.9916 | 1.2256 |
| 32 | 0.053% | 1.0193 | 0.9713 | 0.9178 | 1.0379 | 1.5108 |
| 64 | 0.013% | 1.0347 | 0.9886 | 0.9049 | 1.0094 | 1.3084 |

Increasing Y resolution improves final wall stress here. The pressure
gradient remains sensitive to the end condition. The 64-layer stress
with developed ends is still about 4.9% below the input stress.
These are transient observations. The study keeps the X and Z counts
fixed, and the solver may shorten steps as Y resolution increases.

The 36 open cases include 18,834 accepted intervals. Maximum relative
inlet flux discrepancies were 2.50 × 10⁻¹⁵ or less for volume, k and ω.
The largest discrete momentum imbalance was 3.45 × 10⁻¹⁴ N s and
the maximum divergence 5.40 × 10⁻¹² s⁻¹. Repeating the 16- and
32-layer receivers with CUDA pressure and bulk stress changed the
final wall stress by less than 1.1 × 10⁻¹⁵ Pa in both end conditions.

## Reproduce

Run from the repository root with Python 3.10 or newer. The one
fetch command obtains [the pinned DNS files](../../tools/channel_dns.md).
Keep those files external.

```sh
set -eu
work=$(mktemp -d)
python3 -B tools/channel_dns.py --fetch "$work/dns"
cargo build --locked --release --no-default-features --example voxel_sst_layers
run=target/release/examples/voxel_sst_layers
mkdir "$work/profiles"
for mode in matched gradient; do
    for n in 8 16 24 32 48 64 96 128 256 512 1024 2048; do
        grades="0 1 2 3 4 5"
        seeds="0.1 1 10"
        if [ "$n" -gt 256 ]; then grades="0 3 5"; seeds=1; fi
        for g in $grades; do
            for k in $seeds; do
                "$run" "$n" "$g" "$mode" "$k" > "$work/profiles/${mode}_${n}_${g}_$k.csv"
            done
        done
    done
    "$run" 32 0 "$mode" --periodic 64 > "$work/periodic_$mode.csv"
done
python3 -B -S tools/channel_layers.py "$work/dns" "$work"/profiles/*.csv > "$work/summary.csv"
python3 -B -S tools/channel_layers.py "$work/dns" \
    --reference "$work/profiles/matched_2048_5_1.csv" \
    "$work"/profiles/matched_32_*_1.csv > "$work/resolution.csv"
for end in open developed; do
    for n in 8 16 32 64; do
        for pair in "$n 0" "$n 3" "128 3" "256 5"; do
            set -- $pair
            "$run" "$1" "$2" matched "--$end" "$n" 0.32 > "$work/${end}_${1}_${2}_$n.csv"
        done
    done
done
python3 -B -S -m unittest discover -s tools -p 'test_channel*.py'
```

For the full periodic comparison, repeat the periodic call at 16,
64 and 128 layers too. To repeat on supported CUDA hardware, build
with `--features cuda,parallel` in place of `--no-default-features`
and append `cuda` to each periodic or duct command. The column itself
runs on the CPU. The [duct driver](../../examples/voxel_sst_layers/open.rs)
records every accepted interval and reports the inlet checks, end
pressures, work balance and signed wall stress.
