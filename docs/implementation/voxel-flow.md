# Flow past bodies on nested boxes

`rheon::voxel_flow` moves one fluid of constant density, or water with air above it, past
bodies. They keep still, move with given speeds, float in the water or turn steadily. The
tank holds cubes of equal size. Boxes inside of each other, each with half the spacing of the
one around it, put small cubes only near the bodies. It is a separate and much smaller solver
than [`voxel_material`](../../src/voxel_material/README.md), which also handles heat. Use
this one for the loads and the motion of bodies in air, deep in water or at its surface.

```rust
use rheon::voxel_flow::{FlowGrid, FlowSettings, VoxelFlow};

// The body, the tank, the finest spacing, the number of boxes and the length of
// the finest box behind the body, all in m.
let mut grid = FlowGrid::around(body, tank, 0.02, 4, 0.1)?;
// A smaller box inside of the fourth one.
grid.refine(4, tail)?;
let settings = FlowSettings {
    eddy_constant: 0.5,
    ..FlowSettings::new(30., 1.2, 1.5e-5)
};
let mut flow = VoxelFlow::new(&grid, &[&mesh], settings, 4 << 30)?;
while flow.time_s() < 2. {
    flow.step(2. - flow.time_s())?;
}
let force = flow.loads()[0].force_n();
```

Fluid enters at the low end of X and leaves at the high end. The other four
walls let it slip. `FlowGrid::ends` changes this, for example to a closed tank. A body may pass through these walls, so that one of them can
be the mirror plane of a wing. It may also pass through the ends of boxes.

## Method

- Speeds sit on the sides of the cubes and pressures in their centers.
- Each step has three stages of a Runge-Kutta method. Every stage ends with a
  pressure that removes the net flow of each cube.
- The speed that the flow carries through a side comes from two cubes upstream and
  one downstream, which makes the error third order in open fluid.
- Bodies close parts of the sides. A side moves at least the fluid in the mean
  opening around it, so that small openings do not shorten the step. This does not
  change a steady force.
- A cube that a thin part of a body divides keeps the fluid on one side only. The
  pressure on both sides of a tail can then differ.
- The wall friction follows Spalding's law from the speed 1.5 cubes away from the
  wall. Inside of the viscous layer a parabola through two speeds and the wall
  gives the slope.
- `eddy_constant` switches on the WALE model for eddies smaller than a cube.
- One pressure system covers all boxes. Conjugate gradients solve it, with one
  multigrid cycle through the boxes and then ever coarser grids of the tank. The
  cases below need 1 to 3 iterations per stage on average.
- Where a box ends, the flow through four sides follows from the mean pressure of their
  cubes and that of the larger cube beyond. As far as a body cuts these cubes, each of them
  has a link of its own. The pressure otherwise needs many iterations where a body leaves
  only thin slices of cubes, for example above a deck.
- All boxes take the same step. The fluid crosses at most one cube per step.

Four cores of a laptop processor (Core Ultra 9 275HX) move 2 to 5 million cubes by one
step per second. Results do not depend on the number of threads.

## On the GPU

`flow.use_cuda()` moves a flow to the first NVIDIA GPU, where all later steps run. It
needs the `cuda` feature. All fields stay there. Each step only returns the friction
of the walls and the pressures next to them. Call `flow.fetch()` before `sample`. The
examples take `cuda` as their last argument.

The kernels follow the CPU code, with double precision for the flow
and single precision for the multigrid cycle. Tests compare both after six steps:
the iterations agree, and speeds, pressures and loads differ by less than 1e-6.

A laptop RTX 5090 moves 35 to 60 million cubes by one step per second for flows of more
than a million cubes, and 10 to 30 million for the small wing sections. Each cube
takes about 250 bytes. The sphere at 64 cubes per diameter needs 5 minutes for
10,000 steps.

## Sphere

The [example](../../examples/voxel_flow_sphere.rs) puts a sphere of diameter 1
into a stream at a Reynolds number of 100.

```sh
cargo run --release --features parallel --example voxel_flow_sphere -- 32 100 30
```

