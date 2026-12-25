# Washing machine

The [example](../../examples/voxel_washer.rs) stirs an open round tub with a
four-vane agitator. The agitator swings through 90° and back at 0.75 Hz. The
tub is 0.48 m wide inside and holds about 29 litres of water under air.

```sh
cargo run --release --features parallel --example voxel_washer -- 48 1.4
cargo run --release --features parallel,cuda --example voxel_washer -- 64 2.7 cuda-mg
```

The arguments are voxels per metre (a multiple of 16 from 48 to 256) and
seconds. Each line of output holds the torque of the water on the agitator,
the power that drives it, the angular momentum and energy of the water, the
highest water level and the spilled volume.

## Solids inside one another

The agitator sits inside the tub, so their bounding boxes overlap. For such a
pair the solver marks every voxel that each surface can touch during the step.
The step is accepted if a layer of untouched voxels separates the two
everywhere. Otherwise it fails with `CutCellError::BodyClearance`. Pairs with
separate boxes skip this search. Any two closed solids can be nested, for
example a rotor in a housing or a piston in a cylinder. The gap has to be two
voxels wide between faces along the grid and up to 2.9 between round ones. Each
part of a surface is followed along its own path, so a round rotor does not need
more room when it turns. Tight seals and contact are not modeled.

## Results

Two swings with the pressure solve on the GPU, from water at rest:

| Quantity | 48 voxels/m | 64 voxels/m |
| --- | ---: | ---: |
| Mean power, first swing | 1.90 W | 1.95 W |
| Mean power, second swing | 2.21 W | 2.19 W |
| RMS torque, first swing | 1.11 N m | 1.12 N m |
| RMS torque, second swing | 1.27 N m | 1.20 N m |
| Largest angular momentum | 0.40 kg m²/s | 0.41 kg m²/s |
| Largest kinetic energy | 0.87 J | 0.99 J |
| Error of the water volume | < 1e-17 m³ | < 1e-16 m³ |
| Water outside the tub | 3e-9 m³ | 3e-9 m³ |
| Steps, of which retried | 567, 96 | 734, 85 |

Averages over a quarter swing differ by up to 5% in torque where it is
large. The kinetic energy still grows with the resolution, by 13% at its peak,
so it is not converged. Single steps have torque peaks of 4 to 6 N m, which
are partly noise from grid faces that open and close.

The table predates the current [wall friction](voxel-pipe.md#friction-at-a-wall).
With it the first swing at 48 voxels/m takes 2.06 W and an RMS torque of
1.15 N m.

There is no turbulence model, no laundry and no measurement to compare with.
Treat the figures as a check of the solver and not as a prediction for a
particular machine.

## Cost

With 6 CPU threads and an RTX 5090 Laptop on a busy machine, the runs took
8 and 26 minutes, or 0.02 to 0.03 million voxels per second. A profile at 64
voxels/m puts most of the time into cutting the moving mesh, wall friction and
the two pressure solves. Only the pressure iterations used the GPU.

The argument `cuda` instead of `cuda-mg` also assembles the bulk viscosity on
the GPU. At 128 voxels/m (about 420,000 voxels) with 8 CPU threads, five steps
then took 8.5 instead of 9.4 s, the median of three runs each. The printed
results were identical.
