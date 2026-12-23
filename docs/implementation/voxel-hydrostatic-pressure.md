# Gravity, pressure and voxel density

**Use the split for experiments.** Specifying the acceleration due to
gravity lets the pressure solver preserve equilibrium on a cut grid.
The same idea removes a spurious current at a 2∶1 refinement boundary.
In the bracket tests the resulting surface force follows the expected
pressure shift closely. A mass and aperture discrepancy still appears
in the momentum and power budgets. The standard simulation, desktop,
recording and replay settings remain unchanged.
The [wet mass study](voxel-wet-mass.md) checks how redistributing the
volume of blocked links changes both force and local acceleration.

## Separate a known pressure head

Consider one stationary cut mesh with a single pure fluid of density ρ.
Use the convention H(x) = ρ g · (x − origin) and write p = q + H + C.
Here p is total pressure, q is the part the solver must determine, and C
is a constant. On a periodic axis gravity drives flow through the domain.
Set that component to zero in H and leave its impulse in the predictor.

Use `MaterialProjectionWorkspace::project_cut_hydrostatic` with a
predictor **already including** the interval's gravitational acceleration
on free faces. The comparison removes Δt g on the interior open faces
and pressure ends, then uses the [aperture operator](voxel-pressure-work.md)
on q. Supply the physical gravity vector in m/s² and the interval in
seconds. The method validates the original predictor before lifting
boundary data. It reuses the pressure and velocity buffers and checks
the final divergence. The projection alone cannot advance a simulation.

An imposed pressure specifies total p. The first pressure sample fixes C.
At each reservoir sample compute qₑ = pₑ − Hₑ − C on the physical plane.
For outward sign s and spacing h, add −s Δt qₑ / (ρ h/2) to the normal
predictor before the homogeneous pressure solve. This matters when
gravity lies along a reservoir plane. Even with a constant pₑ the
reduced boundary data vary. Prescribed velocities and walls keep their
usual treatment. The result exposes p on wet cells, with a free
constant in a sealed domain. Residuals refer to the reduced system.

### Check the power on each velocity

Use `state.cut_hydrostatic_work_for(p, u, gravity_m_s2)` with the
returned total pressure and velocity. For an interior link let A be its
opening, V the mean adjacent wet volume, B = V/h, and Δ the right value
minus the left value. The velocity mass is ρV. For a pressure end use
the half spacing and B = A. In a nonperiodic direction ΔH = ρ g h.

| Contribution | Value on a free link |
|---|---|
| Applied pressure force | −A Δq − B ΔH |
| Known body force | B ΔH |
| Net force | −A Δq |
| Potential transported by volume flux | A ΔH u |
| Power from the body force | B ΔH u |
| Pressure power less divergence and end terms | (A − B) ΔH u |
| Reaction adjustment to the cell pressure force | (B − A) ΔH |

Sum signed contributions and also sum absolute values before cancellation.
The dynamic pressure work closes on a divergence-free sealed flow. The
flux of potential can still differ from the work of gravity. The same
discrepancy appears in total pressure power with opposite sign to the
excess body power. The kinetic energy change from the original predictor,
plus ½ Σ ρV (u − u*)², equals the time step times applied **pressure**
power at the final velocity. The use of the original predictor counts
the body impulse once.

For the momentum reaction, add `reaction_correction_n` to the
`cell_n` result of `cut_pressure_balance_for(p)`. Compare this with
the net exterior pressure force less the computed pressure force on
free velocities. Surface integration using the linear pressure
reconstruction is another estimate. A blocked velocity can own half
of a wet cell and carry no pressure impulse. This explains why the
momentum reaction can differ from an exact surface integral even when
the pressure itself is exact.

## Sealed bracket

