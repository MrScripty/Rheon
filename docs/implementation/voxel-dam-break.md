# Dam break against measurements

Martin and Moyce filmed columns of water collapsing on a dry floor. The
[example](../../examples/voxel_dam_break.rs) repeats their case with a
column a = 2¼ in wide and 2a high, and compares with tables 2 and 6 of
[their paper](https://www.jstor.org/stable/91519) (Phil. Trans. R. Soc.
Lond. A 244, 1952, 312–324).

```sh
cargo run --release --features parallel --example voxel_dam_break -- 16
cargo run --release --features parallel,cuda --example voxel_dam_break -- 32 cuda-mg
```

The argument is the number of voxels across the column. Add `no-slip` for
a no-slip floor. The domain is 10a long and 3a high with four planes across
and slip walls. Water and air have their real densities and viscosities, and
surface tension is zero. The solver uses the geometric interface with local
momentum updates.

Add `flow` or `flow-cuda` for the newer solver of [nested boxes](voxel-flow.md).

## Results

`Z` is the front position over a, and `T = t √(2g/a)`. The experiment could
not record when the motion started, so its times were shifted to agree at
`Z = 1.44`. The computed times are shifted in the same way, by 0.25, 0.29 and
0.30. The range covers the individual runs with a = 2¼ in.

| Z | 16 voxels | 32 voxels | 48 voxels | Measured mean | Measured range |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1.11 | 0.69 | 0.70 | 0.71 | 0.41 | 0.30–0.48 |
| 1.22 | 0.89 | 0.90 | 0.89 | 0.84 | 0.75–0.91 |
| 1.89 | 1.66 | 1.66 | 1.66 | 1.63 | 1.57–1.67 |
| 2.33 | 2.05 | 2.05 | 2.05 | 1.98 | 1.90–2.02 |
| 3.00 | 2.57 | 2.57 | 2.57 | 2.51 | 2.38–2.66 |
| 4.11 | 3.34 | 3.34 | 3.33 | 3.33 | 3.13–3.46 |
| 5.00 | 3.92 | 3.90 | 3.89 | 4.02 | 3.90–4.09 |
| 7.00 | 5.12 | 5.07 | 5.05 | 5.09 | 5.01–5.16 |
| 8.00 | 5.70 | 5.63 | 5.61 | 5.69 | 5.60–5.76 |

`H` is the height at the wall over 2a, and `τ = t √(g/a)`. These times count
from the release and are not shifted.

| H | 16 voxels | 32 voxels | 48 voxels | Measured mean |
| ---: | ---: | ---: | ---: | ---: |
| 0.89 | 0.73 | 0.73 | 0.73 | 0.77 |
| 0.67 | 1.40 | 1.40 | 1.40 | 1.46 |
| 0.50 | 1.97 | 1.98 | 1.98 | 2.00 |
| 0.33 | 2.73 | 2.75 | 2.75 | 2.70 |
| 0.28 | 3.04 | 3.06 | 3.07 | 3.06 |

- After the shift point the front times stay within 4% of the measured mean.
  At `Z = 1.22` they are 6% late. The grids agree within 2%.
- With 48 voxels, 4 of the 15 later front times lie outside the measured
  range by less than 0.04, at `Z = 1.67`, 2.33, 2.78 and 5.00. The runs scatter
  by about the same amount.
- The times of the height are up to 6% early at first and within 2% from
  `H = 0.50` down.
- The first front point disagrees on every grid. A waxed paper diaphragm
  released the water, and the paper calls the start uncertain.
- The volume of water changes by less than 1e-14 of its value.
- The no-slip floor changed the front times by at most 0.6% at 16 voxels.

The newer solver gives the same picture, with a shift of 0.26, 0.30 and 0.31:

| | 16 voxels | 32 voxels | 48 voxels | Measured mean |
| ---: | ---: | ---: | ---: | ---: |
| T at Z = 2.33 | 2.04 | 2.05 | 2.05 | 1.98 |
| T at Z = 3.00 | 2.56 | 2.56 | 2.56 | 2.51 |
| T at Z = 5.00 | 3.86 | 3.87 | 3.87 | 4.02 |
| T at Z = 8.00 | 5.58 | 5.57 | 5.56 | 5.69 |
| τ at H = 0.89 | 0.75 | 0.74 | 0.73 | 0.77 |
| τ at H = 0.50 | 1.99 | 1.99 | 1.99 | 2.00 |
| τ at H = 0.28 | 3.08 | 3.08 | 3.08 | 3.06 |

After the shift point all its front times stay within 4% of the measured mean. On the GPU
it takes 4 s with 32 voxels and 13 s with 48.

```sh
cargo test --release --features parallel --example voxel_dam_break -- --ignored
```

This case checks gravity, inertia and the interface. It says little about
turbulence, surface tension or the impact on a wall.
