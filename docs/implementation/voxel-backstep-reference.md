# Physical reference for separated flow

This load test uses flow over a backward-facing step. Fluid leaves
the lower wall at the lip, reverses along part of the downstream floor,
then reattaches. The gas has to recover its pressure and its wall shear
in different places. Checking only the total force would miss this.

See [Rheon's backward-facing step](voxel-backward-step.md) for the
laminar verification and the first turbulent results on an aligned grid.
The worked example below uses the Turbulence Modeling Resource (TMR)
CFL3D results to exercise data import, sampling and comparison with
physical measurements. No Rheon error is inferred from that example.

## The experiment

Use the straight roof, zero angle case in the
[Driver and Seegmiller experiment](https://doi.org/10.2514/3.8890),
*AIAA Journal* 23 (1985), 163–171. The [TMR 2DBFS case](https://tmbwg.github.io/turbmodels/backstep_val.html)
specifies a Reynolds number of approximately 36,000 based on step height
H and the reference speed near the channel centre at x/H = −4. The
upstream layer has Reθ about 5,000 and thickness about 1.5 H. Use the
[case geometry](https://tmbwg.github.io/turbmodels/Backstep_validation/backstep_bcs.jpg)
with the origin on the lower floor at the step. The upstream floor is
at y/H = 1 and the roof at 9.

The [reader](../../tools/backstep_reference.py) keeps the measured
coordinates and signs. It checks the file digests every time it reads
the three TMR tables.

- [Lower wall friction](https://tmbwg.github.io/turbmodels/Backstep_validation/cf.exp.dat)
  gives 20 signed values with absolute error estimates. Positive shear
  appears close to the corner before the main reverse flow. The
  reported reattachment is **6.26 ± 0.10 H**. Linear interpolation of
  just the two published samples at 5.882 and 7.090 H gives 6.279 H.
  Use the reported position for the comparison.
- [Wall pressure](https://tmbwg.github.io/turbmodels/Backstep_validation/cp.expnew.dat)
  contains 33 lower and 19 upper taps. Keep original and shifted
  coefficients separate. The shift of −0.1141 makes the lower tap at
  37.5 H zero. Both friction and pressure use ½ρUref².
- [Velocity and stress profiles](https://tmbwg.github.io/turbmodels/Backstep_validation/profiles.exp.dat)
  cover x/H = −4, 1, 4, 6 and 10. Divide second moments by 1,000 and
  third moments by 10,000 to recover ratios using powers of Uref.
  Retain the sign of the velocity covariance u′v′. The 129 sample
  points do not give the full spanwise variance or a measured SST ω.

## Check against published CFD

Use Python 3.10 or later from the repository root. Only the two explicit
fetch commands access the network. Keep the original files external.

```sh
work=$(mktemp -d)
python3 -B -S tools/backstep_reference.py --fetch "$work/measurements"
python3 -B -S tools/backstep_cfl3d.py --fetch "$work/cfl3d"
python3 -B -S tools/backstep_compare.py "$work/measurements" "$work/cfl3d" > "$work/errors.csv"
python3 -B -S -m unittest discover -s tools -p 'test_backstep*.py'
```

The [CFD reader](../../tools/backstep_cfl3d.py) uses the four
[TMR CFL3D SSTm tables](https://tmbwg.github.io/turbmodels/backstep_val_sst.html)
for the quasi-steady calculation at Mach 0.128. The SSTm comparison
curves are representative numerical results. The model and numerical
method differ from Rheon's SST-2003m. The velocity and shear samples
have already been interpolated by the data provider. The upstream
stress is sampled at −3.954 H. The [upstream](https://tmbwg.github.io/turbmodels/Backstep_validation/upvp-4sst-CF.jpg)
and [downstream](https://tmbwg.github.io/turbmodels/Backstep_validation/upvpall_sst-CF.jpg)
figures show that the CFD shear file uses the same factor of 1,000 as
the experiment despite the abbreviated file header.

The [comparison](../../tools/backstep_compare.py) linearly samples
the prediction at the measured positions without extrapolating or
crossing the step. Use the upstream and downstream traces at block
joins on their respective sides. At a tap exactly on a join, average
both traces. The two coefficients at x = 0 belong to separate ends
of the horizontal walls. They cannot describe the vertical wall.
For pressure, subtract the value at the last lower tap from each
data set, then exclude that forced match from the RMS. The CFD files
supply lower-wall values only.

| Quantity | CFL3D comparison with measurements |
|---|---:|
| Main reattachment, x/H | 6.543, 0.283 H downstream of experiment |
| Lower wall Cf, absolute RMS | 0.000231 |
| Cf inside the reported error at the same tap | 7 of 20 |
| Lower wall ΔCp, absolute RMS | 0.01872 across 32 taps |
| U/Uref, RMS at x/H = 1, 4, 6, 10 | 0.0371, 0.0444, 0.0724, 0.0569 |
| u′v′/Uref², RMS at the same stations | 0.000992, 0.001878, 0.000975, 0.000375 |

These are equally weighted point comparisons in dimensionless units.
For the main reattachment locate the strongest negative downstream Cf
and interpolate the first subsequent recovery to positive Cf. This
avoids selecting the small corner eddy. The spacing across the
numerical zero is 0.02083 H. That spacing alone gives no uncertainty
bound. For new cases inspect all sign changes, especially if the flow
has more than one large recirculation zone. A match to CFL3D alone
cannot establish agreement with the experiment.

## Limits of the short-domain comparison

The [Rheon comparison](voxel-backward-step.md) starts at −4 H and
assumes an incoming turbulence length and an upper wall profile.
It uses a common lower pressure datum at 11 H and limits the wall
scores to 13 H. The CFL3D numbers above use the 37.5 H tap and a
different set of observations. The two RMS scores cannot be compared directly.

With the current 256-cell axis limit, even a domain from −4 to 50 H
has fewer than five uniform X cells per H. A 256-cell uniform Y grid
over 9 H puts the first cell centre roughly 24 wall units from the
upstream floor at Cf = 0.00288. This follows from
y⁺ = (9 / 512) Re_H √(Cf / 2). The upstream floor would also cut that
grid. Use compatible wall placement and investigate near-wall and
streamwise refinement separately. Measure sensitivity to time step,
averaging window and span before judging the model.
