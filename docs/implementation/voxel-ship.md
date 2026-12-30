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

