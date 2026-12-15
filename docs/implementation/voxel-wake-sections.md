# Where the wake starts to diverge

**The deficit in downward transport is already present between four
and five step heights downstream.** None of 16 runs matched the
observed growth of the mean horizontal flow in the lower wake.
Between 5.5 and 6 step heights, all predicted weakening turbulent
shear where the measured profiles showed strengthening at two levels.
Moving some of the inlet flow from one wall to the other had a much
smaller effect than the observed discrepancy.

This extends the [regional momentum study](voxel-graded-balance.md)
using the [parallel-wall experiment and CFL3D SSTm results](voxel-backstep-reference.md).
The experimental graded solver uses one periodic plane for these
spanwise uniform comparisons. This study cannot resolve 3D turbulence
or qualify forces on a CAD part.

## Compare the same heights at each station

Use step height H = 1 m, reference speed 1 m/s, density 1 kg/m³ and
Reynolds number 36,000. The inlet is 4 H upstream and the outlet 14 H
downstream. The [example](../../examples/voxel_graded_backstep.rs)
takes `--balance --stations` with an even number of X cells per H so
that the half-height station lands on a face. It adds three regions
to the existing 4–6 H balance. Signed impulses in `stations.csv` cover
every accepted interval. The extra U, V and modeled shear profiles
in `station_profiles.csv` and `station_shear.csv` sample each second.

Take the mean V at the top of a slab minus that at its base, with
positive V up. In a spanwise uniform incompressible flow between a and b
this difference equals the integral of `[U(a,y) − U(b,y)] / (b − a)`
over the slab height. Starting at 0.1 H removes the unknown flow between
the lowest measurement and the floor. The [reference calculation](../../tools/backstep_sections.py)
uses linear interpolation between observed heights, integrates the square
of that interpolant for U², and weights V by station spacing.

All tables use 80–120 s of the `limited/both_x4_y20` run. It uses
limited momentum transport, donor transport of k and ω, the steeper
inlet at both walls, four X cells per H, 20 layers below the lip and
64 above. The first table uses the lower slab from 0.1 to 0.5 H.
Entries are in mm/s.

| x/H | Measured ΔV | From measured U | Rheon ΔV | From Rheon U |
|---|---:|---:|---:|---:|
| 4–5 | −62.50 | −61.68 | −27.61 | −28.24 |
| 5–5.5 | −58.00 | −47.95 | −33.12 | −33.26 |
| 5.5–6 | −52.00 | −57.00 | −33.73 | −33.86 |
| 4–6 | −58.75 | −57.08 | −30.52 | −30.90 |

These profile estimates can differ from the integrated face fluxes
because of sampling and interpolation. At 4–6 H, the change from the
applied face fluxes is −30.89 mm/s. CFL3D gives −33.89 mm/s from U.
Its available U and shear profiles cover the two outer stations only.

In the upper slab from 0.5 to 1 H, measured V gives **+3.88 mm/s**
across 4–6 H. Measured U implies **−27.55 mm/s**. The 31.43 mm/s
difference exceeds the 1.25 mm/s allowance for printed precision alone.
That allowance excludes measurement and sampling uncertainty. Rheon
gives −30.95 mm/s from U and CFL3D gives −32.45 mm/s. The two measured
components require further investigation before using V as a tuning target.

## Locate the momentum differences

The next table uses mPa for the lower slab. Axial transport uses the
upstream integral of ρU² minus the downstream integral per unit reach
length, computed from profiles. Shear change is downstream minus
upstream in −ρu′v′ at 0.5 H. P+N combines pressure with normal stress.
Rheon reports the applied P+N terms. The observational proxy assumes
the pressure difference at the floor applies throughout the slab and
adds the difference of ρu′² integrals. The isotropic contribution
enters modified pressure in the model, so compare the sum. The proxy
cannot close the experimental momentum balance.

| x/H | Axial observed | Axial Rheon | Shear change observed | Shear change Rheon | P+N proxy | P+N Rheon |
|---|---:|---:|---:|---:|---:|---:|
| 4–5 | −4.73 | +0.97 | −1.82 | +0.50 | −19.28 | −11.31 |
| 5–5.5 | −12.40 | −2.34 | −1.64 | −0.13 | −9.20 | −10.92 |
| 5.5–6 | −22.12 | −5.11 | +0.59 | −0.28 | −11.09 | −9.46 |
| 4–6 | −11.00 | −1.38 | −2.87 | +0.09 | −14.71 | −10.75 |

The largest difference in axial transfer occurs in the last half H.
Across all runs the modeled shear change there ranges from −0.38 to
−0.17 mPa at half height and −0.42 to −0.11 mPa at lip height. The
measured changes are +0.59 and +0.73 mPa. CFL3D gives +0.76 mPa at
half height over the entire 4–6 H reach. Agreement between two models
on this longer reach does not establish the location of shear growth.

## Check the inlet and the numerical balance

The [study driver](../../tools/graded_section_study.py) crosses donor
and limited momentum with 8 or 20 lower layers and four
[inlet profiles](voxel-inlet-gaps.md). The `linear` and `both` cases
change both flow rate and shape. The `roof` and `transfer` pair moves
0.0230 m³/s from the roof gap to the ledge gap at fixed total inflow of
7.57659 m³/s. All 16 cases replay the same 6,480 accepted intervals.
Reassigning the flow changes the lower 4–6 H result from U by just
1.16–1.74 mm/s. All cases give −37.29 to −27.84 mm/s, far from the
−57.08 mm/s inferred from measurements. These paired changes only
test the specified gaps.

The [checks](../../tools/graded_wake_sections.py) compare the three
regions with their parent, track storage, and verify face fluxes
against saved profiles. Across 133,280 flux checks the largest
difference was 9.03 × 10⁻¹⁷ m/s or less. Maximum per-step momentum
imbalance was 1.64 × 10⁻¹⁶ N·s or less. Maximum slab imbalance was
6.27 × 10⁻¹⁷ Pa or less. These checks verify accounting in the solver.
The [shear-layer comparison](voxel-shear-growth.md) follows the
upstream development from the lip through 6 H and checks stress
predictions against the measured velocity gradients.

## Reproduce

Allow about 4 GiB of working space. Reuse pinned reference directories
to skip the fetch commands. Use a fresh study and report directory.

```sh
set -eu
work=$(mktemp -d)
python3 -BS tools/backstep_reference.py --fetch "$work/ref"
python3 -BS tools/backstep_wake.py "$work/ref" --fetch
python3 -BS tools/backstep_cfl3d.py --fetch "$work/cfl"
cargo build --locked --release --no-default-features --example voxel_graded_backstep
bin=target/release/examples/voxel_graded_backstep
python3 -BS tools/graded_section_study.py "$work/ref" "$work/study" --run "$bin" --jobs 4
python3 -BS tools/graded_section_study.py "$work/ref" "$work/study" --compare "$work/report" --cfl3d "$work/cfl" --jobs 4
cargo test --locked --release --no-default-features --example voxel_graded_backstep --test voxel_layered_balance --test voxel_layered_span
python3 -BS -m unittest discover -s tools -p 'test_graded*.py'
python3 -BS -m unittest discover -s tools -p 'test_backstep*.py'
```

The report contains 2,688 cumulative records in `sections.csv`, 220
reference rows in `measured.csv` and 384 matched comparisons in
`slabs.csv`. Filter by `start_s`, `mode`, `case`, `y0` and `y1`.
Missing CFL3D entries mark unavailable data.
