# Smooth flat plate reference profiles

[plate_reference.py](plate_reference.py) reads ten direct numerical
simulation (DNS) stations for a spatially developing turbulent boundary
layer with zero pressure gradient. Use them to compare wall friction
and mean streamwise velocity at the same momentum thickness Reynolds
number, Reθ. This comparison tests two outputs. It does not establish
the streamwise location of transition, growth rate from a given inlet,
or accuracy for separation or a pressure gradient.

## Source and acquisition

Use the 2012 update of the **new DNS data** on the
[KTH boundary layer data page](https://www.mech.kth.se/~pschlatt/DATA/).
KTH asks users to cite the original publications. Cite P. Schlatter and
R. Örlü, [Assessment of direct numerical simulation data of turbulent
boundary layers](https://doi.org/10.1017/S0022112010003113), *Journal
of Fluid Mechanics* 659 (2010), 116–126. The data files also credit
Schlatter et al., *Bulletin of the American Physical Society* 54(19)
(2009), p. 59. The original tables stay external to Rheon.

Run from the repository root with Python 3.10 or newer. Choose a
private parent directory on a trusted filesystem for the input files.

```sh
work=$(mktemp -d)
python3 -B -S tools/plate_reference.py --fetch "$work/dns"
python3 -B -S tools/plate_reference.py "$work/dns"
PYTHONPATH=tools python3 -B -S -m unittest tools/test_plate_reference.py
```

Only `--fetch` needs the network. It checks all ten files before
creating a new directory and refuses to overwrite an existing one.
If a write is interrupted, use a new directory. The offline reader
requires every file to match the SHA-256 hash in the script, including
the header. This distinguishes DNS from similarly named LES and older
DNS tables and keeps the comparison reproducible. A different upstream
revision needs source and format review before changing any hashes.
Missing files raise `OSError`. A changed file or an invalid comparison
coordinate raises `ValueError`. The command exits unsuccessfully with
a diagnostic in either case.

## Sampling the reference

Each file contains 513 wall-normal samples. `load` returns a tuple
in increasing Reθ order. Use each station's header value, which may
differ from the rounded filename. The available range is 677.452 to
4061.378. The reader never extrapolates. For an intermediate Reθ,
`cf_at` interpolates linearly between adjacent skin friction values.
That interpolation has its own error. For profile comparisons, interpolate
the simulation to each bracketed DNS station and report which stations
the calculation reaches. State how the inlet, wall conditions, sampling
time and any tripping differ. Low-Reθ results can be particularly
sensitive to inflow history.

For constant density let U∞ be the external speed, ν the kinematic
viscosity, ρ the fluid density, τw the local wall shear and q = U/U∞.
Use the following dimensionless quantities.

| Field | Definition |
|---|---|
| `re_theta` | U∞ θ / ν, with θ = ∫ q(1 − q) dy |
| `h12` | δ* / θ, with δ* = ∫ (1 − q) dy |
| `cf` | 2 τw / (ρ U∞²) |
| `re_tau` | δ99 uτ / ν, with friction speed uτ = √(τw / ρ) |
| `y_plus`, `u_plus` | y uτ / ν and U / uτ |

For a comparison at fixed y/θ, let r = √(Cf/2). Query the reference
at y⁺ = (y/θ) Reθ r, then multiply U⁺ by r for U/U∞. For a comparison
at fixed y/δ99, use y⁺ = (y/δ99) Reτ. Keep the friction coefficient
comparison separate, since normalizing by each profile's own friction
speed changes both axes. Report the sampled range so the freestream
does not dominate an error intended to represent the boundary layer.

```sh
PYTHONPATH=tools python3 -B -S - "$work/dns" <<'PY'
import math
import sys
import plate_reference as ref

stations = ref.load(sys.argv[1])
print("Interpolated Cf at Re_theta=1200", ref.cf_at(stations, 1200))
for p in stations:
    r = math.sqrt(p.cf / 2)
    width = 0.1 * p.re_tau
    print(p.re_theta, p.cf, r * p.at(width / 2), r * p.slab(0, width))
PY
```

The last two columns give the speed ratio at the centre of the first
tenth of δ99 and its average across that layer. `at` interpolates
linearly in y⁺. `slab` splits the interval at every intervening sample
and integrates that interpolant by trapezoids. Use the latter for a
cell average. As an independent scaling check, integrating q(1 − q)
for the piecewise linear velocity over all 513 samples recovered the
header Reθ to within 0.015% at all ten stations.

## Higher Reynolds numbers

`karman_schoenherr(re_theta)` implements the Kármán–Schoenherr
correlation in the [Turbulence Modeling Resource 2DZP validation case](https://tmbwg.github.io/turbmodels/flatplate_val.html).
For s = log₁₀(Reθ), use Cf = 1 / (17.08 s² + 25.11 s + 6.012).
This separate theoretical comparison applies only for 4000 < Reθ < 13000
in this tool. The expression agrees with all 44 entries inside that
interval to the printed precision of the [TMR table](https://tmbwg.github.io/turbmodels/FlatPlate_validation/cf_K-S.dat).
There is no automatic switch between DNS and the correlation. The TMR
velocity comparison at Reθ = 10000 uses a separate Coles profile that
falls outside the KTH data range.
