# Waves in a tank

The [example](../../examples/voxel_waves.rs) moves a piston to and fro at one end of
a tank with 0.3 m of water. The piston sends regular waves along the tank. Linear
wave theory gives their height, length and energy.

```sh
cargo run --release --features parallel --example voxel_waves -- 100 1 0.03
```

The arguments are voxels per metre (100 to 400 in steps of 20), the period in
seconds (0.6 to 2) and the stroke of the piston in metres (0.002 to 0.08). An extra
`cuda` moves the pressure iterations to the GPU. Each line of output holds the force
on the piston per metre of width and the water level at three gauges.

## Setup

- The front of the piston moves by `-S/2 · cos(ωt)` with stroke S. The stroke
  grows over the first two periods. The piston passes through the bottom and both
  side walls. There is air behind it.
- The top is open, all other walls let the fluid slip.
- Waves are measured in the first four wavelengths. The voxels there have equal
  size, up to 0.45 m above the bottom. Beyond them the voxels
  [grow](voxel-stretched-grid.md) by 1.05 per layer for six more wavelengths. These
  wide voxels dampen the waves, so the tank needs no sloped beach.
- Momentum transport is [limited](voxel-cylinder.md#momentum-transport).
- The program fits one wave in each direction to the last two periods. The theory
  gives their height as `H = 2S (cosh 2kd - 1) / (sinh 2kd + 2kd)` for depth d and
  wave number k. The waves carry a power of `ρ g H² / 8` times their group speed,
  which the piston has to deliver.

## Results

At 100 voxels per metre:

| Period | Stroke | Height, theory | Height | Length, theory | Length | Reflected | Piston power, theory | Piston power |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 s | 30 mm | 38.97 mm | 38.21 mm | 1.373 m | 1.374 m | 1.9% | 1.728 W/m | 1.673 W/m |
| 0.8 s | 20 mm | 33.29 mm | 32.88 mm | 0.960 m | 0.965 m | 0.1% | 0.941 W/m | 0.965 W/m |
| 1 s | 10 mm | 12.99 mm | 13.02 mm | 1.373 m | 1.372 m | 0.1% | 0.192 W/m | 0.196 W/m |

- Linear theory holds for waves of small height. The smallest waves meet it within
  0.3% in height and 0.1% in length. The two higher ones, with heights of about 3%
  of their length, are 1% to 2% lower and up to 0.5% longer.
- The height stays the same within 1% along the measured section. The waves lose
  no visible energy there, though the smallest are only 1.3 voxels high.
- The piston delivers the power that the waves carry, within 4%.
- The growing voxels reflect less than 2% of the wave height.

The runs took 20 to 24 minutes on a busy machine with 4 cores and the GPU, for
about 2300 steps of 135,000 to 185,000 voxels.

## Limits

- The runs used a single resolution. It is not known how the errors fall with finer
  voxels.
- The tank is 4 voxels wide, so waves only travel along it.
- The waves are far from breaking. There is no comparison for steep or breaking
  waves, wind, or waves over a sloped bottom.
- Theory for the piston assumes small strokes. It leaves out the second harmonic,
  which the program does not report either.
