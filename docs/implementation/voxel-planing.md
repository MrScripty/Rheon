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

## Setup

The plate is 0.3 m wide and 2.4 m long, with a sharp trailing edge. Half of it lies
in the tank, with a mirror along its middle. The tank is 13 plate widths long, 5 wide
on each side and 4 deep. The voxels are equal around the plate and grow outside. The
[law of the wall](voxel-turbulent-walls.md) gives the friction.

## Results

Savitsky measured such plates and fitted their lift. The formula for it is quoted
by [Ghadimi and others](https://doi.org/10.3329/jname.v12i2.22351), equation 35, and
the one for the position of the force in the [code of
OpenPlaning](https://github.com/elcf/python-openplaning/blob/main/openplaning/openplaning.py).
Both use the wetted length, which is longer than the submerged part because the water
piles up in front. Here it ends at the highest pressure under the plate.

Lift divided by dynamic pressure and squared width, over the last quarter of the
way, at a speed of 4 √(gravity · width):

| Angle | Voxels per width | Wetted length | Lift | Savitsky | Difference | Force centre | Savitsky |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 12° | 12 | 1.14 | 0.192 | 0.204 | -6% | 0.76 | 0.74 |
| 12° | 24 | 1.13 | 0.208 | 0.203 | +2% | 0.73 | 0.74 |
| 12° | 36 | 1.11 | 0.216 | 0.201 | +7% | 0.74 | 0.74 |
| 6° | 12 | 1.72 | 0.104 | 0.123 | -15% | 0.78 | 0.72 |
| 6° | 24 | 1.55 | 0.104 | 0.114 | -9% | 0.82 | 0.72 |

The force centre is its distance from the trailing edge over the wetted length.

- **The lift is not converged.** It rises with every refinement and passes the
  formula between 12 and 24 voxels. The small difference at 24 voxels is therefore a
  coincidence. Expect an error of about 10%, and more on coarse grids.
- At 12° the force acts at the right place within 4%. At 6° it lies too far forward.
- Pressure acts across the plate, so the drag is the lift times the slope, plus the
  friction. At 12° this holds within 1% with 24 and 36 voxels.

## Limits

- The plate is held in place. A skier's weight and balance are not modeled.
- The spray in front of the plate is thinner than a voxel at small angles.
