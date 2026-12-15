# Comparing an open SST plate simulation with DNS

Use [plate_compare.py](plate_compare.py) on complete half-second
snapshots from the [open plate example](../examples/voxel_sst_plate.rs).
The [reference guide](plate_reference.md) identifies the
[Schlatter and Örlü DNS](https://doi.org/10.1017/S0022112010003113)
and explains the units, acquisition and limitations. The comparison
uses actual momentum thickness Reynolds numbers from the DNS headers.
It does not locate transition or establish a common virtual origin.

## Commands

Run at the repository root with Python 3.10 or newer. Given a checked
`dns` directory and four snapshots in each input file, use

```sh
python3 -B -S tools/plate_compare.py report dns plain32.csv work32.csv --samples 4
PYTHONPATH=tools python3 -B -S -m unittest tools/test_plate_compare.py
```

For Python, use `run = plate_compare.read(path, expected_samples=4)`,
then `plate_compare.tables(run, plate_reference.load("dns"))`.
The run contains the configuration and a sequence of samples. Each
sample carries interval statistics and columns in increasing X order.
Within a column each cell contains u, v, k, ω and pressure in increasing
Y order, averaged across the periodic span.

The CLI replaces four derived CSVs in a dedicated output directory.
Keep input files separate and use unique file stems as case names.
A failed command returns a nonzero status. Regenerate all four files
after a write failure. The reader accepts the original driver header
and the extension with a final `matched` column. Its absence denotes the
original cell-centred strain production rule.

## Histories and checks

**history.csv** reports each accepted snapshot. `steps` counts from
startup. `interval_steps`, retries, extrema, source terms and work cover
only the preceding 0.5 s. Work and k exchanges are specific energies
in m²/s², averaged over the volume. The signed interval residual is

```text
k_balance = k_after − k_before − produced + k_sink − k_wall − k_in + k_out
```

`eddy_work` subtracts molecular work from total bulk strain loss. Both
exclude the exterior wall terms. The matched case checks this against
the uncapped production. The limiter may reduce `produced` on either
path. A small residual verifies the scalar accounting and gives no
independent estimate of friction accuracy.

The reader checks that every cell occurs once in the expected sequence,
repeated metadata agree, input values are finite, k is nonnegative and
ω positive. It checks consecutive snapshot times, cumulative step counts,
retry limits, feasible step extrema, divergence and the outgoing scalar
weight. It verifies mean k against the exported field, continuity between
snapshots, budget signs, prescribed inlet contribution and the production
limiter. Floating-point tolerances allow for the number of additions.
Reported k and ω defects are screened relative to their respective
interval k budget magnitude and maximum of the inlet, wall and sampled ω
scales. The CSV lacks a full ω source history and individual step times.
Only `--samples` detects a missing tail that ends at a complete snapshot.

## Streamwise sections

**streamwise.csv** covers all columns at every snapshot. For this driver
the inlet speed U∞, density ρ and length are one in SI units. Let
ν = 1/ReL, Δy = height/ny and q = u/U∞. The estimates use the full
height of the column, including any negative contributions where
q exceeds one.

```text
θ   = Δy Σ q(1 − q)
Reθ = U∞ θ / ν
H12 = Δy Σ (1 − q) / θ    when θ > 0
τw  = 2 ρ ν u(first layer) / Δy
Cf  = 2 τw / (ρ U∞²)
```

Cf uses the endpoint speed at the centre of the first cell.
`history.wall_drag` is the solver's force in N over the complete lower
wall during the last accepted step. It uses a different velocity stage.

`u_top` and `p_top` are the outermost cell's speed component and modified
pressure. `u_peak` is the maximum streamwise speed in the column. Inspect
their spatial and temporal variation before interpreting the match as
zero pressure gradient. No local velocity rescaling is applied.
`delta99` locates the last crossing of q = 0.99 by linear interpolation,
including the stationary wall. If the top cell falls below the threshold,
`edge_reached` is false and `delta99` is blank. Reaching this speed alone
does not establish independence from the top boundary.

## Station and profile errors

**stations.csv** retains every crossing of a DNS Reθ in each snapshot
with nonzero inlet k. It never extrapolates. The zero-k control appears
only in the history and streamwise tables. `history.station_count` counts
distinct matched stations and `history.crossings` counts all matches.
A station with multiple crossings has `crossings` greater than one.
`crossing` numbers them from one in increasing x. Each exact knot counts
once, including every knot on a plateau. `re_theta_decreases` counts
downward steps along x.

Interpolate Reθ linearly between adjacent column centres to identify x.
Interpolate each field there using the same fraction. Since θ is nonlinear
in velocity, `re_theta_sampled` recomputed from this profile can exceed the
target. Inspect the difference and the bracket `x_left` to `x_right` to
identify sensitivity to streamwise sampling. `cf_bias_pct` is signed and
relative to the DNS value.

**profiles.csv** contains one row per matching full simulation layer
within the reference δ99. The conversion uses the reference friction
speed from Cf, y⁺ = y U∞ √(Cf/2) / ν. `u_ref` is the DNS velocity
averaged over that slab, converted to m/s. `u_error` subtracts this
average from the interpolated simulation speed. The coordinate
`y_plus_ref` is at the cell centre. `coverage` gives the sampled
fraction of the reference δ99. Compare the first and last y⁺, count
and coverage across grids.

The station's `u_rms` is the RMS of `u_error` in m/s. `u_relative_pct`
divides this by the RMS of `u_ref` and multiplies by 100. The near-wall
metric repeats that calculation using only slabs entirely within
y⁺ ≤ 30, a fixed reporting band in reference units. An empty band
produces blank errors. The rows describe instantaneous mean-flow states.
Check stability across time and sensitivity to both grid density and
step size before drawing conclusions.

### Where the skin-friction bias comes from

When the first full cell fits within the reference boundary layer,
`cf_slab` applies the solver's wall formula to the mean DNS velocity
in that first slab. With U∞ = 1 the result is 4 U_slab/(Re_L Δy).
The signed columns share the same reference friction denominator.

- `cf_sampling_pct` is 100 (cf_slab − cf_ref) / cf_ref.
- `cf_field_pct` is 100 (cf − cf_slab) / cf_ref.

The terms sum to `cf_bias_pct`. Opposite signs indicate cancellation.
The field term includes station interpolation and differences in the
flow conditions as well as model and discretization effects. Neither
term is a replacement force or a correction factor for a new flow.

### Laminar controls

Use [plate_laminar.py](plate_laminar.py) for open-top runs with
zero incoming and initial k. It solves the Blasius similarity equation
independently and compares complete slabs inside η ≤ 5 over the middle
half of the plate. The relative RMS errors use the sampled reference
norms for skin friction and velocity separately.

```sh
python3 -B -S tools/plate_laminar.py laminar.csv zero*.csv --samples 6
```
