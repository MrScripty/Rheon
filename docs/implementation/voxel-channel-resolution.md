# Spatial and temporal resolution of the WALE channel

**Reducing the step limit changed the fine-grid friction bias by 2.50
percentage points.** Changing the initial phases at the original limit
changed it by 0.27 points in the same interval. Both measures matter.
The first four layers nearest each wall accounted for 75% of the
fine-grid streamwise variance profile's squared error. Refining there
is a stronger lead than extending a single average indefinitely.

The experiment extends the [momentum study](voxel-channel-transport.md)
and complements the [SST mean-flow calculation](voxel-sst-channel.md).
It uses the LM180 channel of [Lee and Moser (2015)](https://doi.org/10.1017/jfm.2015.268)
at a nominal friction Reynolds number of 182.088. See the [reference
guide](../../tools/channel_dns.md) for dimensions, units and data checks.
All runs use a periodic 8π × 2 × 3π m domain with no embedded part,
unit density, a fixed 15.690975649174892 m/s bulk velocity, roll
amplitude 1, and CUDA FFT pressure. WALE uses Cw = 0.5 when enabled.

## Step and mesh effects

The coarse grid has 64 × 32 × 36 cells, the fine grid 128 × 64 × 72.
Time averages cover 24–56 s using complete half-second blocks.
The step column is the mean **accepted** duration. A 3 ms ceiling is
active in the original cases. The smaller ceiling is exactly 1/1024 s,
which fits 512 steps per block. Report friction bias relative to the
nominal 1 Pa mean stress. At fixed flow rate these biases are identical.
The other percentages are relative RMS errors against the corresponding
DNS profile averaged over each native layer. u′v′ is signed, with v
positive toward the centre after folding the two halves.

| Case | Grid | Model | Seed | Step, ms | Friction | Mean U | Variance u′² | Covariance u′v′ |
|---|---|---|---:|---:|---:|---:|---:|---:|
| tangent | Coarse | WALE | 1 | 2.994 | −6.37% | 0.83% | 50.69% | 11.51% |
| tangent_dt | Coarse | WALE | 1 | 0.977 | −3.65% | 0.91% | 51.30% | 9.44% |
| fine | Fine | WALE | 1 | 1.985 | −1.80% | 0.81% | 21.44% | 4.88% |
| fine_dt | Fine | WALE | 1 | 0.977 | +0.70% | 0.70% | 22.72% | 3.35% |
| fine43 | Fine | WALE | 43 | 2.000 | −2.07% | 0.85% | 21.83% | 5.18% |
| dense | Fine | None | 1 | 1.880 | +10.87% | 0.95% | 26.65% | 15.52% |

The two smaller-step runs isolate the grid change at the same physical
time step. Refinement reduced the variance profile error from 51.30%
to 22.72%. The original two runs have different time steps as well as
different spatial resolution. Removing WALE changes the accepted
clock too. Two step sizes alone cannot establish time convergence.

## Independent starts and longer sampling

| Grid and seed | 24–56 s friction | 56–88 s friction | 24–88 s friction | 24–88 s variance error |
|---|---:|---:|---:|---:|
| Coarse, 1 | −6.37% | −5.75% | −6.06% | 50.85% |
| Fine, 1 | −1.80% | −2.29% | −2.04% | 21.44% |
| Fine, 43 | −2.07% | −2.02% | −2.05% | 21.68% |

These cases use the original step limit and WALE. The two fine runs
differed in their 64 s average friction bias by about 0.003 percentage
points. The contribution of the first 0.125 m beside each wall to the
variance profile's squared error was 74.72% and 75.40% respectively.
For the shear covariance error it was 20.45% and 20.41%. The difference
between these two outputs suggests that near-wall resolution alone
may leave appreciable shear errors. These are sensitivity checks with
two starts and finite averaging times. They provide no confidence
interval or validation for turbulent CAD loads.

## Compare the same physical box

The [driver](../../examples/voxel_turbulent_channel/filter.rs) and
[GPU reduction](../../native/cuda/src/channel_filter.cuh) measure a
second set of moments at each accepted endpoint. Each physical box
contains one coarse cell or eight fine cells. The filter grid is
64 × 32 × 36, anchored at the domain's low corner. Interpolate the
lower and upper MAC face velocities to each cell centre. Average these
velocity triples within each box, then form products of the averages.
Average over the tangential plane and integrate in time by the
trapezoidal rule. Reconstruct centred moments independently on each
side of the channel before folding. The box calculation is diagnostic
and has no effect on the viscosity, pressure or time step.

The [comparison tool](../../tools/channel_resolution.py) reports
three ways of measuring variance. In the following table the units
are m²/s². Values are averaged over the half-channel over 24–56 s.

| Case | Native | Pooled | After box averaging | Removed within boxes |
|---|---:|---:|---:|---:|
| tangent | 3.3503 | 3.3503 | 3.3503 | 0 |
| fine | 2.6797 | 3.0754 | 1.6713 | 1.4041 |
| tangent_dt | 3.3264 | 3.3264 | 3.3264 | 0 |
| fine_dt | 2.6716 | 3.0749 | 1.6505 | 1.4244 |

**Native** subtracts each layer's own mean before averaging its
variance over the box height. **Pooled** uses one mean for all samples
in that height range. Their difference measures variation in mean
speed across the slab. The removed amount is pooled variance minus
the variance of the spatial averages. It includes the mean gradient.
The same identity holds for signed covariance, where the removed
term can be negative.

With matching time step and nominal box widths, the coarse calculation
retains about twice the streamwise variance of the filtered fine run.
The trajectories and the numerical operations resolving each box differ.
In particular MAC interpolation has a mesh-dependent response. The
coarse simulation cannot be reproduced by downsampling the fine one.
The supplied DNS profiles are one-point statistics. They cannot
determine the result of applying this 3D filter to DNS velocity fields.

## Reproduction

Use [these build and reference steps](voxel-channel-transport.md#reproduce)
to obtain the executable and LM180 directory. The two controlled runs
below reproduce the matched time-step comparison.

```sh
run=target/release/examples/voxel_turbulent_channel
out=$(mktemp -d)
"$run" cuda-fft 64 32 36 182.088 rolls 1 1 .0009765625 .5 112 \
  --bulk=15.690975649174892 --full-box --wale=0.5 --filter=64x32x36 > "$out/tangent_dt.csv"
"$run" cuda-fft 128 64 72 182.088 rolls 1 1 .0009765625 .5 112 \
  --bulk=15.690975649174892 --full-box --wale=0.5 --filter=64x32x36 > "$out/fine_dt.csv"
python3 -B -S tools/channel_resolution.py "$out/report" lm180 "$out"/*.csv
```

Open `index.html` in the report. The default windows are 24–56,
24–40, 40–56, 56–88 and 24–88 s where available. Repeat
`--window START END` to specify custom windows on block boundaries.
Use `--filter` with the desired output counts, positive divisors of
the native counts and even in Y. Both CPU and GPU drivers support it.
The library function `ResidentChannel::filtered_moments` instead
takes the number of native cells per box along each axis.

Histories without a filter keep the earlier CSV format. The seed 43
run is one such history. The new columns repeat the same box moments
on each fine row within its vertical extent. The reader checks these
copies, all three velocity means, nonnegative removed variances and
the covariance bound. It counts each box only once. It checks the
identity filter against every native moment. Moment and transport
results use different quantities as described in the
[momentum study](voxel-channel-transport.md#where-the-stress-goes).
