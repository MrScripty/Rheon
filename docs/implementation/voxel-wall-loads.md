# Loads on the walls of a tank

After each accepted step, `MovingCutTank::wall_loads` returns the load of
water and air on the six outer sides, in N and N m. It is the load on a dam
at the end of a reservoir, or on a tank in which water sloshes.
[`body_loads`](voxel-free-body.md) does the same for the bodies inside.

```rust
let end = tank.wall_loads()[Axis::X as usize][1]; // the side at high X
let total = end.total();
let share = end.friction.force_n;
```

- `pressure` contains the pressure that moves the fluid during the step and the
  one at its end, as for the bodies.
- `friction` is zero on walls without friction.
- Moments act about the origin of the coordinates. For another point c, take
  the moment minus c × force.
- Open and periodic sides carry no load. Where a body covers part of a wall,
  that part does not count.
- A full, closed tank fixes the pressure only up to a constant. The sum over all
  sides is still correct, but the load on one side is not. Any two opposite
  sides of equal area differ by the correct amount.

Pressure is stored at the centres of the voxels. The load adds the weight of
the fluid between the last centre and the wall. The pressure that stops the flow within that half
voxel is left out. It is at most ρ (h du/dx)² / 8 for a voxel of size h.

## Checks

`tests/voxel_wall_loads.rs` compares the loads with known results.

| Case | Result |
| --- | --- |
| Still water with a box in it, wider voxels at the walls | Force and moment on each side and the weight are within 4 N or N m. The floor carries 9,400 N |
| Collapsing column of water that hits a box, 12 voxels per side | Weight, walls, box and momentum of the water agree to 1.2% of the largest momentum |
| The same with 24 voxels per side | 0.5% |
| Paddle in thick oil, 12 voxels per side | The walls receive 91% of the moment of the paddle |
| The same with 16 voxels per side | 95% |

The last two rows show an error of the solver, not of the loads. The friction of
bodies and walls does not conserve angular momentum on coarse grids.
