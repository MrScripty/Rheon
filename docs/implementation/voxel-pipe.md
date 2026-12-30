# Flow through a pipe that widens

The [example](../../examples/voxel_pipe.rs) sends a laminar flow through a round
pipe whose diameter suddenly doubles. Theory gives the pressure loss and the
speed on the axis of the narrow pipe. Behind the step the flow separates and
returns to the wall at a known distance. The example checks the friction on
walls that cross the voxels at every angle.

```sh
cargo run --release --features parallel --example voxel_pipe -- 16 50 10
```

The arguments are voxels per diameter of the narrow pipe (a multiple of 8 from
8 to 64), the Reynolds number (20 to 200) and the simulated time. An extra
`cuda` moves the pressure iterations to the GPU. The diameter, the mean speed
and the density are 1. Only a quarter of the pipe is simulated.

## Results

At a Reynolds number of 50 in steady flow:

| Voxels per diameter | Pressure loss, share of theory | Speed on the axis | Return to the wall, step heights |
| ---: | ---: | ---: | ---: |
| 8 | 1.017 | 1.944 | 4.70 |
| 16 | 1.005 | 1.990 | 4.56 |
| 24 | 1.002 | 1.996 | 4.51 |
| Reference | 1 | 2 | 4.38 |
| 8, former friction | 0.603 | 1.354 | 3.19 |
| 16, former friction | 0.842 | 1.765 | 4.10 |

- The reference for the pressure loss and the axis is the exact solution of
  Hagen and Poiseuille. That for the return is 0.0876 step heights per unit of
  the Reynolds number, from
  [Cantwell, Barkley and Blackburn](https://warwick.ac.uk/fac/sci/maths/people/staff/dwight_barkley/home_page/papers/cantwell_-_2010_-_phys_fluids.pdf).
- The errors of the loss and the axis fall with about the square of the voxel
  size.
- The return stays 3% too far downstream at 24 voxels and changes little from
  16. The cause is not known.
- Other Reynolds numbers were not run to the end.

## A cylinder turning in a bore

A second [example](../../examples/voxel_couette.rs) turns a cylinder inside a
round bore of twice its radius. Here a curved wall moves along itself. The exact
speed is `a r + b / r`, and both walls carry the same known torque. Taylor
vortices only form above a Reynolds number of about 68, based on the gap.

```sh
cargo run --release --features parallel --example voxel_couette -- 8 20 limited 6
```

The arguments are voxels across the gap (a multiple of 4), the Reynolds number,
the momentum transport and the simulated time. Torques are shares of the exact
value, averaged over the last twentieth of each run:

| Voxels, Reynolds number | Friction | Cylinder torque | Bore torque | Error of the speed |
| --- | --- | ---: | ---: | ---: |
| 8, 4 | former | 1.070 | 1.077 | 6.1% |
| 8, 4 | current | 1.021 | 1.020 | 2.1% |
| 8, 20 | former | 1.095 | 1.090 | 6.5% |
| 8, 20 | current | 1.062 | 1.048 | 4.0% |
| 8, 20 | current, slopes next to walls | 1.047 | 1.032 | 2.9% |
| 8, 20 | current, slopes, centered in time | 1.039 | 1.027 | 2.7% |
| 16, 20 | former | 1.030 | 1.030 | 2.9% |
| 16, 20 | current | 1.020 | 1.012 | 1.3% |
| 16, 20 | current, slopes next to walls | 1.015 | 1.006 | 0.8% |
| 16, 20 | current, slopes, centered in time | 1.012 | 1.005 | 0.8% |

The last rows of each group also use [slopes next to walls and speeds in the middle
of the step](voxel-cylinder.md#momentum-transport) in the transport of momentum.

At 16 voxels the flow was still settling. The former friction was stopped at
time 5 and the current one at 6, when the bore torque still rose by 0.002 per
0.3 time units.

In steady flow both torques must be equal. The remaining difference of about 1%
at a Reynolds number of 20 is not explained. It almost vanishes at 4.

## Friction at a wall

A voxel that a wall cuts holds less fluid, and its faces are partly open. The
former rule took the speed next to the wall from the nearest full voxel and
treated the speed of a partly open face as if it sat in the middle of the whole
face. Fluid could then slip along slanted walls. The
[rule for moving bodies](../../src/voxel_material/viscosity/cut/rigid/near.rs)
now works as follows in every voxel that holds or touches a wall:

- The speed of a face belongs to the centroid of its opening. Next to a wall it
  grows linearly with the distance, relative to the motion of the wall.
- A strain compares two speeds at the same distance along the wall.
- Each piece of wall adds the friction of the slope beside it. This force is
  exact for a linear profile, however the wall cuts the voxel.
- The load on a body follows from the work of its motion. A fluid that moves
  with the body has no friction, and momentum and energy balance to rounding.
- Friction acts on the mass that carries the momentum of a face in
  [transport](voxel-piston.md#momentum-in-partly-covered-voxels). A first version
  of this rule used the whole mass. Part of each impulse was then lost, and the
  torque on the turning cylinder was 9% too high at 16 voxels.
- These strains use the speeds at the end of the step. Slivers of fluid hold
  almost no mass and follow their wall, without shorter steps. The rest of the
  friction is explicit as before.

The former rule needed special cases for slots, thin gaps and narrow bores.
They are no longer needed.

## Limits

- Where a thin plate divides a voxel, both sides share one speed per face. The
  friction there uses half the thickness of the fluid on each side.
- The rule resolves no boundary layer. A layer thinner than a voxel still gets
  too little friction, and the eddies need a model. See [turbulent walls](voxel-turbulent-walls.md).
- [Fixed solids](voxel-cut-cells.md) outside of `MovingCutTank` still use the
  former rule.
