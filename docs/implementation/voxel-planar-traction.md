# Experimental viscous traction on flat cut walls

The new method reduces the worst impulse error on the [evolved plate](voxel-wall-transient.md)
from **38.69% to 5.99%** at N = 64. It changes the forces applied to
the fluid, including the stability limit. On the open bracket the
change in mean inner shear from 96³ to 128³ fell to 7.15%, but total
impulse changed by **28.46%**. The resolution required for reliable
engineering loads remains an open question.
The [local wall-normal refinement study](voxel-wall-strip.md) compares
the applied traction with a partition of the same fluid into thinner
layers. An [experimental 3D extension](voxel-wall-strip-coupling.md)
uses planar traction on the uncovered parts of eligible flat walls.
The [wet aperture comparison](voxel-averaged-traction.md) keeps
the same eligibility checks and changes the positions and moments
used to reconstruct shear. This alternative excludes wall strips.

## Try it

Use the Rust API before stepping, initializing an inlet or constructing
an adaptive or refined simulation. The setting follows trial states and
replacement child grids. It requires a stationary cut mesh at generation
zero. The desktop and existing recordings use the full-cell method.
Recording a simulation with this option returns an explicit unsupported
method error, including on an initial publication.

```rust,ignore
simulation.enable_planar_wall_traction()?;
assert!(simulation.state().uses_planar_wall_traction());
for patch in simulation.state().cut_wall_units() {
    let sample = patch?;
    println!("{:?} {} {:?}", sample.stencil, sample.normal_distance_m, sample.y_plus);
}
```

Both `voxel_cut_cell` and `voxel_wall_refinement` accept
`--planar-traction`. For a short run on CPU from the repository root,
use the following commands in one shell.

```bash
mkdir -p .generated
out=$(mktemp -d .generated/planar.XXXXXXXX)
cargo run --locked --no-default-features --example voxel_wall_refinement -- \
    cpu-mg 16 uniform --planar-traction --inlet=0.1 --steps=2 --end-time=0.002 \
    --wall-units-csv="$out/walls.csv" --history-csv="$out/walls.history.csv"
```

The wall-unit export reports areas by stencil and adds three columns.
`wall_stencil` is `full`, `blend` or `extrapolation`. The first fully
wet cell is still identified by `sample_i,j,k` and its physical normal
distance by `sample_distance_m`. Only blended patches have a
`cut_weight`. The effective distance for y+ is `normal_distance_m`.
It describes the main viscous strain. A curvature correction can
also use a more distant fluid layer. A small y+ alone cannot establish
that the fluid profile is resolved. The default CSV is unchanged.

## How the force is calculated

The [operator](../../src/voxel_material/viscosity/cut/planar.rs) checks
each patch every time viscosity or endpoint shear is evaluated. A
planar patch must be perpendicular to a Cartesian axis. The existing
visible, fully wet sample must lie in the same column. The wall cell
must have a closed back face, an open front and side apertures matching
its wet fraction. Both outer layers must be full and connected. A
two-sided mesh needs line of sight to the second layer. Each tangential
face must be interior and active. The sampled cells and their immediate
tangential neighbours must contain the same pure phase. Near-unresolved
coordinates and partial fractions within 10⁻⁹ of zero or one fall back.
Exactly full adjoining cells can use the aligned stencil.

Unsupported patches retain the existing full-cell calculation. An
inviscid wall contributes no shear. An unresolved original sample still
returns an error when a sample is required. A nominal cut-cell centre
can lie inside the solid even when its staggered faces carry fluid.

Let h denote normal grid spacing and f the wet volume fraction of a
partially filled wall cell. Denote the actual distance to the first
fully wet centre by d₁, approximately (½ + f)h. Let d₀ = max(0, d₁ − h)
and d₂ = d₁ + h. Each uᵢ averages two staggered faces for one tangential
component. Set

```text
t = 2 f (d₁ − d₀) / ((1 + f) h)
D = (1 − t) d₁ + t d₀
v = (1 − t) u₁ + t u₀
K = μ A / D
```

