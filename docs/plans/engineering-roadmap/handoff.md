# Rheon engineering roadmap handoff

**Resumed 21 December 2026.** The current priority is the
[water and air transport study](../../implementation/voxel-geometric-transport.md).
Keep the existing Surrogate Lab studies separate from new targets.

## Release checkpoint on 22 December 2026

Run `target/release/rheon-desktop --example dam-break` or see the
[Lab commands](../../../tools/lab-overlay/README.md). The moving mesh
example exports binary64 fields and per-control values. The pinned Lab
repository and datasets remain separate. Keep the new results provisional.

All 68 moving-cut tests passed. The
[pipe tests](../../../tests/voxel_moving_cut/pipe_mouth.rs) now compare
the whole translated slug to analytic overlap at every step through a
full cell in both directions. This resolves the earlier 0.786 voxel
volume discrepancy out of 54 at alignment. The water and gas cases
both keep the summed absolute error below 1e-10 voxel volumes.
The moving bracket export also matched the prescribed net water input
over all 13 frames. See the [transport study](../../implementation/voxel-geometric-transport.md#moving-mesh-and-open-flow)
for the mechanism and limits.

Keep the cup capture study separate. Longer refinement runs were
stopped at the user's request to wrap up. Partial CSVs are diagnostic
only. Check gas bypass at matched times before accepting a target.

## Current checkout

- The release changes follow `2e8aca8b` on `feat/voxel-wall-turbulence`.
  Use `git log --oneline 2e8aca8b..HEAD` for the individual changes.
  Build products and local study outputs are excluded from Git.
- New single-grid runs can use `GeometricTank::new(sim)?`. It accepts
  supported masks and cut meshes, translating solids along periodic
  axes and open faces. The live piston selects geometric transport.
  Constant surface tension now works on full cells. Static contact
  angles apply to domain walls only. Rotation, topology changes,
  subcycling, thermal coupling and capillarity at cut surfaces
  are outside this path. Existing donor recordings and the pinned
  sibling Lab repository have been preserved.
- The [rising gas study](../../implementation/voxel-rising-gas.md)
  is in `.generated/rise.AT34ljhP`. Open `rising-air.html` or unpack
  `rising-air-study.zip`. Use the new patches in this directory for
  clean checkouts. The isolated interaction adapter accepts an
  explicit `--liquid-f64` input after the output path. Do not replace
  a pinned historical dataset.
- The earlier nine-scene study is in `.generated/drain.rdOhm9Ut`. Open
  `water-air.html` for all nine scenes. Compare current PLIC with
  earlier PLIC or donor transport. `B-runs` has the latest standard
  captures and `new` has current cut and matched pool histories.
  `water-air-study.zip` includes the inputs, drivers and patches.
  Use `lab-geometric.patch` only with a new solver pin. Both Lab
  recorders matched the corresponding new diagnostic captures.
- Wall orientation history reduced the stepped bowl residual from
  2.068 L to 0.56 mL after 7 s. The cut control has a different
  exterior and volume. At 0.5 s a finer grid captured about half
  as much gas inside the cup. The `rise` controls also show different
  radial distributions without a cup. All three grids have now run
  both initial shapes. The sphere reduces the spread in captured gas
  to 5.03 L at 0.5 s. Next track the original submerged charge as it
  enters the upper gas region and compare later capture and bypass.
  Keep this case out of reference training data.
- The [coupled wake rerun](../../implementation/voxel-coupled-stress.md)
  completed all 20 cases. Local `study`, `report` and `optimized`
  in `.generated/stress-retry.q3ZA8T9N` contain the histories and identical reports.
  The measured and computed shear forcing have opposite signs over the
  upper full-length support. Linear SST remains the default.

The [execution record](execution-ledger.md) lists checks and limitations.

## Historical notes from the December 15 pause

The restart work described below was completed on December 21.
The old partial histories remain available for comparison.

## Evidence on this machine

Run commands from the repository root in Bash. Keep paths quoted.
The ignored `.generated` tree includes the inputs and historical runs
referenced by symlinks under `$C/paired`. Preserve the symlink targets.

```sh
C="$PWD/.generated/coupled.SIUON221"
R="$PWD/.generated/stress-validation.01q21YGk"
ref="$PWD/.generated/bfs-sources.VTbUh4in"
logs="$PWD/.generated/wake-dev.e53xo26V"
export RHEON_CUDA_HOST_CXX=/usr/bin/g++-12 CARGO_BUILD_JOBS=6
export RAYON_NUM_THREADS=3 OMP_NUM_THREADS=1 OPENBLAS_NUM_THREADS=1
```

| Location | What can be used |
|---|---|
| `$C/paired` and `$C/report/index.html` | Completed ten pairs **before** the edge bound. Both previously suspended four-plane cases reached 120 s and 6,480 accepted steps. The offline viewer passed 300 selections in Chromium across the layout checks. |
| `$C/report/*.csv` | 60 summaries, 600 station results, 10,740 profile samples, 30 energy windows, 48 point scores and 192 shear changes. There are no regional histories or edge counts in this data. |
| `$R/baseline` | Rebuild of the earlier coupled baseline before the edge changes. Its overlapping histories matched the earlier run byte for byte. |
| `$R/study` | Interrupted run with `$R/final`. Launcher session 36358 exited 143. Fourteen of twenty runs started, none reached 120 s. The latest log times were 17–103 s. Diagnostics are partial CSVs without restart state. |
| `$R/study/{linear,qcr2000}/logs` | Per-case progress. The launcher log `$logs/ePaired.log` can be empty because the first pair did not finish. |
| `$logs/resumeRust.log` and `$logs/resumePython.log` | Checks before the latest edge and regional edits. |

The previous dam and paddle web demo work is separate. The previous
demo server sessions ended. For the user's concern about the square
water column at high voxel density, see the
[release probes](../../implementation/voxel-live.md). The recorded
120 voxels/m run had a centre speed of 0.411 m/s downward, 39.6 mm
centre-of-mass drop and 6.85 L beyond the starting front at 0.15017 s.
Later wave loads remain unvalidated.

## December 15 changes

- Opposing staggered velocity gradients could cancel in the cell average
  while the shear applied at an edge exceeded the turbulent kinetic
  energy bound. An alternating velocity test produced roughly 4, 8 and
  16 times k as the spacing halved. The opt-in model now bounds the
  **modeled** mixed shear per unit density on each active edge.
  The total is `ν s + clamp((H − ν) s + c, −B, B)`, where s is the mixed
  strain rate, H the harmonic total kinematic viscosity, c the lagged
  correction and B the volume-weighted mean of incident old k. This
  necessary condition alone cannot establish full tensor realizability.
- The explicit XZ and prescribed rows use the applied shear directly.
  Implicit XY and YZ rows first try the original tridiagonal result.
  If it violates the bound, `Line::solve_bounded` solves the piecewise
  linear law with a line search. Failure after 64 iterations rejects
  the step. The dissipation used for k and ω is reduced consistently.
  The correction retains its zero-work identity at the old velocity.
  Check the same traction in momentum, shear sampling and the budgets.
- `QuadraticReport.limited_edges` and the final three columns of
  `coupled.csv` count limited YZ, XZ and XY rows independently of
  cell limiting. [Energy checks](../../../tools/graded_coupled_energy.py)
  accept both schemas, validate counts and handle the nonzero initial
  state of the 3D inlet mode. Absent historical counts are unknown.
  The study rejects mixed schema versions. Shear checks now verify
  coverage, signed contributions and agreement with both stress laws.
- The [example](../../../examples/voxel_graded_backstep.rs) supports
  `--growth [--stresses] --regions [--qcr2000]`. The paired launcher
  adds `--regions` to the eight single-plane pairs. Each accepted interval
  records X momentum in eight adjacent segments and their union from
  x/H = 1 to 6 at four floor-to-face heights. Use actual recorded face
  positions. The comparator checks clocks, shared fluxes, storage,
  additivity and top flow against the saved U profiles. Signed deltas
  are QCR2000 minus linear. Pressure is modified pressure. Centered
  advection is diagnostic only. The new output is `regions.csv`.
  The completed December 21 comparison checked these on all eight planar pairs.

## Verification commands

The [implicit line test](../../../src/voxel_material/layered/stress/bounded/tests.rs)
checks the nonlinear solve independently. Use fresh output directories
when repeating the paired runs.

```sh
cargo fmt --all -- --check
cargo test --locked --offline --release --no-default-features \
  --example voxel_graded_backstep --test voxel_sst_quadratic \
  --test voxel_layered_point --test voxel_layered_tangents \
  --test voxel_layered_span --test voxel_layered_balance \
  --test voxel_layered_inlet_modes --test voxel_layered_quadratic \
  --test voxel_layered_coupled --test voxel_layered_edge_bound \
  --test voxel_layered --test voxel_dam_release
cargo clippy --locked --offline --no-default-features --lib --tests --example voxel_graded_backstep -- -D warnings
cargo check --locked --offline --features desktop --all-targets
cargo test --locked --offline --no-default-features --lib -- --test-threads=5
for mode in -BS -BSO
do
    python3 "$mode" -m unittest discover -s tools -p 'test_graded*.py'
    python3 "$mode" -m unittest discover -s tools -p 'test_backstep*.py'
done
ruff check tools/{test_,}graded_coupled*.py tools/graded_growth_compare.py
ruff format --check tools/{test_,}graded_coupled*.py tools/graded_growth_compare.py
git diff --check
```

If the local experimental inputs are missing, follow the two fetch
commands in the [fixed-field study](../../implementation/voxel-quadratic-stress.md)
and set `ref` to the new input directory. Use fresh output paths.
Keep the printed directory name so analysis can be retried separately.

```sh
work=$(mktemp -d "$PWD/.generated/stress-retry.XXXXXXXX")
echo "$work"
cargo build --release --locked --offline --no-default-features --example voxel_graded_backstep
cp target/release/examples/voxel_graded_backstep "$work/bin"
python3 -BS tools/graded_coupled_study.py "$ref" "$work/study" --run "$work/bin" --jobs 14
```

Wait for successful completion of all twenty runs. Standard and half
clocks have 6,480 and 12,960 steps respectively. Check the first
complete baseline pair directly if the full regional comparison fails.

```sh
python3 -BS tools/graded_coupled_regions.py "$ref" \
    "$work/study/linear/runs/limited_x4_y20" \
    "$work/study/qcr2000/runs/limited_x4_y20" > "$work/baseline-regions.csv"
python3 -BS tools/graded_coupled_study.py "$ref" "$work/study" --compare "$work/report" --jobs 5
python3 -BSO tools/graded_coupled_study.py "$ref" "$work/study" --compare "$work/optimized" --jobs 5
for file in index.html summary.csv stations.csv profiles.csv energy.csv point_scores.csv shear_changes.csv regions.csv stress_curl.csv shear_curl.csv
do
    cmp "$work/report/$file" "$work/optimized/$file" || break
done
```

The 241 common histories matched the earlier data when excluding
new columns. The original edge counts were absent. The current run
recorded zero limited edges. The local `check.cjs` script in the
December 21 output directory exercises the complete offline report.

## Earlier coupling study and results before the edge bound

- [Coupled operator](../../../src/voxel_material/layered/coupled.rs)
  and [stress update](../../../src/voxel_material/layered/stress.rs).
  Call `enable_quadratic_stress()` before the first accepted step.
  The original linear model remains the default. The correction uses
  the old staggered velocity gradient. Each cell averages the four
  incident mixed rows, assigning zero to missing wall rows. The
  volume-weighted transpose returns each correction to the same rows.
  Both momentum components share each mixed stress. The pointwise
  `quadratic_balance()` diagnostic uses a different gradient stencil.
- The realizability factor scales the turbulent viscosity in the
  momentum rows. Harmonic edge viscosity includes molecular viscosity.
  For the k and ω sources the shared strain argument is scaled before
  applying the original SST cap. The unscaled SST viscosity is retained
  for diffusion and the production law. The normal isotropic stress
  remains in modified pressure. The extra term is lagged. Its work
  vanishes on the old state, with signed splitting work on the actual
  stage velocities. Stability for arbitrary time steps is unproven.
- [Kinetic audit](../../../src/voxel_material/layered/energy.rs)
  covers advection, pressure predictor, explicit and implicit stresses,
  prescribed inlet work, walls and projection. `quadratic_report()`
  publishes only accepted steps. The optional workspace shares the
  memory cap. The example accepts `--qcr2000` after
  `--growth [--stresses]` and before inlet flags or `--clock`.
  It writes `coupled.csv` for every accepted interval. `--stresses`
  alone still performs diagnostics only.
- [Paired study](../../../tools/graded_coupled_study.py) combines
  [energy checks](../../../tools/graded_coupled_energy.py),
  [matched measurements](../../../tools/graded_coupled_compare.py),
  [shear decomposition](../../../tools/graded_coupled_shear.py)
  and the offline viewer. Only the single-plane runs can separate
  applied products from their factors using the current saved fields.
  The change in RMS error uses the exact difference of squares and a
  symmetric split of viscosity times strain. This is an accounting
  identity. It does not establish causality.

The 4 cells/H, 20 lower plus 64 upper layers, limited momentum baseline
gave the following results over 80–120 s. The experimental reattachment
is 6.26 ± 0.10 H in the [reference](../../implementation/voxel-backstep-reference.md).

| Quantity | Linear | Coupled |
|---|---:|---:|
| Reattachment in H | 6.7388 | 6.6201 |
| Lower pressure coefficient RMS error | 0.01289 | 0.01406 |
| Skin friction coefficient RMS error | 0.000299 | 0.000235 |
| U RMS error at 179 locations, m/s | 0.06135 | 0.06698 |
| V RMS error at 179 locations, m/s | 0.02727 | 0.02801 |
| Applied modeled shear RMS error at 179 locations, mPa | 1.715 | 1.693 |
| Applied modeled shear RMS error at 119 matched locations, mPa | 1.8835 | 1.8879 |

Halving the clock moved coupled reattachment to 6.6221 H and reduced
summed absolute split work from 5.24 × 10⁻⁵ to 2.39 × 10⁻⁵ J.
Only 57 of 6480 baseline intervals required limiting, the last at
1.78125 s. Peak kinetic residual was 2.09 × 10⁻¹⁵ J. On the finer
8 cells/H half clock, reattachment moved from 6.6264 to 6.5117 H.
All ten pairs worsened U RMS over 179 samples. In the two four-plane
runs, reattachment shifted from 6.7373 to 6.6173 H with the 2% inlet
mode and from 6.7205 to 6.6017 H with the traveling vortex. Their U
errors rose from 0.06130 to 0.06687 and 0.06058 to 0.06620 m/s,
respectively. Use `growth_u_rmse` for these comparisons. The older
`u_rms` field uses different locations.

At the 119 locations, pointwise joint normal and shear error went from
64.66% linear to 37.31% with QCR on the original fields and 41.36%
with QCR on the evolved fields. Point shear RMS alone went from
1.854 to 1.646 to 1.858 mPa. The native edge decomposition of the
applied shear RMS change in mPa was −0.19109 direct correction,
+0.05055 viscosity, +0.14711 from ∂U/∂y and −0.00220 from ∂V/∂x.
This explains the +0.00437 mPa net change. Do not present the earlier
fixed-field improvement as a prediction of coupled flow accuracy.
