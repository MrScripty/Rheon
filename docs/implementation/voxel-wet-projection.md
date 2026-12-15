# Pressure reaction and startup at a stationary cut wall

**Redistributing the fluid mass at a wall substantially improved the
pressure reaction inferred from momentum. The same change could make
startup velocity less accurate.** At 128³ in the unshifted bracket,
the six-link diagonal rule reduced the established-flow reaction error
from 2,394 to 0.145 µN in one pressure solve. Starting from rest, it
increased RMS velocity error from 0.150 to 0.314 µm/s. A coupled rule
recovered 0.150 µm/s at the cost of 16 solves.

These are errors against a prescribed solution for one pressure
projection. There is no transport, viscous step, turbulence model or
measured drag in this comparison. The desktop and time integrator keep
the existing wall treatment.

## Reusable pressure experiment

[CutPressureWeights](../../src/voxel_material/pressure/wet.rs) provides
a diagonal option for the existing CPU and CUDA pressure solvers. Call
`CutPressureWeights::new(cut, links, limit)` on the state's stationary
cut geometry. The byte limit covers the three new face arrays. Each
planar wall fragment must be axis-aligned with enough open interior
faces for its projected area. Use at least three links. The method
rejects stencils reaching the exterior and nonpositive weights.

Let A be physical open area, h normal cell spacing, ρ density, v stored
normal speed and u the physical speed averaged over the opening. The
dimensionless factor T on each link gives

```text
u = T v               velocity mass = ρ h A T
volume flux = A u     pressure force on stored momentum = −T A Δp
```

The pressure force times v is −A u Δp. A constant pressure gradient
still cancels a uniform acceleration applied to v. The pressure
operator on u is the ordinary aperture operator with face density ρ/T.
The physical mass density of the liquid or gas remains ρ.

For a patch at distance wh from its first free face, 0 < w ≤ 1, use
k open links indexed i from 0 to k−1. Choose the minimum Euclidean norm
weights g satisfying Σg = w−½ and Σi gᵢ = −w²/2. These supply the missing
volume and first moment in the [column calculation](voxel-wet-mass.md).
Each patch adds its projected area times gᵢ divided by Aᵢ to the initial
Tᵢ = 1. An aligned wall uses w = 1. The three diagonal variants are
`diagonal6` with six links, `sqrt` with ⌈√N⌉ and `distributed` with
⌊3N/16⌋ on the N³ cube.

`MaterialProjectionWorkspace::project_cut_weighted` takes physical
predictor speeds, so add T b Δt for an acceleration b applied to v.
Read T with `weights.scale(axis)`. The returned candidate borrows the
workspace and leaves simulation state untouched. It requires a pure
single fluid, sealed nonperiodic ends and no refinement interfaces.
Use `weights.pressure_force_n(candidate.pressure())` for the total
pressure reaction. This sums wall-adjacent tractions and the extra
Σ(T−1) A Δp reaction over free faces. A common pressure offset cancels.
The `applied_n` field of `cut_pressure_balance_for` assumes the
ordinary staggered masses.

## Comparisons

