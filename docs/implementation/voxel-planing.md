# A plate that planes on water

A water ski, a wakeboard and a speedboat are carried by the water that they push
down. The [example](../../examples/voxel_planing.rs) holds a flat plate at a fixed
angle in a fast [stream with a free surface](voxel-outside-level.md):

```sh
cargo run --release --features parallel --example voxel_planing -- 24 12 0.8 4 12
```

The arguments are voxels across the plate, the angle in degrees, the length of the
plate below the still surface, the speed divided by √(gravity · width), and the way
in widths. Add `cuda` to iterate the pressure on the GPU.

