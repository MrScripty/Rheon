# Turbulent channel reference at Reτ = 182.088

The [reader](channel_dns.py) targets LM180 from Myoungkyu Lee and
Robert D. Moser, [Direct numerical simulation of turbulent channel flow
up to Reτ ≈ 5200](https://doi.org/10.1017/jfm.2015.268), *Journal of Fluid
Mechanics* 774 (2015), 395–415. Cite this paper in work using the data
and check the [authors' data index](https://turbulence.oden.utexas.edu/channel2015/content/Data_2015_0180.html)
for revisions before publication.

## Acquisition and replay

Use Python 3.10 or later. The standard library suffices. Run from the
repository root. The first command creates a temporary parent directory.

```sh
out=$(mktemp -d)
python3 -B tools/channel_dns.py --fetch "$out/lm180"
python3 -B tools/channel_dns.py "$out/lm180"
PYTHONPATH=tools python3 -B -S -m unittest tools/test_channel_dns.py
```

Only `--fetch` uses the network. It needs a new output directory.
It reads the June 2015 files `LM_Channel_0180_mean_prof.dat` and
`LM_Channel_0180_vel_fluc_prof.dat` from [Lethe's pinned reference
copy](https://github.com/chaos-polymtl/lethe/tree/f9740391c459d3d2fc92d3c169d159e920fb1e1b/examples/incompressible-flow/3d-turbulent-channel-Re-180/reference).
Both acquisition and offline replay verify the complete SHA-256 digests,
including headers. A changed data release requires an explicit review
and new digests. Rheon ships the reader and synthetic tests. Keep the
downloaded third-party tables local.

## Comparing with the reference

The [paper's section 2 and table 1](https://arxiv.org/pdf/1410.7809#page=3)
describe a channel of half-height δ with no slip at both walls. It is
periodic in X and Z with lengths 8πδ and 3πδ. The authors varied the
streamwise pressure gradient to maintain a constant bulk velocity. Their
post-transition interval lasted 31.9 δ/uτ. A fixed acceleration and a
smaller periodic box each change the comparison.

For the source files, δ = 1, ν = 0.00035, bulk velocity = 1 and friction
velocity uτ = 0.0637309 in simulation units. Use the reported
`reference.re_tau` and `reference.bulk_plus` = 1/0.0637309 ≈ 15.691.
Integrating the piecewise-linear U profile gives 15.69023. This small
difference reflects interpolation, quadrature and header precision.

Call `reference = channel_dns.load(directory)` and then
`reference.at(y)` with the distance to the nearest wall divided by δ.
The result holds the streamwise mean `u` in units of uτ. The
three variances `uu`, `vv`, `ww` and covariance `uv` use units of uτ².
The wall-normal velocity points toward the midplane, so flip the
upper half's `uv` sign before folding if the simulation uses positive Y
throughout. Compare the signed covariance directly. Its negative is
the turbulent shear divided by the wall shear for the lower half.

The reader linearly interpolates the 96 nonuniform wall-normal samples
in each file. It removes roundoff at the no-slip wall. The tables stop
at y ≈ 0.99160, just short of the centre. Linear interpolation to the
reflected point holds the mean and variances constant in the remaining
gap and brings the signed covariance to zero at the centre. The result
is a point estimate. Coarse cell averages and filtered stresses can
differ from it even with correct momentum accounting.