The [example](../../examples/voxel_wet_projection.rs) retains the
[original pressure controls](voxel-pressure-work.md). `mac` uses the
original staggered inertia and gradient. `prism` assigns ρ h A and
uses the same gradient. `adjoint` combines the staggered inertia with
the aperture transpose force. The latter leaves currents in the rest
test. `spread6` and `force6` couple six speeds as in the
[wet mass study](voxel-wet-mass.md#change-flux-and-pressure-force-together).

A third [coupled rule](../../examples/voxel_wet_projection/wall.rs),
`balanced6`, addresses both pressure response and normal motion. On a
six-link patch let xᵢ = w+i and choose the minimum norm vector b with

```text
Σ bᵢ xᵢʲ = [w−½, w(w−1)/2, 0, 0]ⱼ      for j = 0, 1, 2, 3.
```

Let P be the orthogonal projector onto the span of 1 and x. Add
C = P diag(b) times the patch area to the diagonal aperture matrix A
to form F, summing all contributing patches. For a constant or linear
pressure jump q along a column, Cᵀ q = diag(b) q. Also C x² = 0,
since b times x² is orthogonal to both 1 and x. This preserves a
quadratic normal speed with zero value and derivative at a no-slip
wall. General velocities can still change.

The coupled methods use u = A⁻¹ F v, mass matrix ρ h diag(Fᵀ 1) and
pressure force −Fᵀ Δp. The [outer iteration](../../examples/voxel_wet_projection/solve.rs)
uses the ordinary multigrid pressure solver at relative tolerance 10⁻⁵
as a preconditioner. It rebuilds the physical flux residual and checks
both the integrated residual against max(10⁻¹³, 10⁻¹¹ times the initial
norm) and peak divergence against 10⁻⁷ s⁻¹. The limit is 60 outer
iterations. The coupled transforms run on the host even with CUDA.
The CSV bounds compare pressure quadratic forms to the aperture
operator. They do not predict elapsed time.

## Test with a known answer

The fluid fills the space outside the [L bracket](../../examples/scenes/cut-bracket.obj)
in a sealed 1 m cube. Use ρ = 2 kg/m³ and Δt = 0.01 s. Let
p = g·x + xᵀ H x/2 with g = (1.1, −0.43, 0.61) Pa/m. The moving tests
use the following H in Pa/m².

```text
  0.70    0.51   −0.28
  0.51   −0.50    0.36
 −0.28    0.36    0.90
```

The [specified motion](../../examples/voxel_wet_projection/flow.rs)
is the curl of (0.8, −0.6, 1) times 3 × 10¹⁰ times the product of
squared distances in metres to the distinct box and bracket planes.
It vanishes on the walls. Integrate over the actual openings to get a
divergence-free target U. Use the aperture average of ∇p/ρ as the
pressure-balancing acceleration on stored velocity.

- `hydro` sets H and U to zero and tests return to rest.
- `flow` starts with the stored velocity mapping to U.
- `ramp` starts at rest and adds U/Δt to the stored acceleration.
  Both moving cases have the same physical target. This distinguishes
  the response to acceleration from simply preserving a given flow.

[Velocity errors](../../examples/voxel_wet_projection/measure.rs) use
physical aperture speeds and open area weights. Peak error is the
largest absolute component. Pressure RMS uses nominal cell centres,
wet volumes and removal of a constant offset. The exact fluid force
on the bracket is −V(g + H x̄) for solid centroid x̄ and V = 0.08778 m³.
Compare the outer box pressure force less the free momentum change
per second with this integral. Also integrate pressure over the part
using adjacent cells, linear and quadratic reconstruction. Each load
error is the Euclidean norm of the difference from the known force.

### Unshifted 128³ results

| Initial condition | Rule | RMS speed error, µm/s | Peak, µm/s | Momentum reaction error, µN | Quadratic surface error, µN | Solves | Total inner iterations |
|---|---|---:|---:|---:|---:|---:|---:|
| Established | MAC | 0.15039 | 10.565 | 2,393.69 | 0.4061 | 1 | 60 |
| Established | Spread 6 | 0.36035 | 30.073 | 0.9525 | 19.971 | 12 | 296 |
| Established | Force 6 | 0.39931 | 12.947 | 0.2096 | 2.4035 | 16 | 384 |
| Established | Diagonal 6 | 0.15028 | 10.474 | 0.1445 | 0.4105 | 1 | 60 |
| Established | Balanced 6 | 0.15038 | 10.001 | 0.1445 | 0.4109 | 16 | 377 |
| From rest | MAC | 0.15039 | 10.565 | 2,393.69 | 0.4061 | 1 | 60 |
| From rest | Diagonal 6 | 0.31361 | 10.579 | 0.4699 | 0.5941 | 1 | 60 |
| From rest | Diagonal 12 | 0.84533 | 15.168 | 1.0324 | 1.0734 | 1 | 60 |
| From rest | Diagonal 24 | 1.44611 | 27.393 | 0.7100 | 0.7522 | 1 | 60 |
| From rest | Balanced 6 | 0.15042 | 10.000 | 0.1449 | 0.4110 | 16 | 377 |

MAC already gave a close quadratic surface load in this example.
The large gain concerns momentum consistency. Increasing the diagonal
stencil from 6 to 24 links reduced the peak acceleration bias before
projection from 0.2273 to 0.0567 m/s² while worsening the final RMS
velocity. At 32³ the balanced startup RMS was 4.53 µm/s versus 1.30
for MAC. At 64³ it was 0.623 versus 0.621. A single fine grid can
hide a coarse-grid regression.

### Refinement, placement and independent checks

The Rust sweep covered 594 CUDA and 46 CPU projections. The four main
methods (MAC and the three diagonal rules) ran on CUDA at 32, 48, 64,
96, 100, 128, 132 and 164 voxels/m, with −¼, 0, ¼ and ½ voxel shifts
along X. At the same shift, adding 100 voxels/m keeps all fractional
wall cuts fixed. A nonzero fractional shift changes physical distance
with resolution. Compare 32→132 and 64→164 separately from the full
sequence.

All 64 matched comparisons of the two moving cases reduced RMS and
peak velocity error, RMS pressure error, momentum reaction error and
quadratic surface error. For example, the unshifted six-link diagonal
startup RMS went from 4.426 to 0.224 and from 0.955 to 0.158 µm/s.
Its pre-projection acceleration bias decreased in only 12 of those
16 pairs. At 100/m the unshifted part aligns with cell planes. The
established MAC velocity and quadratic surface errors then approach
roundoff while the momentum reaction still misses by 4,393 µN. A
single increase from 100 to 128/m changes the wall cuts.

Across the new rules, hydrostatic peak velocity stayed below
2.42 × 10⁻¹³ m/s and reaction error below 1.12 × 10⁻¹³ N. Work on
stored momentum agreed with pressure times integrated volume flux
within 2.57 × 10⁻²² J. For all 640 projections the pressure impulse
closed within 1.74 × 10⁻¹⁸ N·s per component and kinetic energy change
plus projection loss agreed with pressure work within 1.31 × 10⁻²⁰ J.

The 46 CPU comparisons agreed with CUDA within 2.23 × 10⁻¹⁶ N per
force component. An [independent sparse solve](../../tools/wet_projection_oracle.py)
used exact bracket intersections and explicit SciPy operators for
63 comparisons at 32 and 64/m. Differences from CUDA stayed below
1.98 × 10⁻¹³ Pa in pressure RMS, 2.14 × 10⁻¹³ m/s in peak speed error
and 1.69 × 10⁻¹³ N per force component. The first 48 check only the
pressure increment for hydrostatic and established flow. The prescribed
divergence-free motion cancels in that calculation.

The other 15 use [circulation around grid faces](../../tools/wet_projection_curl.py)
to reconstruct startup velocities independently. Six-point Gauss
quadrature integrates the vector potential on fluid portions of grid
edges. The potential vanishes on cut walls, so the additional segments
along the part contribute zero. This gives the flux through each
opening without the Rust face integration. The largest differences
in peak velocity error and force component for startup were below
6.46 × 10⁻¹⁴ m/s and 8.66 × 10⁻¹⁴ N respectively.

The [reversing-flow test](voxel-cut-stokes.md) adds repeated
acceleration and viscous stress. It checks inertia, pressure work
and tangential reaction, then compares the same prescribed motion
with advection in the ordinary material integrator.

## Reproduce from the repository root

Use a CUDA-enabled build for the GPU run. The CPU example also builds
with `--no-default-features`. The sparse comparison needs NumPy and
SciPy. The [CSV checker](../../tools/wet_projection.py) accepts a list
of distinct runs and checks all rows before writing its summary.

```sh
out=$(mktemp -d)
export RAYON_NUM_THREADS=3 OPENBLAS_NUM_THREADS=1
cargo build --locked --release --features cuda,parallel --example voxel_wet_projection
bin=target/release/examples/voxel_wet_projection
"$bin" cpu-mg 32 0.25 > "$out/fields.csv"
"$bin" cuda-mg 128 0 fast --ramp > "$out/ramp.csv"
python3 -B tools/wet_projection.py "$out/fields.csv" "$out/ramp.csv" > "$out/errors.csv"
python3 -B tools/wet_projection_oracle.py 32 0.25 > "$out/oracle.csv"
python3 -B tools/wet_projection_oracle.py 32 0.25 --ramp > "$out/start.csv"
cargo test --locked --release --features cuda,parallel --test voxel_wet_projection_contract \
    --example voxel_wet_projection -- --include-ignored --test-threads=1
PYTHONPATH=tools python3 -B -m unittest test_wet_projection test_wet_projection_oracle
```

The example accepts 32–164 cells/m and X shifts from −0.5 to 0.5
cells. Omit the method to run all nine. `reference` selects the three
controls plus `spread6` and `force6`. `weights` selects `diagonal6` and
`distributed`. `fast` selects all three diagonal methods and MAC.
Use `--ramp` for a separate startup file.