On a plane coinciding with a grid face, take t = 0 and d₁ = h/2.
The main row contributes K v² to viscous dissipation. To correct for
curvature, define Eᵢⱼ = (dⱼ uᵢ − dᵢ uⱼ)/(dⱼ − dᵢ). Add

```text
K (1 − t) (d₁ / d₂) E₁₂² + K t (d₀ / d₁) E₀₁²
```

Zero-weight corrections are skipped. Each term has a nonnegative
coefficient and at most four active face entries. Its velocity
coefficients sum to one. The existing strain accumulator scatters the
force with the transpose of those coefficients and includes every
row in the mass-scaled explicit bound. The corresponding wall load
uses the same rows. No additional grid arrays or device kernels are
needed. CUDA bulk viscosity still uses host wall assembly.

For u(d) = a d + b d², Eᵢⱼ = −b dᵢ dⱼ. The two corrections cancel
the main row's quadratic contribution to the reaction, leaving μ A a.
This exactness assumes the given velocity profile, including zero
extension at clipped centres. The actual cut velocity is evolved.
Positive dissipation and exact polynomial traction do not prove that
the physical rate of energy loss is accurate.

## Plate, prism and bracket checks

On the [finite plate](voxel-wall-transient.md) the analytical impulse
is 0.0002734866102 N·s. Each row gives absolute percentage errors
at four wall positions. Only normal spacing changes.

| N | Method | 0 | 1/64 | 1/2 | 7/8 |
|---:|---|---:|---:|---:|---:|
| 16 | Full cell | 41.14 | 89.13 | 71.33 | 50.12 |
| 16 | Planar | 18.27 | 18.57 | 38.99 | 24.64 |
| 32 | Full cell | 20.70 | 58.87 | 43.83 | 27.49 |
| 32 | Planar | 5.65 | 5.49 | 10.06 | 9.15 |
| 64 | Full cell | 8.01 | 38.69 | 29.28 | 14.78 |
| 64 | Planar | 2.62 | 2.15 | 0.52 | 5.99 |

All twelve matched cases reduced both impulse error and mass-weighted
velocity error. At N = 64 the paired runs used 7, 8, 7 and 8 steps.
The largest velocity error there fell from 10.10% to 3.16%. The largest
absolute work residual was below 10⁻¹⁸ J. The discrete forcing itself
has up to 6.59% impulse error there. These tests isolate viscosity.

On [prescribed profiles](voxel-wall-alignment.md) the linear and
quadratic checks reproduce analytical shear. For six offsets at two
times, the worst unsteady shear errors at N = 16, 32, 64 and 128 were
2.082%, 0.542%, 0.137% and 0.0343%. Errors in dissipation integrated
over the effective layer D were 5.49%, 4.83%, 2.79% and 1.47%.
Different sampling depths change the layer being compared.

The [inclined prism and concave bracket](voxel-wall-oblique.md)
use prescribed velocity on N × N × 12 grids. With planar traction,
worst bracket errors across three shifts were as follows.

| N | RMS shear | Peak error | Force | Dissipation |
|---:|---:|---:|---:|---:|
| 16 | 13.81% | 36.50% | 6.07% | 5.42% |
| 32 | 9.78% | 27.87% | 2.60% | 4.16% |
| 64 | 3.37% | 16.74% | 1.49% | 3.93% |
| 128 | 1.78% | 9.88% | 0.91% | 1.36% |

At N = 128 the default errors were 3.08%, 9.88%, 4.17% and 3.98%.
Four individual shifts showed worse dissipation with the new method.
For example, at N = 128 without translation it changed from 0.32% to
1.36%. The inclined prism retained its original loaded-face errors.
Tighter stability limits reduced the maximum viscous step by up to
15.90% for the bracket and 6.91% for the prism. At N = 32, translating
the bracket by 0.56 cells placed both loaded planes on grid faces.
Extrapolation covered 0.20833 of 0.32560 m² and reduced force error
from 7.96% to 2.32%.

## Impulsive flat-plate startup

