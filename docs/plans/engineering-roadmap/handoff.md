# Rheon engineering roadmap handoff

**Paused at the user's request on 2026-12-13 in Vancouver.** The goal
status is `paused`. Wait for the user to resume before continuing the
work or restarting any simulations. The two long 3D processes are
suspended in memory. The steps below are for the next authorized session.

## Where to pick up

The goal is a validated general fluid solver for engineering and CAD.
The user requested continued work on the [roadmap](plan.md) with
subagents where practical. The previous [fixed-field study](../../implementation/voxel-quadratic-stress.md)
is documented. The roadmap still lists coupling as the next priority.
**Coupling is now implemented in the working tree. Finish its validation
and documentation before choosing the next change.** Leave the default
linear model in place. Turbulent loads on cut CAD walls remain unqualified.

The checkout is on branch `docs/engineering-roadmap` at `871182f`.
There are hundreds of pre-existing uncommitted and untracked files
(603 status entries at pause). Work on top of this checkout. No commits
or staging were done for this milestone. A new clone at HEAD will lack
much of the solver. Preserve the working tree and the ignored
`.generated` directories. The filesystem path contains spaces.

The air/water web demos are separate from this experimental graded
single-phase CPU solver. Two existing demo server sessions 13637 and
65978 were left alone. The [dam replay](http://127.0.0.1:8095/static/dam-release.html)
and [live dam](http://127.0.0.1:8095/dam-break?solver=rheon) were
reachable at the preceding check. For the user's concern about the
square-looking column, see [release probes](../../implementation/voxel-live.md).
The recorded 120 voxels/m run had a centre speed of 0.411 m/s downward,
39.6 mm centre-of-mass drop and 6.85 L beyond the starting front at
0.15017 s. Later wave loads remain unvalidated.

## Resume the two suspended jobs

From the Rheon repository root, set these variables in the same shell
as the commands below. All the data paths here are local to this machine.

```sh
C="$PWD/.generated/coupled.SIUON221"
Q="$PWD/.generated/quadratic.GNpIr8bW"
B="$PWD/.generated/growth.VXoq1hnH"
ref="$PWD/.generated/bfs-sources.VTbUh4in"
logs="$PWD/.generated/wake-dev.e53xo26V"
export RHEON_CUDA_HOST_CXX=/usr/bin/g++-12 CARGO_BUILD_JOBS=6 RAYON_NUM_THREADS=3
ps -o pid,ppid,stat,etime,args -p 2184170,2184183,2184184
tail -n 3 "$logs/cDriven.log" "$C/study/logs/limited_z4_s0_a2" "$C/study/logs/limited_z4_travel"
```

At 02:08 UTC on December 14 both child processes were verified in
state T after SIGSTOP. Parent 2184170 is waiting for them. The original
Codex exec session was 36193. Child 2184183 was at 88 s, step 5104,
with a 2% inlet mode. Child 2184184 was at 85 s, step 4975, with the
traveling vortex. Both target 120 s and 6480 accepted steps. If they
are still present, the following command verifies the executable, output
directory and stopped state before sending SIGCONT. If already running,
monitor them. A timeout is not a failure.

```sh
python3 - "$C" <<'PY'
from pathlib import Path
import os, signal, sys
root = Path(sys.argv[1]).resolve()
for pid, name in [(2184183, "limited_z4_s0_a2"), (2184184, "limited_z4_travel")]:
    proc = Path("/proc") / str(pid)
    if not proc.exists():
        print(name, "process gone, check output before rerunning")
        continue
    args = (proc / "cmdline").read_bytes().decode().split("\0")
    target = root / "study" / "runs" / name
    if (proc / "exe").resolve() != root / "bin" or args[2:3] != [str(target)]:
        raise SystemExit(f"Unrelated PID {pid}, leaving it alone")
    state = (proc / "status").read_text().split("State:")[1].split()[0]
    if state == "T":
        os.kill(pid, signal.SIGCONT)
    print(name, pid, state)
PY
```

If a process has gone away, check its output and the original launcher
before rerunning. For a complete run, the final log says 120 s and
`python3 -BS tools/graded_coupled_energy.py "$C/study/runs/NAME"`
succeeds. The CSVs contain diagnostics only. A terminated partial job
cannot restart from them. If needed, rerun only that missing case to
a fresh directory and point the corresponding paired input at the new
completed output. Preserve any partial evidence. The saved executable
`$C/bin` produced the other results.

```sh
# Choose the one missing name. Repeat only if both are missing.
name=limited_z4_s0_a2
case "$name" in
    limited_z4_s0_a2) set -- --inlet-mode 0.02 ;;
    limited_z4_travel) set -- --inlet-vortex 0.05 0.25 ;;
    *) exit 1 ;;
esac
retry=$(mktemp -d "$C/retry.XXXXXXXX")
"$C/bin" "$C/study/inlet/y20.csv" "$retry/$name" 4 14 0.03125 120 4 1 limited 0 \
    --growth --qcr2000 "$@" --clock "$C/study/clock.csv"
python3 -BS tools/graded_coupled_energy.py "$retry/$name" &&
    test -L "$C/paired/qcr2000/runs/$name" &&
    ln -sfn "$retry/$name" "$C/paired/qcr2000/runs/$name"
```

## Complete the study

Eight single-plane nonlinear runs finished. Their analyses are in
`$C/preview` (41 CSVs). The two full four-plane runs above remain
outstanding. A separate 12 s four-plane run with both a 0.02 m/s
disturbance and a 2% inlet mode completed in `$C/three`. The largest
energy residual was 2.05 × 10⁻¹⁵ J and the largest regional X
momentum residual was 5.34 × 10⁻¹⁷ N s.

`$C/paired/{linear,qcr2000}/runs` contains symlinks for ten matched
pairs. The linear controls come from `$B/runs` and the baseline
from `$Q/study/runs`. The new quadratic runs come from `$C/study/runs`
and the baseline with point diagnostics from `$C/points`. That rerun
matched every overlapping quadratic history byte for byte. A fresh
linear baseline with this executable also matched every existing
history file in its run. The complete ten-case report has **not** been
generated. Once both jobs have finished, run the following.

```sh
python3 -BS tools/graded_coupled_study.py "$ref" "$C/paired" --compare "$C/report" --jobs 5
python3 -BSO tools/graded_coupled_study.py "$ref" "$C/paired" --compare "$C/optimized" --jobs 5
for file in index.html summary.csv stations.csv profiles.csv energy.csv point_scores.csv shear_changes.csv
do
    cmp "$C/report/$file" "$C/optimized/$file" || break
done
```

Use fresh output paths on repeat comparisons. Expect 60 summary rows,
600 station rows, 10,740 profile rows, 30 energy rows, 48 point scores
and 192 shear-change rows, excluding headers. Inspect the interactive
report at `$C/report/index.html`. A temporary Chromium checker, if
still available, tests all case, time and station selections and makes
screenshots. Verify 300 combinations, mobile and desktop layout, and
no network requests. The earlier one-case report passed 30 real
selections. The full page is still unverified.

```sh
viewer=/tmp/rheon-coupled.Cf6nEu56
node "$viewer/check.cjs" "$viewer" "$C/report/index.html"
```

If the local artifacts are unavailable, follow the two experimental
fetch commands in the fixed-field study. Build the example and run
the full paired study in a new directory. This takes substantially
longer than resuming the existing runs.

```sh
cargo build --release --locked --no-default-features --example voxel_graded_backstep
python3 -BS tools/graded_coupled_study.py "$ref" "$C/fresh" --run target/release/examples/voxel_graded_backstep --jobs 5
python3 -BS tools/graded_coupled_study.py "$ref" "$C/fresh" --compare "$C/fresh-report" --jobs 5
```

## Implementation and evidence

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
All eight single-plane cases worsened U RMS over 179 samples.

At the 119 locations, pointwise joint normal and shear error went from
64.66% linear to 37.31% with QCR on the original fields and 41.36%
with QCR on the evolved fields. Point shear RMS alone went from
1.854 to 1.646 to 1.858 mPa. The native edge decomposition of the
applied shear RMS change in mPa was −0.19109 direct correction,
+0.05055 viscosity, +0.14711 from ∂U/∂y and −0.00220 from ∂V/∂x.
This explains the +0.00437 mPa net change. Do not present the earlier
fixed-field improvement as a prediction of coupled flow accuracy.

## Remaining verification and documentation

The full no-default-feature library run passed 395 tests with 48
ignored. The 30 example tests passed. All eight
[coupled integration tests](../../../tests/voxel_layered_coupled.rs)
passed in release, including affine shear and normal stresses, both
production rates, cancellation and common-time refinement over
8, 16, 32, 64 and 128 intervals. The independent reference calculation
needed harmonic work weighting when neighboring limiter values differ.
The remaining focused tests, strict Clippy, formatting and desktop
all-target check passed before the last two additional integration tests.
The latter passed separately with strict Clippy. The earlier Python
run passed 147 graded and 94 backstep tests in both modes. After the
shear decomposition was added, 19 focused coupled Python tests passed.
Rerun final checks on the combined tree, including both Python modes.

```sh
cargo fmt --all -- --check
cargo test --locked --offline --release --no-default-features --example voxel_graded_backstep --test voxel_layered_coupled --test voxel_layered_quadratic --test voxel_layered_balance --test voxel_sst_quadratic --test voxel_dam_release
cargo clippy --locked --offline --no-default-features --lib --tests --example voxel_graded_backstep -- -D warnings
cargo check --locked --offline --features desktop --all-targets
for mode in -BS -BSO
do
    python3 "$mode" -m unittest discover -s tools -p 'test_graded*.py'
    python3 "$mode" -m unittest discover -s tools -p 'test_backstep*.py'
done
ruff check tools/{test_,}graded_coupled*.py tools/graded_growth_compare.py
ruff format --check tools/{test_,}graded_coupled*.py tools/graded_growth_compare.py
git diff --check
```

Create `docs/implementation/voxel-coupled-stress.md`, already named
in the study tool's docstring. Link it from the layered and quadratic
implementation notes and the voxel material README. Update
[plan](plan.md), [issues](issues.md) and [execution ledger](execution-ledger.md)
with the ten paired results and the distinction between a closed
numerical energy budget and engineering validation. A useful next
investigation is to locate the change in ∂U/∂y along the separating
layer and separate pressure redistribution from turbulent transport
using matched regional momentum histories. Choose that priority after
checking the two four-plane results. Do not promote QCR to the default
on current evidence.