| Cubes per diameter | Cubes in total | Drag | Pressure part | Friction part |
| ---: | ---: | ---: | ---: | ---: |
| 16 | 214,000 | 1.085 | 0.571 | 0.514 |
| 32 | 468,000 | 1.087 | 0.519 | 0.568 |
| 64 | 1,596,000 | 1.089 | 0.513 | 0.576 |

Schiller and Naumann's fit to many measurements gives 1.092.

## Wing section in laminar flow

The [wing example](../../examples/voxel_flow_wing.rs) with `laminar` holds a NACA
0012 section in a stream at a Reynolds number of 500.

```sh
cargo run --release --features parallel --example voxel_flow_wing -- 64 8 12 laminar
```

| Angle | Cubes per chord | Drag | Friction part | Lift |
| ---: | ---: | ---: | ---: | ---: |
| 0° | 32 | 0.163 | 0.110 | 0 |
| 0° | 64 | 0.170 | 0.123 | 0 |
| 0° | Direct solution | 0.172 | 0.130 | 0 |
| 8° | 32 | 0.190 | 0.105 | 0.361 |
| 8° | 64 | 0.193 | 0.108 | 0.377 |
| 8° | 128 | 0.193 | 0.113 | 0.379 |
| 8° | Direct solution | 0.193 | 0.115 | 0.380 |
| 8° | Published | 0.195 to 0.199 |  | 0.381 to 0.396 |

The direct solution and the published values are those of the
[older study](voxel-wing.md).

## Wing in turbulent flow

Without `laminar` the section is a NACA 0015 at a Reynolds number of 1.5 million.
A last number makes it a wing with that half span, which starts at a mirror plane
and ends with a flat tip.

```sh
cargo run --release --features parallel --example voxel_flow_wing -- 48 8 15 3.3
```

The section after 20 chords of travel, as means of the last tenth:

| Angle | Cubes per chord | Lift | Pressure drag | Friction |
| ---: | ---: | ---: | ---: | ---: |
| 0° | 48 | 0 | 0.0079 | 0.0081 |
| 0° | 96 | 0 | 0.0037 | 0.0091 |
| 2° | 48 | 0.206 | 0.0081 | 0.0081 |
| 2° | 96 | 0.214 | 0.0032 | 0.0091 |
| 4° | 48 | 0.418 | 0.0118 | 0.0080 |
| 4° | 96 | 0.456 | 0.0048 | 0.0091 |
| 8° | 48 | 0.720 | 0.0213 | 0.0073 |
| 8° | 96 | 0.857 | 0.0108 | 0.0089 |

An ideal flow has a pressure drag of zero. What remains at 0° comes from the steps of
the grid and halves with the cubes. At 8° the coarser grid loses a sixth of the lift.

The wing with a half span of 3.3 chords after 15 chords of travel:

| Angle | Cubes per chord | Lift | Pressure drag |
| ---: | ---: | ---: | ---: |
| 4° | 48 | 0.298 | 0.0147 |
| 4° | 64 | 0.271 | 0.0099 |
| 4° | Free air, computed | 0.291 |  |
| 4° | Measured | 0.35 | 0.006 |
| 8° | 48 | 0.569 | 0.0316 |
| 8° | 64 | 0.642 | 0.0335 |
| 8° | Free air, computed | 0.585 |  |
| 8° | Measured | 0.71 | 0.023 |
| 12° | 48 | 0.802 | 0.0663 |
| 12° | 64 | 0.884 | 0.0661 |
| 12° | Free air, computed | 0.912 |  |
| 12° | Measured | 1.06 | 0.054 |