A smooth profile already satisfies no slip. The [startup test](../../src/voxel_material/viscosity/cut/reconstruction/alignment/startup.rs)
instead puts a stationary wall in contact with fluid initially moving
at U = 1 m/s. The exact half-space solution in the wall frame follows
from [Stokes' first problem](https://ocw.mit.edu/courses/2-25-advanced-fluid-mechanics-fall-2013/6c64b72340cd5b5da9a0d59516b63aec_MIT2_25F13_SolutionStokes1.pdf).
For normal coordinate s and kinematic viscosity ν, the speed is
`U erf(s / (2 √(ν t)))`. Differentiating at the wall gives a traction
magnitude `μ U / √(π ν t)`. Its integral through T is
`2 μ U √(T / (π ν))`. Integrating avoids sampling the singular value
at t = 0.

The calculation uses ρ = 2 kg/m³, μ = 0.02 Pa·s and T = 12.5 ms.
Each explicit viscous step starts with the central column's profile
repeated tangentially across the plate. Only the centre column is
retained. This imposes translational symmetry while applying the
three-dimensional viscous operator. The outer free-slip boundary is
more than 39 diffusion lengths √(νT) away. Each step checks the
column's loss of momentum per unit area against the patch impulse,
and checks that its kinetic energy decreases. There is no advection,
projection or imposed pressure gradient in this reduction.

The table gives worst absolute errors for the same four translations
as the finite-plate test. Each pair uses identical timesteps. The
maximum impulse and endpoint errors need not occur at the same shift.

| N | Steps | Full-cell impulse | Planar impulse | Full-cell endpoint shear | Planar endpoint shear |
|---:|---:|---:|---:|---:|---:|
| 16 | 4 | 89.40% | 62.17% | 79.09% | 28.73% |
| 32 | 4 | 79.29% | 31.86% | 60.53% | 41.12% |
| 64 | 12 | 62.14% | 15.11% | 32.12% | 8.40% |
| 128 | 48 | 37.17% | 4.91% | 11.99% | 6.78% |

At a half-cell shift on N = 16 the new endpoint error is −0.83%,
yet accumulated impulse is 46.79% low. At N = 32 the endpoint
overshoots by 41.12%. On N = 128 the impulse is 4.91% high at
the same shift and low at the other three. These results illustrate
sensitivity to the initial boundary layer. They cannot quantify how
much of the bracket error comes from inlet projection, corners,
pressure forces or the subsequent development of the flow.

## Open bracket at 12 ms

The [inlet startup comparison](voxel-inlet-startup.md) repeats both
wall methods with a prescribed acceleration and measures the force
during the subsequent constant-speed interval.

These are [projected inlet](voxel-bracket-resolution.md) runs at
0.1 m/s with centered momentum, 1 kg/m³ density and 0.001 Pa·s
dynamic viscosity. Each used twelve equal intervals. Impulse combines
pressure and viscous X loads over the whole solid. The other quantities
are area-weighted endpoint values on the inner face.

| Grid | X impulse (mN·s) | Effective distance (mm) | Shear (mPa) | y+ |
|---|---:|---:|---:|---:|
| 32³ | 0.296077 | 12.39927 | 6.92931 | 0.91094 |
| 48³ | 0.387596 | 11.68873 | 7.62508 | 0.88183 |
| 64³ | 0.523919 | 8.44451 | 10.06524 | 0.80014 |
| 96³ | 0.724909 | 4.26584 | 15.94452 | 0.49162 |
| 128³ | 0.931187 | 4.14713 | 14.80476 | 0.47134 |

At 128³, 1.39209 of 1.41980 m² used blending. Halving the timestep
changed impulse by −0.729% and shear by +0.734%. At 64³ those changes
were −0.252% and +0.074%. The mean shear changed by +58.41% from
64³ to 96³, then −7.15% to 128³. The last two grids with full-cell
traction had a +96.32% shear change and a +1.10% impulse change.
At 128³ the full-cell method gave 0.389440 mN·s and 10.26769 mPa.
The large differences between methods in this startup problem require
further investigation before using either load for design.

## Coupled grids

All three runs start with a 64³ parent and a 2:1 block with two
padding cells. They use shared viscosity and two subface pressure
passes. Growth reaches at most eight padding cells, with a 0.0005 m/s
trigger. Each replays the uniform 128³ clock for the same wall method.
The periodic run uses incremental pressure for 40 steps to 62.5 ms.

| Flow | Growth steps | X force difference | Wall vector difference | X impulse change |
|---|---|---:|---:|---:|
| Coupled inlet | 2 | 0.03642% | 0.01083% | +0.03530% |
| Balanced inlet | 2 | 0.04459% | 0.01280% | +0.04300% |
| Periodic | 10, 16 | 0.03683% | 0.02613% | +0.03609% |

Force uses the relative L2 norm of the accepted force history.
Wall vectors use the relative area-weighted L2 norm of the endpoint
tractions. In the periodic case the surface impulse minus the
domain reaction was −4.08 µN·s on the uniform grid and −4.61 µN·s on
the growing one. Over all three runs, the largest reported interface
flux error was 5.09 × 10⁻²⁰ m³/s or less. Each step passed the work
and energy checks. The spectral bound rose from 403.74 to 482.32 s⁻¹,
so the earlier 26-step periodic clock would exceed the viscous limit.

The small differences measure agreement at matching fine spacing.
They cannot establish the accuracy of the common wall model.

## Reproduce the studies

Run the numerical checks on CPU with the following command. On a
CUDA build, replace `--no-default-features` with
`--features cuda,parallel` to include the device comparisons.

```bash
cargo test --locked --release --no-default-features --lib \
    voxel_material::viscosity::cut::reconstruction -- --include-ignored --nocapture
```

The bracket commands below use the CUDA multigrid backend. Use a fresh
output directory for each study. The two HTML files are self-contained.

```bash
mkdir -p .generated
out=$(mktemp -d .generated/planar.XXXXXXXX)
cargo build --locked --release --features cuda,parallel --example voxel_wall_refinement
run_planar_bracket() {
    local name=$1
    shift
    target/release/examples/voxel_wall_refinement cuda-mg "$@" --planar-traction \
        --wall-units-csv="$out/$name.csv" --history-csv="$out/$name.history.csv"
}
open=(--inlet=0.1 --end-time=0.012)
periodic=(--momentum=incremental --end-time=0.0625)
nested=(64 2 --grow=8,0.0005 --two-way --pressure-passes=2 --shared-viscosity --subface-pressure)
run_planar_bracket u128 128 uniform "${open[@]}" --steps=12
for n in 32 48 64 96
do
    run_planar_bracket u$n "$n" uniform "${open[@]}" --schedule="$out/u128.history.csv"
done
python3 tools/bracket_resolution.py 32="$out/u32.csv" 48="$out/u48.csv" \
    64="$out/u64.csv" 96="$out/u96.csv" 128="$out/u128.csv"
for n in 64 128
do
    run_planar_bracket u${n}half "$n" uniform "${open[@]}" --steps=24
    python3 tools/bracket_resolution.py --vary-time "$n=$out/u$n.csv" "$n=$out/u${n}half.csv"
done
run_planar_bracket i2 "${nested[@]}" "${open[@]}" --schedule="$out/u128.history.csv" --coupled-inlet
run_planar_bracket b2 "${nested[@]}" "${open[@]}" --schedule="$out/u128.history.csv" --balanced-inlet
python3 tools/compare_bracket_walls.py --edge 128 --histories --output "$out/inlet.html" \
    "$out/u128.csv" "Coupled inlet=$out/i2.csv" "Balanced inlet=$out/b2.csv"
run_planar_bracket ref40 128 uniform "${periodic[@]}" --steps=40
run_planar_bracket fine40 "${nested[@]}" "${periodic[@]}" --schedule="$out/ref40.history.csv"
python3 tools/compare_bracket_walls.py --edge 128 --histories --output "$out/periodic40.html" \
    "$out/ref40.csv" "Growing block=$out/fine40.csv"
```
