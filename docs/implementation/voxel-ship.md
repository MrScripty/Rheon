# A ship in a towing tank

The [example](../../examples/voxel_ship.rs) holds a hull in a stream with a [free
surface](voxel-outside-level.md). The hull makes waves, and the energy in them is
part of its drag:

```sh
cargo run --release --features parallel --example voxel_ship -- 120 0.316 12
```

The arguments are voxels per ship length, the Froude number (speed divided by
√(gravity · length)) and the way in ship lengths. Add `cuda` to iterate the pressure
on the GPU.

The [newer solver](voxel-flow.md#a-ship) computes the same case in minutes.

## Setup

The Wigley hull is a common test for ship flow because a short formula describes it.
It is 4 m long, 0.4 m wide and 0.25 m deep, with a sharp bow and stern. It is fixed
in place. Half of it lies in the tank, with a mirror along its middle. The tank
begins 1.1 lengths ahead of the bow and ends 2.5 lengths behind the stern. It is two
lengths wide on each side and 1.5 deep. The voxels are equal around the hull and grow
by up to 12% per layer outside.

The water starts to flow at full speed at once. This leaves waves that beat with a
period of 8π Fr² lengths, so the drag is averaged over one such period.

## Results

Drag divided by dynamic pressure and the wetted surface at rest, times 1000, for a
Froude number of 0.316 and a Reynolds number of 7.04 million:

| Voxels per length | Total | Friction | Pressure |
| ---: | ---: | ---: | ---: |
| 60 | 4.68 | 2.71 | 1.96 |
| 120 | 4.87 | 3.01 | 1.86 |
| 160 | 4.92 | 3.10 | 1.82 |
| Solution on a fitted grid | 4.81 | 3.16 | 1.65 |
| Measured | 4.80 | | |

The measurements come from Kajitani and others (1983). They and the fitted solution,
extrapolated to an infinitely fine grid, are quoted in [Orych's
thesis](https://publications.lib.chalmers.se/records/fulltext/176584/176584.pdf),
table 4.

- With 160 voxels the total is 2.5% above the measurement, and with 120 voxels 1.5%.
  Finer voxels bring both parts closer to the fitted solution but the total further
  from it, because their errors have opposite signs. With 160 voxels the friction is
  2% too low and the pressure drag 10% too high.
- With 60 voxels the total is as close only by chance. Both parts have larger errors.
- The mean over the last two periods agrees in all digits shown up to 120 voxels, and
  within 0.2% at 160.
- At a Froude number of 0.25 and with 120 voxels the total is 4.37 (friction 3.15,
  pressure 1.23). The measurement is 4.20, so the error of 4% is larger at this speed.
- At 120 voxels 11 of 4527 steps had to be repeated with a shorter time, at 60 voxels
  none.

The waves that move with the ship at this speed are 0.63 lengths long, but low. The
thesis covers them with a fine zone from 0.5% of the length below the still surface to
1.5% above it. That is only 2.4 voxels with 120 voxels per length. The solver can
represent such waves because it tracks the
[plane of the surface](../../src/voxel_material/transport/geometric.rs) inside of each
voxel.

The run with 120 voxels per length has 631,400 voxels and took 4527 steps. That was
1.7 hours on four busy CPU cores and a shared GPU.

## Limits

- The hull can't sink or trim. The measurements above were also made with a fixed
  hull.
- The layer at the hull is turbulent from the bow on.
- Spray and breaking waves are smaller than a voxel.
- The voxels grow behind the hull, which smears the wake and the far waves.
