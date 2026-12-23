# Turbulent plate with graded wall spacing

**Concentrating the same 128 layers near the wall reduces the first
friction deficit from 17.28% to 4.80%.** With 16 axial cells, turbulent
kinetic energy still differs from the independent reference by 30.78%
RMS. A denser axial mesh helps some quantities. At 128 axial cells
the speed discrepancy is 1.50% and the energy discrepancy is 28.06%
at that station. The second station's friction error grows slightly
with axial refinement. The results apply to an attached smooth plate
with a prescribed turbulent inlet. Separated flow and turbulent
loads on arbitrary CAD walls remain open.

## Method

The [new driver](../../examples/voxel_graded_sst.rs) runs the
[pressure-top solver](voxel-pressure-top.md) with the same
inlet physics as the [uniform donor control](voxel-sst-developing.md).
Use ρ = 1 kg/m³, U∞ = 1 m/s and ν = 2 × 10⁻⁶ m²/s. The domain is
1 m long, 32 mm high and 40 mm wide with four periodic span cells
unless stated otherwise. The span starts uniform. The calculation
advances the SST-2003m mean flow. It does not resolve turbulent eddies.

Use the [pinned KTH data](../../tools/plate_reference.md) from
[Schlatter and Örlü, JFM 659](https://doi.org/10.1017/S0022112010003113),
including the [2012 profile update](https://www.mech.kth.se/~pschlatt/DATA/).
The files also credit Schlatter et al., *Bulletin of the American
Physical Society* 54(19) (2009), p. 59, and Li and Schlatter (2011)
for the energy budget.

* The [inlet tool](../../tools/plate_feed.py) reads the velocity
  and k budget tables at Reθ = 677.452 only. It integrates U, k and
  dissipation ε over the actual intervals and sets ω = ε/(0.09 k)
  using layer means. The prescribed V is sampled on each upper face.
  This conversion of ε to ω is an assumption. The initial U, k and ω
  extend along X with V = W = 0.
* Use yⱼ = H expm1(g j/N)/expm1(g) for g > 0, or yⱼ = Hj/N when
  g = 0. N is the number of wall-normal layers. Larger g places
  more layers near the plate and fewer near the upper opening.
* The lower wall has no slip. Both openings at X+ and Y+ have zero
  modified pressure. Backflow uses extrapolated tangential speeds,
  k = 10⁻⁸ m²/s² and ω = 10 s⁻¹. Momentum advection uses donor
  values. The default comparison time is 2 s with Δt = 2.5 ms.
* The [independent comparison](../../tools/plate_graded.py) uses
  two downstream DNS profiles at Reθ = 1006.534 and 1420.96. The
  tables lack exact X locations. The [continuity estimate](../../tools/plate_stations.py)
  gives x = 0.29079 and 0.68847 m. The alternative based on the
  momentum integral gives 0.29149 and 0.69863 m. Both estimates
  are reported. Changing the estimate moved the friction bias by
  at most 0.165 percentage points over these 67 cases.
* Interpolate the simulated fields in X before deriving quantities.
  Compare slab averages of U and k with relative RMS weighted by
  physical widths, using centres up to the DNS δ99. Use the first
  centre speed divided by its wall distance for friction. The
  sampling control applies the same formula directly to the DNS
  slab averages. The quoted y⁺ uses the DNS friction velocity.
  Growth is the change in Reθ from the sampled inlet, using the full
  finite-height integral of U(1 − U) for these unit speed cases.
  Negative bias means a low prediction.

## Holding cell count fixed

Use 16 X cells. The following comparisons use the continuity offsets.
Both locations share the same inlet and each result uses the same
2 s sampling time. Speed, k and growth in this table refer to the
first location.

| N | g | First y⁺ | Friction bias 1 | Friction bias 2 | U RMS | k RMS | Growth bias |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 64 | 0 | 5.772 | −25.00% | −22.53% | 2.60% | 43.11% | −28.23% |
| 64 | 3 | 0.929 | −11.27% | −9.27% | 1.75% | 35.61% | −15.80% |
| 128 | 0 | 2.886 | −17.28% | −15.55% | 2.12% | 39.40% | −21.12% |
| 128 | 3 | 0.459 | −8.12% | −6.24% | 1.73% | 33.26% | −13.08% |
| 128 | 4 | 0.219 | −6.34% | −4.53% | 1.71% | 31.93% | −11.54% |
| 128 | 6 | 0.044 | −4.80% | −3.08% | 1.75% | 30.78% | −10.23% |
| 256 | 0 | 1.443 | −13.05% | −11.07% | 1.81% | 36.88% | −17.44% |
| 256 | 6 | 0.022 | −4.51% | −2.79% | 1.78% | 30.51% | −9.98% |

With 128 layers the first-station friction error caused by sampling
the DNS profile alone falls from 2.09% at g = 0 to less than 0.0001%
at g = 6. The remaining error includes the simulated field and the
uncertain inlet and reference locations. Doubling N from 128 to 256
at g = 6 changes friction bias by only 0.30 points at the first
station and slightly increases the U error.

## Streamwise and boundary checks

Hold N = 128 and g = 6.

| X cells | Friction bias 1 | Friction bias 2 | Growth bias 1 | Growth bias 2 | U RMS 1 | k RMS 1 |
|---:|---:|---:|---:|---:|---:|---:|
| 16 | −4.80% | −3.08% | −10.23% | −8.45% | 1.75% | 30.78% |
| 32 | −4.11% | −3.14% | −6.21% | −6.25% | 1.57% | 29.05% |
| 64 | −3.95% | −3.22% | −3.95% | −5.10% | 1.51% | 28.37% |
| 128 | −3.90% | −3.24% | −2.92% | −4.57% | 1.50% | 28.06% |

Compare with the 32 × 128 case. Halving Δt changed the two friction
biases by less than 0.003 percentage points. Doubling the end time
to 4 s changed them by less than 0.016 points. Moving X+ to 1.25 m
at the same axial spacing changed them by less than 0.001 points.
Adding layers above the original 128 to reach 143.69 mm at N = 160
and g = 7.5 changed them by less than 0.031 points. The first growth
bias changed from −6.21% to −7.97% in that height experiment. The
finite-height integration itself also changes with the domain.

Across 58,400 intervals the largest absolute divergence was below
2.28 × 10⁻¹³ s⁻¹. The largest modeled strain work mismatch was below
5.43 × 10⁻²⁰ m²/s² per interval. The thin layers increase the
magnitude of opposing wall and destruction terms in ω. In the
64 × 256 case at g = 6, the summed wall input was 2.18 × 10¹¹ s⁻¹,
the final mean ω was 1.24 × 10⁴ s⁻¹ and the accumulated absolute
budget mismatch was 1.10 × 10⁻⁴ s⁻¹. The largest single-step ω defect
was below 1.80 × 10⁻⁷ s⁻¹.

The [paired momentum study](voxel-graded-transport.md#smooth-plate)
repeats eleven settings with the optional `limited` argument after
the time step. It finds smaller k errors and larger U and growth
errors at both estimated positions. The default is `donor`.

For separated flow, see the [graded backward-facing step](voxel-layered-step.md).
That comparison uses the height of the first cells at the two floors
and the lip, and monitors the reversal of the wall shear.

## Reproduction

Use two separate private directories for the inlet and comparison
data. The fetch commands check the reference file hashes. Subsequent
calculations are offline.

```sh
work=$(mktemp -d)
python3 -B -S tools/plate_feed.py --fetch "$work/inlet"
python3 -B -S tools/plate_reference.py --fetch "$work/dns"
cargo build --locked --release --no-default-features --example voxel_graded_sst
python3 -B -S tools/plate_graded.py feed "$work/inlet" 128 .032 500000 6 > "$work/in.csv"
target/release/examples/voxel_graded_sst "$work/in.csv" 32 1 2 .0025 > "$work/field.csv" 2> "$work/budget.log"
python3 -B -S tools/plate_graded.py compare "$work/dns" "$work/field.csv"
python3 -B -S -m unittest discover -s tools -p 'test_plate*.py'
```

The comparison emits four rows per file. It checks field order,
common bounds, physical values and coverage before writing output.
The [tests](../../tools/test_plate_graded.py) include agreement with
the uniform analysis, integration at changing thickness and rejection
of incomplete and inconsistent fields.