Measured values are those of McAlister and Takahashi for an aspect ratio of 6.6, and
the free air values come from a computation with a grid that fits the wing. Both are
in Table 4 of [this paper](https://arxiv.org/pdf/2610.20629).

- At 64 cubes per chord the lift is within 3% to 10% of the computed one in free air.
  The measured lift is higher than both.
- The lift changes by 9% to 13% between both grids, and not always in the same
  direction. Treat it as known to about 10%.
- The pressure drag is 0.004 to 0.012 too high.

### Cubes at the tail

The lift of a wing depends on where the flow leaves its tail. The tail is thinner than
a cube, so the grid moves that point by a part of a cube. At small angles this
matters most. Small boxes around the tail solve it. Lift of the section after six
chords of travel, with 48 cubes per chord elsewhere:

| Angle | One box at the tail | Two boxes | Three boxes |
| ---: | ---: | ---: | ---: |
| 2° | 0.099 | 0.186 | 0.185 |
| 4° | 0.379 | 0.378 | 0.374 |

The example uses two boxes. Each one halves the step.

## Turning bodies

With `FlowSettings::turn` all bodies turn steadily about an axis along X, and the grid
turns with them. The blades of a propeller then stay where they are in the grid, and
their openings are found only once. The solver keeps the speeds of still axes, so that
the stream far away stays uniform. The flow through a side is that past the turning
grid. A further term turns the directions of Y and Z. Every step is as fast as with still
bodies.

The grid also turns past the side walls of the tank. They act as a stream far away, so
they need some diameters of distance. Bodies that keep still next to a turning one,
such as the housing of a pump, need the moving bodies of
[`voxel_material`](../../src/voxel_material/README.md).

Slow flow around a turning sphere has an exact torque. With 12 cubes per diameter the
computed one is 3% low.

### Propeller

The [example](../../examples/voxel_flow_propeller.rs) holds the model propeller DTMB 4119
with three blades in open water, at its design advance ratio of 0.833.

```sh
cargo run --release --features parallel,cuda --example voxel_flow_propeller -- 128 0.833 3 cuda
```

| Cubes per diameter | Cubes in total | Thrust | Torque | Time on the GPU |
| ---: | ---: | ---: | ---: | --- |
| 64 | 446,000 | 0.125 | 0.0309 | 3 turns in 14 s |
| 128 | 1,742,000 | 0.133 | 0.0292 | 3 turns in 82 s |
| 192 | 4,735,000 | 0.135 | 0.0289 | 2 turns in 314 s |
| 256 | 9,483,000 | 0.135 | 0.0286 | 1.5 turns in 469 s |
| Measured | | 0.146 and 0.150 | 0.0280 and 0.0285 | |

The measured values are those of two experiments in Table 3 of
[this paper](https://arxiv.org/pdf/2104.13363).

- The torque comes within about 2% of both experiments. The thrust stays 7% to 10% too low on
  the finest grid.
- The thrust includes the hub, and the wall law treats the whole layer as turbulent. Together
  friction takes 0.006 from the thrust. The computation in the paper finds 0.0005 for the
  friction of the blades.
- Thrust and torque at 128 cubes for other advance ratios: 0.266 and 0.0482 at 0.5, 0.186 and
  0.0369 at 0.7, 0.022 and 0.0125 at 1.1.

## Water and air

`FlowSettings::surface` adds air above the water and gravity along Z. The density and
the viscosity of the settings are then those of the water.

```rust
let mut grid = FlowGrid { ends: [[FlowEnd::Slip; 2]; 3], ..tank };
let settings = FlowSettings {
    surface: Some(FlowSurface::new(0.)),
    ..FlowSettings::new(1., 1000., 1e-6)
};
let mut flow = VoxelFlow::new(&grid, &[&mesh], settings, 4 << 30)?;
// Without this the tank holds still water up to the level.
flow.fill(|[x, _, z]| x < 0.1 && z < 0.2)?;
```

- Each cube holds a part of water below a plane. The water that crosses a side is the
  exact volume under that plane. One step moves it along each axis in turn, after Weymouth
  and Yue (J. Comput. Phys. 229, 2010), so that cubes never overflow. The upright axis
  always comes first. The stream then carries along what gravity has just done. With
  another order, waves that run with a stream grow, and waves that run against it fade.
- The same water and air carry their momentum through the sides. The speed of what passes
  is of third order and makes no new extremes, after Leonard (Comput. Methods Appl. Mech.
  Eng. 88, 1991). Next to cubes that a body cuts, its steepest limit is replaced by 2. Tiny
  differences would otherwise double there with each step, however short the steps are.
- More fluid may pass a nearly closed cube in a step than it holds. The mass that a sweep
  leaves at a face counts at least as what came in, so its speed stays within those around
  it. The part of water in such a cube may leave the range of 0 to 1 for a while.
- Air that leaves a box through a small gap beside a body forms a jet. It widens in the
  larger cube behind the gap, so the momentum and the eddies there use the mean over the
  whole side. The speed in the gap itself would drag along the water on a deck.
- The pressure leaves out the weight of the water below the still level. What remains of
  gravity acts where the density changes, in proportion to the height of the surface. Still
  water then stays still next to any body and across the ends of boxes, to about
  1e-12 m/s. The loads of bodies include the buoyancy.
- The water and the bodies in it move from half a step before the present time to half a step
  after it, and the speeds then from one time to the next. This keeps the energy of waves,
  also when the length of the steps changes. If water and speeds both took the new step,
  steps that swing with a wave would change its power by up to 20%. When the limit of a step
  falls suddenly, the water stays behind and catches up in short steps. `pose` gives the
  place at the present time.
- Water crosses at most half a cube per step, summed over the axes. Cubes with less than 1%
  of water may pass on air twice as fast, but no more than half a cube along each axis.
  Waves limit the step too. `courant` shortens all steps.

The volume of the water changes only by what the pressure leaves of the net flow. In the
cases below this was about 1e-6 of it.

There is no surface tension. The grid cannot turn. At the inlet the stream has a fixed level
and speed, unless a sea gives it waves.

### Checks

- A standing wave at 32 cubes per tank length has a period 2% longer than that of linear
  theory, with and without a finer box across part of the surface.
- The [dam break](voxel-dam-break.md) follows the measurements as closely as in the older
  solver.

### Waves that fill the tank

`set_sea` fills the tank with waves and keeps them up. Call it before the first step:

```rust
let wave = FlowWave { amplitude_m: 0.02, length_m: 2., heading_rad: 0., phase_rad: 0. };
// Zones of 3 m at both ends of X, and none along Y.
flow.set_sea(&FlowSea { waves: vec![wave], zones_m: [[3.; 2], [0.; 2]] })?;
```

- The waves add up, so a list of them makes an irregular sea. They follow linear theory for
  the depth of the tank.
- In the zones a force pulls the speeds of the water towards those of the waves. What a body
  sends out fades there, while the given waves pass. No water comes or goes.
- With an inlet the waves also enter with the stream, and run with or against it.
- Without waves the zones calm the water, like a beach.
- A zone should be 1.5 times as long as the waves. Shorter ones send back more: 1.4% at one
  length and 12% at half a length.

The [example](../../examples/voxel_flow_sea.rs) measures the waves in the middle of a
channel after 12 periods. They are 2 m long and 4 cm high, in water 1 m deep:

```sh
cargo run --release --features parallel,cuda --example voxel_flow_sea -- 64 1.5 0.02 1 cuda
```

| Stream in m/s | Cubes per wave | Height over the given one | Degrees ahead | Waves that run back |
| ---: | ---: | ---: | ---: | ---: |
| 0 | 16 | 0.985 | -29 | 1.6% |
| | 32 | 1.001 | -6.6 | 0.9% |
| | 64 | 1.002 | 0.4 | 0.9% |
| | 128 | 0.998 | 2.1 | 1.1% |
| 1 | 16 | 0.943 | -13 | |
| | 32 | 0.994 | -3.6 | |
| | 64 | 0.999 | 0.0 | |
| | 128 | 1.000 | 0.6 | |
| 3 | 64 | 0.995 | -0.5 | |

Waves of this height run ahead of linear theory by 2.1 degrees over the three lengths between
the zone and the middle of the next one. In a stream of 1 m/s waves cannot run back, because
their energy is slower than the stream.

Steeper waves run faster than the zones expect. With a height of 8% of their length they
are 34 degrees ahead and 10% lower in the middle of the channel.

### Waves behind a hydrofoil

The [example](../../examples/voxel_flow_hydrofoil.rs) repeats an experiment of Duncan
(Proc. R. Soc. Lond. A 377, 1981). A NACA 0012 section at 5° moves 9/7 chords below the
surface at a Froude number of 0.567.

```sh
cargo run --release --features parallel,cuda --example voxel_flow_hydrofoil -- 32 25 2 cuda
```

Heights of the surface in chords, as means of the last 5 of 25 chords of travel:

| | 32 cubes per chord | 64 | 32, finer tail | Computed elsewhere | Measured |
| --- | ---: | ---: | ---: | ---: | ---: |
| First trough | -0.047 | -0.048 | -0.049 | -0.055 | -0.057 |
| First crest | 0.024 | 0.025 | 0.025 | 0.028 | 0.037 |
| Second trough | -0.026 | -0.027 | -0.027 | -0.032 | -0.037 |
| Second crest | 0.032 | 0.033 | 0.033 | 0.030 | 0.036 |
| Third trough | -0.027 | -0.027 | -0.028 | -0.027 | -0.032 |

The last two columns are read from Figure 9 of
[this paper](https://arxiv.org/pdf/2002.04885), so they are known to about 0.001.

- The waves are 2.0 chords long, as measured and as linear theory gives.
- From the first trough to the first crest the surface rises 25% less than measured and 15%
  less than in the computation of the paper. The next trough, crest and trough are 29%, 11%
  and 15% lower than measured. Finer cubes do not change this, so the cause is not the grid.
- Wall friction is a part of the cause. The wall law treats the whole layer as turbulent,
  although at this Reynolds number of 145,000 some of it is probably laminar. Without
  viscosity the lift is 11% higher, and the heights are -0.051, 0.027, -0.029, 0.036 and
  -0.030.
- The making of waves itself is right. A section at 0°, 1.5 chords deep at a Froude number
  of 0.816, leaves waves of 0.022 to 0.027 chords, and linear theory gives 0.027. Their
  length is 4.2 chords in both.
- All crests and troughs lie 0.9 chords closer to the nose than in the figure, although the
  paper puts the origin at the nose. Its picture of the grid shows the first crest where it
  is here. The table therefore compares heights only.

The coarser case has 94,000 cubes and takes 27 s on the GPU and 16 minutes on four cores.

### A ship

The [example](../../examples/voxel_flow_ship.rs) repeats the [ship of the older
solver](voxel-ship.md), where the hull and the measurements are described. Nested boxes
surround half of the hull. The largest cubes are an eighth of its length.

```sh
cargo run --release --features parallel,cuda --example voxel_flow_ship -- 256 0.316 10 cuda
```

Drag divided by dynamic pressure and the wetted surface at rest, times 1000, as a mean over
the last period of the waves that the start leaves:

| Froude number | Cubes per length | Total | Friction | Pressure | Cubes | Time on the GPU |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 0.316 | 64 | 4.41 | 2.77 | 1.64 | 35,000 | 11 s |
| | 128 | 4.91 | 3.09 | 1.83 | 84,000 | 41 s |
| | 256 | 4.63 | 3.20 | 1.43 | 281,000 | 2 minutes |
| | 512 | 4.62 | 3.11 | 1.52 | 1,836,000 | 9 minutes |
| | Fitted grid | 4.81 | 3.16 | 1.65 | | |
| | Measured | 4.80 | | | | |
| 0.25 | 128 | 4.29 | 3.23 | 1.07 | 84,000 | 44 s |
| | 256 | 4.15 | 3.37 | 0.79 | 281,000 | 2 minutes |
| | Measured | 4.20 | | | | |

The hull travels 10 lengths, and 7.5 with 512 cubes.

- With 256 cubes the total is 4% below the measurement at the higher speed and 1% at the
  lower one.
- With 512 cubes it is 4% below. The friction is then within 2% of the solution on a fitted
  grid, but the pressure drag is 8% too low. So the good totals with fewer cubes owe
  something to chance. The cause is not known yet.
- The ends of the boxes explain little of it. With twice as much room in each box the
  pressure drag at 256 cubes rises by 5%.
- The boxes are smaller with finer cubes, so the cubes at a given distance from the hull are
  not always finer. This may hide a part of the change with resolution.
- The older solver took 1.7 hours for 120 voxels per length.

## Moving bodies

`VoxelFlow::with_moving` takes bodies that move through the boxes, next to fixed ones.
Their speeds may change from step to step:

```rust
let mut flow = VoxelFlow::with_moving(&grid, &[&housing], &[&rotor], settings, 4 << 30)?;
flow.set_motion(1, FlowMotion { spin_rad_s: [30., 0., 0.], ..FlowMotion::default() })?;
let step = flow.step(1e-3)?;
let (load, place) = (flow.loads()[1], flow.pose(1));
```

- At the start each moving body gets a grid of distances from its surface, which moves with
  it. Each step finds the open parts of all sides from these distances at the corners of the
  cubes. The GPU does this itself.
- The covered part of a side moves with the body. The flow through the open and the covered
  parts of a cube adds up to zero, so motion alone neither makes nor removes fluid.
- The speeds change evenly within a step and reach those of `set_motion` at the end of the
  time given to `step`. No point of a body moves more than half a cube per step.
- The pressure for the loads is the mean over the stages of a step. It holds all of the
  momentum that the body gives to the fluid.

### Checks of moving bodies

- A sphere that speeds up in a fluid without viscosity needs the force of half of its volume
  of fluid, as theory says, to about 1% at 32 cubes per diameter.
- A sphere that moves through fluid at rest should have the drag of a fixed one in a stream.
  At a Reynolds number of 100 and after one diameter it has 6.1%, 5.5% and 3.1% more with 16,
  32 and 64 cubes per diameter. At 20 it has 1.5% and 0.8% more with 16 and 32.
- The force changes a little as the body passes each cube. Without viscosity, where this is
  largest, its root mean square is 9% of the dynamic pressure on the sphere at 16 cubes and
  2% at 64.

The [example](../../examples/voxel_flow_oscillation.rs) swings a cylinder to and fro in
fluid at rest, at a Reynolds number of 100 and a Keulegan-Carpenter number of 5. Drag and
mass coefficients follow from Morison's equation over the third period:

```sh
cargo run --release --features parallel,cuda --example voxel_flow_oscillation -- 32 3 cuda
```

| Cubes per diameter | Drag | Mass | Time on the GPU |
| ---: | ---: | ---: | ---: |
| 16 | 2.30 | 1.31 | 6 s |
| 32 | 2.20 | 1.44 | 29 s |
| 64 | 2.11 | 1.45 | 7 minutes |
| Dütsch and others | 2.09 | 1.45 | |

The last row is the finest grid of Dütsch and others (J. Fluid Mech. 360, 1998), as quoted
in table 2 of [this paper](https://arxiv.org/abs/1611.01447).

### Moving bodies in water

Bodies can move in and out of water. The water moves first, with the speeds of the last
step. Then the bodies take their new places, and the pressure acts there. A cube that a body
fills partly keeps that much less room for water. When the room of a cube changes, the water
or the air keeps its volume, whichever fills less of it, and the other one makes up for the
change. Cubes that a body uncovers take their water from open ones next to them, so nothing
passes through a wall. For this a moving wall needs a thickness of two cubes.

These rules alone make a little water under thin films. A wall that closes a cube within a
step pushes out more than was left there, and the next cube lacks it. In deep water both are
wet and the errors cancel, but next to a film one of them is dry. In a washing machine this
made 4.5% of water per turn. So each step sums up what its motion has made, and partly filled
cubes near the bodies give it back.

- A sphere that dips halfway into a tank and a cup that swings keep the volume of the water
  to 1 part in 10 million. None of it comes through the walls of the cup. At rest the sphere
  carries the weight of the displaced water to 3% at 16 cubes per diameter, like a fixed one.

The [wave maker](../../examples/voxel_flow_wavemaker.rs) moves a piston at the end of a
channel with water 1 m deep. Linear theory gives the height of the waves for each length of
the stroke, and the power that the piston needs. The waves are 4.2 m long and 8 cm high:

```sh
cargo run --release --features parallel,cuda --example voxel_flow_wavemaker -- 64 cuda
```

| Cubes per m | Height over stroke, 5 m away | 6 m away | Power in W/m | Time on the GPU |
| ---: | ---: | ---: | ---: | ---: |
| 16 | 1.411 | 1.394 | 13.53 | 11 s |
| 32 | 1.397 | 1.398 | 13.47 | 20 s |
| 64 | 1.394 | 1.396 | 13.47 | 46 s |
| 128 | 1.391 | 1.393 | 13.46 | 3 minutes |
| Linear theory | 1.393 | 1.393 | 13.54 | |

### Pouring and a washing machine

These two scenes show vessels that move. There are no measurements to compare with.

In the [first one](../../examples/voxel_flow_pour.rs) a round jug turns by 105° in 5 seconds
and pours 0.33 l into a glass. The walls are 4 mm thick.

```sh
cargo run --release --features parallel,cuda --example voxel_flow_pour -- 2 cuda
```

![Water pours from a jug into a glass](voxel-flow-pour.png)

- With cubes of 2 mm, 324.9 of 326.1 ml end up in the glass. The run has 581,000 cubes and
  took 335 s.
- With cubes of 4 mm the walls are one cube thick, and the jug leaks.
- Without surface tension the water neither clings to the lip nor holds its drops together.

In the [second one](../../examples/voxel_flow_washer.rs) a drum of 48 cm with three lifters
turns 45 times per minute around 4.3 l of water:

```sh
cargo run --release --features parallel,cuda --example voxel_flow_washer -- 4 45 cuda
```

![Water in the turning drum between 0.75 s and 1.6 s](voxel-flow-drum.png)

| Cubes | Mean torque in Nm, turns 2 to 4 | Mean power in W | Change of the volume |
| ---: | ---: | ---: | ---: |
| 6 mm | 2.12 | 10.0 | below 1e-12 |
| 4 mm | 2.01 | 9.5 | below 1e-12 |

Air that the splashes push out of the way is fast and keeps the steps short. At 6 mm the
four turns take 18,000 steps.

### Bodies that the water moves

`release` gives a moving body a mass. From then on the water, gravity and the forces of
`push` move it:

```rust
let mut flow = VoxelFlow::with_moving(&grid, &[], &[&hull], settings, 4 << 30)?;
flow.release(0, FlowMass { mass_kg: 7.1, ..FlowMass::solid(&hull, 500.) })?;
let step = flow.step(1e-3)?;
let (place, motion) = (flow.pose(0), flow.motion(0));
```

- `FlowMass::free` says along and about which axes the water moves the body. For the others
  it keeps the speeds of `set_motion`. A towed ship can so heave and pitch only.
- The speeds of the body belong to the same equation as the pressure. Each body adds six
  unknowns and a symmetric term, as in Batty and others (ACM Trans. Graph. 26, 2007). So
  bodies much lighter than the water that they move stay stable without repeated steps.
- This needs a flow with a surface. Bodies do not touch each other or the tank.

Checks: a sphere under water, released at rest, should gain speed as if half of its volume
of water moved along. It does so to 2.4%, 3.0% and 0.4% with 0.02, 0.5 and 3 times the density of
water at 16 cubes per diameter.

The [bobbing sphere](../../examples/voxel_flow_heave.rs) repeats the tests of Kramer and
others ([Energies 14, 269](https://www.mdpi.com/1996-1073/14/2/269)). A sphere of 0.3 m that
floats half submerged falls from a small height. The table has the heights at which it turns
around, over the drop, for a drop of a tenth of the diameter:

```sh
cargo run --release --features parallel,cuda --example voxel_flow_heave -- 32 0.1 cuda
```

| Cubes per diameter | 1 | 2 | 3 | 4 | 5 | 6 | Time of turn 6 | Time on the GPU |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 16 | -0.907 | 0.631 | -0.499 | 0.338 | -0.275 | 0.171 | 3.001 | 4 s |
| 32 | -0.872 | 0.639 | -0.470 | 0.350 | -0.251 | 0.188 | 2.995 | 9 s |
| 64 | -0.866 | 0.640 | -0.464 | 0.351 | -0.246 | 0.189 | 2.996 | 40 s |
| Linear theory | -0.867 | 0.635 | -0.465 | 0.346 | -0.257 | 0.191 | 2.988 | |

Times are in periods of 0.76 s, the measured one. The theory is for deep water and small
motions. It uses the mass and the damping of the water around a half sphere at each
frequency, which agree with the two values in the paper. The measured curves were not at
hand.

Steps of half and a quarter of the usual length change these heights by less than 0.002 at 64
cubes. Add the part after the drop to try this, as in `64 0.1 0.25 cuda`.

With a drop of half a diameter the first turns come later, at 0.554 and 1.074 periods, with
-0.842 and 0.668 of the drop at 32 cubes.

The [buoy](../../examples/voxel_flow_buoy.rs) is the same sphere in waves of 2% of their
length in height, where it can only heave. Zones on all four sides keep up the waves. Heave
over the height of the waves, at 32 cubes per diameter and as a mean of periods 10 to 12:

```sh
cargo run --release --features parallel,cuda --example voxel_flow_buoy -- 32 1.5 cuda
```

| Length of the waves in m | Period in s | Heave | Linear theory | Time on the GPU |
| ---: | ---: | ---: | ---: | ---: |
| 0.9 | 0.759 | 1.75 | 1.86 | 64 s |
| 1.2 | 0.876 | 1.45 | 1.45 | 83 s |
| 1.5 | 0.980 | 1.19 | 1.21 | 117 s |
| 2.0 | 1.135 | 1.09 | 1.09 | 172 s |

The shortest waves meet the sphere at its own period, where small losses count most. With 16
cubes the heave in waves of 1.5 m is 1.20.

### A hull in waves

The [hull](../../examples/voxel_flow_seakeeping.rs) sails against regular waves at a Froude
number of 0.3 and can heave and pitch. It is 3 m long, and J.M.J. Journée measured it in
Delft in 1992. The tank moves with the hull, so that a stream brings the waves:

```sh
cargo run --release --features parallel,cuda --example voxel_flow_seakeeping -- 128 0.3 1.25 0.006 cuda
```

The arguments are cubes per length of the hull, the Froude number, and the length and the
amplitude of the waves in lengths of the hull. The [older
solver](voxel-seakeeping.md) has the same case and explains the values. The phase tells how
far the motion is ahead of the crest at the middle of the hull:

| Wave / hull length | Cubes per length | Heave | Phase | Pitch | Phase |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1.0 | Measured | 0.97 | 287° | 0.75 | 141° |
| | 64 | 1.11 | 292° | 0.80 | 140° |
| | 128 | 1.07 | 290° | 0.85 | 146° |
| | 256 | 1.00 | 292° | 0.86 | 144° |
| 1.25 | Measured | 1.38 | 341° | 1.75 | 191° |
| | 64 | 1.45 | 348° | 1.91 | 191° |
| | 128 | 1.33 | 349° | 1.82 | 200° |
| | 256 | 1.28 | 349° | 1.84 | 206° |
| 1.5 | Measured | 1.05 | 355° | 1.23 | 246° |
| | 64 | 1.05 | 358° | 1.31 | 247° |
| | 128 | 1.04 | 355° | 1.20 | 247° |
| | 256 | 1.02 | 355° | 1.16 | 248° |
| 2.0 | Measured | 1.06 | 352° | 0.71 | 256° |
| | 64 | 1.03 | 359° | 0.67 | 263° |
| | 128 | 1.03 | 358° | 0.66 | 262° |
| | 256 | 1.01 | 358° | 0.65 | 262° |

Delft repeated the case of 1.25 and found a heave of 1.28 and a pitch of 1.77, so tests in a
tank also scatter. At 256 cubes the heave lies within 7% of the first measurement and the
pitch within 15%. The run at 128 cubes has 364,000 cubes and takes 2 minutes on the GPU. The
one at 256 has 783,000 and takes 8 minutes.

In waves twice as high, water comes over the bow. Nobody measured this case, so it only shows
that the solver copes with a wet deck that passes through the end of a box. A folder after
`cuda` gets volumes for pictures of the last period.

## Limits


- Moving bodies cannot be combined with a turning grid yet.
- An end of a box that crosses the surface of the water sends back about 1% of a wave. Keep
  such ends away from where a wave matters.
- Parts of moving bodies that are thinner than a cube may vanish. Fixed bodies and those
  that turn with the grid keep them.
- Bodies that touch, or nearly touch, can enclose fluid that has no way out. The pressure
  then has no solution and the step fails.
- The ends of boxes conserve the volume of the fluid exactly but not its momentum.
- Boxes next to each other need two cubes between them. No box may have more than
  1000 cubes along an axis.
- Viscosity acts explicitly. At Reynolds numbers of a few hundred and fine cubes it
  limits the step: the laminar wing at 128 cubes per chord takes 41,000 steps.
- The wall law holds for attached flow along smooth walls. Flow that separates from
  a smooth curve depends on details of the layer that the cubes do not resolve.

`cargo test --release --features parallel voxel_flow` runs the checks: a uniform
stream through all boxes, the sphere, a body through the ends of boxes, and the wall
law.
