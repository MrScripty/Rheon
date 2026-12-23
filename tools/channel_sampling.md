# Sampling sensitivity in the plane channel

Use [channel_sampling.py](channel_sampling.py) to separate three questions
about a [turbulent channel run](../docs/implementation/voxel-turbulent-channel.md).

- How much does the reference change between a voxel midpoint and a
  wall-normal slab average?
- How much do the pressure drive, wall forces and resolved profiles
  change between two disjoint windows?
- How much changes when a different perturbation seed starts the flow?

The reference is the LM180 case of [Lee and Moser (2015)](https://doi.org/10.1017/jfm.2015.268).
See the [data guide](channel_dns.md) for source files, units, attribution
and the centre-plane symmetry assumption. All velocities use the original
reference scale of 1 m/s in Rheon's 2 m channel. The wall-normal velocity
is positive inward on both halves. The covariance retains its sign.

For histories with `--filter`, see the [resolution study](../docs/implementation/voxel-channel-resolution.md)
for the distinction between averaging the DNS profile over a slab and
averaging simulated velocities inside a box before forming products.

## Commands

Use Python 3.10 or later. Supply an existing DNS directory and complete
CSV files produced by the turbulent channel driver. These commands use
the case names in the channel study. Both comparisons run offline.

```sh
python3 -B tools/channel_sampling.py cases/matched32.csv --dns lm180 \
  --start 6 --end 12 --window 3 > matched32-sampling.json
python3 -B tools/channel_sampling.py cases/base24.csv --dns lm180 \
  --start 8 --end 16 --other cases/other24.csv > seed-comparison.json
PYTHONPATH=tools python3 -B -S -m unittest tools/test_channel_sampling.py
```

For Python use `analyse(series, dns, start=6, end=12, window=3, other=second)`.
Read each series with [channel_compare.read](channel_compare.py)
and the reference with [channel_dns.load](channel_dns.py). Omit
`other` for a single run. The analysis accepts the rolls initial
condition, including its zero-amplitude control. A seed comparison needs
nonzero perturbations, distinct seeds, and otherwise identical settings.
Each file must cover the same selection. Available total block counts
can differ.

## What a spatial average means

For a slab of width h, write A(f) for its integral divided by h. The
reader splits each slab at every tabulated knot of the linearly
interpolated DNS profile. Trapezoids then integrate each linear segment
exactly up to floating-point rounding. In the output `profiles`, the
`y_lo` and `y_hi` bounds measure distance from the wall in half-heights.

1. `ref_u` and `ref_uu` sample the local mean and variance at the
   midpoint. `slab_u` and `slab_uu` are A(U) and A(⟨u′²⟩).
   The latter removes a different local mean at each height. The
   same integration gives `slab_vv`, `slab_ww` and `slab_uv`.
2. `pooled_uu` describes point samples drawn uniformly from within the
   slab and centred on a single slab mean. It equals `slab_uu` plus
   `mean_variance` = A((U − A(U))²). The additional term measures
   the variation of the mean profile across the slab. On each segment
   with endpoint deviations a and b, the exact average squared deviation
   is (a² + ab + b²)/3. Removing a shear gradient can materially change
   a variance estimate near the wall.
3. **The covariance of a three-dimensionally filtered velocity is
   unavailable from these tables.** For a normalized filter G, the
   covariance of the filtered components integrates the two-point
   covariance Cᵢⱼ(x, x′) against G(x)G(x′). The profiles give only
   single-point statistics. A voxel also combines staggered face values.
   Reproducing that filter needs suitable paired spatial data or fields.

The `summary` retains the midpoint comparison. For each component,
`u_slab_rms` gives the RMS difference between Rheon's folded profile
and the slab reference. `u_slab_relative_pct` divides by the slab
reference RMS, multiplied by 100. `u_slab_shift_pct` measures the RMS
distance between the two reference profiles relative to the midpoint
reference RMS. Replace `u` with `uu`, `vv`, `ww` or `uv` for the
other quantities. `uu_pooled_rms` and `uu_pooled_relative_pct` use
the pooled reference. A zero denominator gives a null percentage.
The absolute metrics are useful because changing the reference can
change both numerator and denominator.

`point_bulk` and `slab_bulk` integrate the mean using midpoint samples
and exact piecewise-linear slab means respectively. `bulk_ref` remains
the original header value. `slab_slope_pa` divides the first slab's
mean speed by its midpoint distance in wall units. This probes the
linear slope rule and leaves the actual applied load unchanged.

## Time and seed comparisons

All selection boundaries must coincide with accepted block boundaries.
The full selection determines `summary` and `profiles`. By default,
two equal halves require an even number of blocks. With `--window W`,
the two disjoint windows run from end − 2W to end − W and from end − W
to end. Both must fit in the selection. Any earlier selected blocks
still contribute to the full result.

The `earlier` and `later` summaries each use the raw moments for their
own window. Each plane is centred before reflection. Averaging two
separately centred variances would lose the contribution from changes
in the mean. `drift` reports later minus earlier for scalar values.
For the second seed `other` holds the corresponding results, and
`seed_change` compares its full selection with the first seed's.

- `wall_force_n` sums the streamwise reactions on both walls in N.
  It equals (low_pa + high_pa) times the area of one wall. `wall_pa`
  is the mean stress, and `drive_pa_m` is the positive driving
  pressure gradient. At fixed flux these two means are constrained by
  momentum balance. At fixed pressure the bulk speed can drift.
- In `drift` and `seed_change`, profile metrics such as `uv_rms` give
  the unsigned RMS separation between two simulated profiles.
  `uv_relative_pct` normalizes that distance by the DNS slab RMS.
  Opposite changes across the channel can cancel in a scalar mean.

### Worked check

For the original 32 × 32 × 24 matched-flow case over 6–12 s, changing
the reference from midpoint to slab gives the following relative RMS
differences.

| Quantity | Midpoint | Slab |
|---|---:|---:|
| Streamwise speed | 3.42% | 3.04% |
| Streamwise variance | 82.77% | 83.92% |
| Signed covariance | 34.83% | 34.59% |

In the first slab, the local variance averages 3.401. The variation
of mean speed contributes 7.457, giving 10.858 for pooled point samples.
The required drive rises from 0.7123 Pa/m over 6–9 s to 0.7336 Pa/m
over 9–12 s. The two streamwise variance profiles differ by 9.87%
of the DNS slab RMS. In a separate fixed-pressure comparison on
24 × 24 × 16 over 8–16 s, changing seed 1 to 43 separates those
profiles by 6.04%.

These differences measure sensitivity. Adjacent blocks may be
correlated, and two seeds cannot define a reliable sampling distribution.
Small changes in one pair of windows provide no proof of stationarity.
Check longer records and repeated initializations, including the
evolution of both wall reactions and the fluctuation profiles.
