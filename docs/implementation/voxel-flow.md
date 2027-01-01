# Flow past fixed bodies on nested boxes

`rheon::voxel_flow` moves one fluid of constant density past fixed bodies. The
tank holds cubes of equal size. Boxes inside of each other, each with half the
spacing of the one around it, put small cubes only near the bodies. It is a
separate and much smaller solver than
[`voxel_material`](../../src/voxel_material/README.md), which handles two
fluids, moving bodies and heat. Use this one for the lift and drag of bodies in
air or deep in water.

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
walls let it slip. A body may pass through these walls, so that one of them can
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
- All boxes take the same step. The fluid crosses at most one cube per step.

Four cores of a laptop processor (Core Ultra 9 275HX) move 2 to 5 million cubes by one
step per second. Results do not depend on the number of threads.

## On the GPU

`flow.use_cuda()` moves a flow to the first NVIDIA GPU, where all later steps run. It
needs the `cuda` feature. All fields stay there. Each step only returns the friction
of the walls and the pressures next to them. Call `flow.fetch()` before `sample`. The
examples take `cuda` as their last argument.

The kernels follow the CPU code line by line, with double precision for the flow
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

## Limits

- Bodies do not move, and there is no free surface.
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