The [bracket](../../examples/scenes/cut-bracket.obj) displaces 0.08778 m³
in a one metre cube. Density is 2 kg/m³ and the projection spans 10 ms.
Let T = (1.10, −0.43, 0.61) Pa/m and D = (0.31, 0.22, −0.16) Pa/m.
The exact force is −0.08778 times the target total pressure gradient
in newtons. The moving target uses the same integrated divergence-free
field as the [previous controls](voxel-pressure-work.md#what-is-being-tested).

| CSV case | Velocity target | ρg | Target ∇q | Acceleration added to target |
|---|---|---|---|---|
| hydro | Rest | T | 0 | T/ρ |
| flow | Moving | T | 0 | T/ρ |
| dynamic | Moving | 0 | D | D/ρ |
| loaded | Moving | T − D | D | T/ρ |
| matched | Moving | T − D | D | (T − D + D A/B)/ρ |

The last case deliberately matches the discrete operator. This is an
algebra check. Only the example stores a separate full field for the
dynamic control. The loaded case compares every velocity and every
wet pressure with that control after removing the expected head and
the pressure gauge. For the density study, use the physical forcing
in the loaded case. Both this case and flow use exactly the same input
velocities as the earlier standard and aperture controls.

### Resolution and placement

Results from CUDA multigrid for the centred loaded case. Velocity RMS
weights each face by its staggered volume. Pressure RMS weights wet
cells by volume after removing the mean error. Peak velocity is the
largest absolute component error. All force errors are vector norms.

| Voxels/m | Velocity RMS (µm/s) | Peak (mm/s) | Pressure RMS (µPa) | Surface (mN) | Reaction (mN) | Absolute power mismatch (nW) |
|---:|---:|---:|---:|---:|---:|---:|
| 16 | 28.269 | 0.698 | 806.416 | 2.357 | 4.447 | 5401.4 |
| 32 | 9.171 | 0.494 | 207.727 | 0.936 | 6.663 | 942.56 |
| 64 | 8.696 | 0.973 | 101.270 | 0.731 | 2.066 | 338.22 |
| 96 | 7.111 | 1.037 | 54.021 | 0.454 | 1.381 | 167.75 |
| 100 | < 0.000001 | < 0.000001 | < 0.000001 | < 0.000001 | 3.250 | 0 |
| 128 | 3.687 | 0.950 | 24.164 | 0.217 | 1.744 | 54.05 |
| 156 | 2.074 | 0.520 | 20.511 | 0.230 | 1.373 | 38.69 |
| 192 | 2.527 | 0.681 | 21.758 | 0.268 | 0.678 | 36.29 |
| 228 | 2.065 | 0.950 | 10.161 | 0.124 | 0.988 | 17.12 |
| 256 | 1.263 | 0.520 | 9.843 | 0.142 | 0.843 | 14.46 |

For the [24 matched increases](voxel-pressure-work.md#compare-the-same-wall-alignment)
of 100 voxels/m the RMS speed error fell by 39–86%. Pressure RMS,
surface and reaction errors and absolute power mismatch also fell in
all 24 comparisons. Peak face error fell in just three pairs and
changed by less than 0.4% in every pair. The 128 to 256 increase
also changes fractional alignment. The 128 to 228 pair isolates
density more closely. At 100/m every plane aligns.

Across 53 CUDA and 21 CPU geometries and placements, adding the head
to the dynamic control changed velocity by at most 1.73 × 10⁻¹³ m/s
and reduced pressure by at most 4.67 × 10⁻¹³ Pa in a common gauge.
All hydro and flow cases took zero pressure iterations. The peak
velocity error was zero at rest and below 1.74 × 10⁻¹⁸ m/s in flow.
The matched case recovered the field within 4.70 × 10⁻¹³ m/s.

At 128/m, flow had 31.81 nW of absolute mismatch and −0.356 nW
signed. The standard gradient gave essentially the same result.
In the loaded case the split left 54.05 nW absolute and +5.945 nW
signed. Assigning an unknown dynamic pressure gradient to gravity
would hide an error in the velocity. Use only independently known
body acceleration. The split does not resolve the underlying work
discrepancy.

## Refinement boundary

On a 2∶1 tile with four fine neighbours, keep the mean pressure update.
For the zero-mean normal velocities use
`enable_hydrostatic_subface_pressure()` after enabling two-way shared
advection with positive pressure passes. The projection inside each
grid stays standard. This is a separate test from the sealed cut mesh.

For each subface, subtract the transverse head ρ g · δ from the fine
pressure deviation. The tangential components of δ are ±¼ of each
coarse tangential spacing. Apply this reduced pressure difference
over a quarter of the coarse normal spacing, using the existing
[fine half mass](voxel-pressure-work.md#pressure-work-at-a-refinement-boundary).
Use the parent's periodic axes even at an interior block face. The
removed work remains in `trace_work_j`. It sums the signed outward
area times interval, transverse head and normal speed deviation.
The sum of applied, residual and trace work still measures the
original pressure and velocity covariance.

With two pressure passes and oblique gravity the largest speed
at rest across the CPU and CUDA tests was 6.96 × 10⁻¹³ m/s. The
previous unsplit test reached 2.336 × 10⁻³ m/s on interface faces
even with eight passes. In a channel with both X pressures imposed,
transferring the nonperiodic acceleration to the outlet pressure
changed speed by at most 4.44 × 10⁻¹² m/s. The stretched channel
still needs iterations. With 1, 4 and 16 passes the peak residual
in the variations was 8.51, 3.92 and 0.567 mm/s respectively.

### Transient bracket

Use ρ = 1 kg/m³, a 0.1 m/s inlet, a fixed pressure outlet and free-slip
lateral boundaries. Compare no acceleration with +1 m/s² in X over three
1 ms steps. The expected pressure shift is ρ g (x − 1 m), so the X
pressure force should change by −87.78 mN. This comparison works because
the head is constant over the pressure outlet. Tangential gravity would
give a different boundary value problem.

The following are peak absolute errors in the change of the surface
pressure force, plus the absolute peak interface pressure work residual
with gravity. Aperture uses all fine pressure deviations. Split removes
the transverse head. Both use coupled inlet initialization, shared
viscosity and identical clocks. Each nested run uses half the stated
density on the coarse grid.

| Fine voxels/m | Passes | Aperture (mN) | Split (N) | Aperture work (nJ) | Split work (nJ) |
|---:|---:|---:|---:|---:|---:|
| 32 | 2 | 5.532 | 4.27 × 10⁻¹³ | 621.7 | 1.150 |
| 32 | 8 | 5.558 | 4.26 × 10⁻¹³ | 3.903 | 8.227 |
| 64 | 2 | 2.89 | 6.50 × 10⁻¹³ | 339 | 6.03 |
| 64 | 8 | 2.82 | 6.96 × 10⁻¹³ | 1.21 | 3.01 |
| 128 | 2 | 1.480 | 6.47 × 10⁻¹³ | 161.4 | 6.269 |
| 128 | 8 | 1.381 | 6.52 × 10⁻¹³ | 0.368 | 1.424 |

The split restores the expected force change while the work residual
can increase. At eight passes the peak difference in X momentum at
128/m drops from 20.96 µN·s to 1.23 × 10⁻¹⁵ N·s or less. The inferred
reaction error goes from 0.051 to 1.326 mN. This smaller aperture
reaction error coincides with the wrong motion and pressure shift.

For both uniform and split grids, the X reaction shift differs from
the expected surface change by −ρ g times the blocked wet volume.
Its magnitudes are 5.074, 1.276 and 1.326 mN with increasing density.
The placement effect explains the small increase at 128/m. This
test of a known pressure change cannot validate absolute transient
drag or wall stress. A work-consistent treatment of dynamic transverse
pressure variation remains open.

## Reproduce the checks

From the repository root, use the release examples and the
[CSV checker](../../tools/pressure_split.py). The CPU option requires
no CUDA device. Replace the build features with `parallel` and use
`cpu-mg` throughout for that subset.

```bash
cargo build --locked --release --features cuda,parallel \
    --example voxel_pressure_work --example voxel_wall_refinement
out=$(mktemp -d)
bin=target/release/examples
"$bin/voxel_pressure_work" cpu-mg 32 0.25 --gravity-split > "$out/test.csv"
python3 -B tools/pressure_split.py "$out/test.csv"
cargo test --locked --release --features cuda,parallel --test voxel_hydrostatic_contract \
    -- --include-ignored
cargo test --locked --release --features cuda,parallel --lib \
    pressure_tests::subface -- --include-ignored --nocapture --test-threads=1
```

For a sweep repeat at 16, 32, 64, 96, 116, 128, 132, 156, 164, 192,
196, 228 and 256/m, at X shifts of 0, −¼, +¼ and +½ cell. Add 100/m
at zero shift. Use CUDA multigrid for all runs and CPU multigrid
through 128/m except 116/m. The checker accepts multiple files. Keep
the original CSV mode without `--gravity-split` in a separate directory
for `tools/pressure_work.py`. The full-field comparison in the example
uses additional host memory and a 64-bit build at high resolutions.

For the inlet, compare a fresh pair of reference and nested histories
for each acceleration and density. Set the fine density to 32, 64 or
128/m. The example below uses eight passes. Repeat with two.

```bash
wall=target/release/examples/voxel_wall_refinement
n=32
out=$(mktemp -d)
for g in 0 1
do
    common=(--inlet=.1 --end-time=.003 --gravity-m-s2="$g,0,0")
    base="$out/$g"
    "$wall" cuda-mg "$n" uniform --steps=3 "${common[@]}" \
        --history-csv="$base.history.csv" --budget-csv="$base.budget.csv"
    cases=()
    for mode in adjoint-subfaces hydrostatic-subfaces
    do
        "$wall" cuda-mg "$((n/2))" "$((n/16))" "${common[@]}" \
            --two-way --pressure-passes=8 --"$mode" --shared-viscosity \
            --coupled-inlet --schedule="$base.history.csv" \
            --history-csv="$base-$mode.history.csv" --budget-csv="$base-$mode.budget.csv"
        cases+=("$mode=$base-$mode.budget.csv")
    done
    python3 -B tools/bracket_composite.py --reference "$n=$base.budget.csv" \
        --split-s .001 "${cases[@]}"
done
```

Keep the log with the CSV files. The X budget records the gravity
impulse while the log includes all three acceleration components.
The pressure response analysis in `tools/bracket_response.py` assumes
zero gravity. The inlet defaults to zero acceleration and the
periodic example defaults to unit X acceleration.

The [tangential pressure study](voxel-pressure-moments.md) extends this
comparison to pressure variation from the flow itself. It measures the
velocity change on both grids and compares the work in two different
velocity descriptions.
