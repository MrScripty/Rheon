# Piston in a duct

The [example](../../examples/voxel_piston.rs) moves a piston that fills its
duct at 0.1 m/s. The piston pushes water through a slit in a thin plate and
draws in new water behind it. The force on it follows from the pressure that
the jet behind the slit loses.

```sh
cargo run --release --features parallel --example voxel_piston -- 320 0.5 limited
```

The arguments are voxels per metre (a multiple of 160 from 160 to 960), the open
part of the plate (0.4, 0.5, 0.6 or 0.7) and the [momentum
transport](voxel-cylinder.md#momentum-transport) (`donor` or `limited`). An extra `cuda` moves the
pressure iterations to the GPU. Each line of output holds the force at one
step. The summary compares the average of the last second with theory.

## Separate regions of fluid

A piston that seals its duct divides the water in two. Solids in
`MovingCutTank` may do this under these rules:

- Every region needs a pressure opening of its own. Without one the volume of
  the region cannot change, and its pressure would have no reference.
- The rule applies from the start and at every step. A tank with a sealed
  region is refused with `DisconnectedFluid`.
- To seal, a piston has to pass through the walls around it. List them in
  [`CrossingBodies::crossed`](voxel-wedge-entry.md#solids-that-pass-through-a-wall).
- A piston can be thinner than a voxel. It keeps water and air apart even when
  both share a voxel.
- Friction between the piston and the walls is not modeled.
- Two bodies still need the usual clearance. A valve cannot close onto its
  seat.

## Choice of the time step

`MovingCutStep::next_dt` proposes the next step from the flow at the end of the
last one. It stays 10% below the limits of the solver. Pass the result to
`step_up_to` or `step_bodies_up_to`. Asking for a fixed, longer step instead
costs up to two rejected trials per step.

## Results

Without friction the pressure behind the plate only falls because the jet
mixes with the water around it. With the open part σ of the plate and the
contraction c of the jet, the loss is ½ρU² (1 / (σ c) − 1)². For a thin plate
in a duct, free-streamline theory (von Mises) gives
1 / c = 1 + (2 / π) (1 − m²) atan(m) / m with m = σ c, so c rises from 0.631 at
σ = 0.4 to 0.687 at 0.7. The table shows the force on the piston over ½ρU²
times its area.

| Open part | Theory | Donor, 160 voxels/m | Limited, 160 | Donor, 320 | Limited, 320 |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 0.4 | 8.773 | 8.238 (-6%) | 8.641 (-1%) | 8.478 (-3%) | 8.764 (0%) |
| 0.5 | 4.434 | 4.340 (-2%) | 4.660 (+5%) | 4.464 (+1%) | 4.545 (+3%) |
| 0.6 | 2.303 | 2.127 (-8%) | 2.298 (0%) | 2.189 (-5%) | 2.167 (-6%) |
| 0.7 | 1.165 | 1.044 (-10%) | 1.116 (-4%) | 1.095 (-6%) | 0.987 (-15%) |

The runs with `donor` at 320 voxels per metre predate the current [wall
friction](voxel-pipe.md#friction-at-a-wall). It changes the force at 0.5 from 4.464
to 4.447.

The limited method is not always closer. At wide openings and 320 voxels per metre
it is further from theory, and the force falls on the finer grid. The loss depends
strongly on how far the jet contracts. A contraction that is 3% too weak lowers the
force at 0.7 by 13%. The limited method now
[centers the speeds in time](voxel-cylinder.md#momentum-transport). Before, the
force at 0.7 and 320 voxels per metre was 12% too low, and at 0.4 it was 2% too low.

The half duct is 8 voxels high at 160 voxels per metre and 16 at 320. The
plate of 2 mm is thinner than a voxel in both.

- The flow through the outlet equals the displacement of the piston to within
  1e-10.
- In steady flow the piston and the plate must carry the same load. Their
  averages agree within 2%.
- The water starts from rest and the jet needs about a second to settle. The
  average covers the last of four seconds.
- The flow is two-dimensional. Leakage, valves, cavitation and turbulence
  models are not tested.

## Momentum in partly covered voxels

The edge of the plate cuts through a row of voxels unless the open part is
0.5. Only the opening passes water, and behind it the flow spreads to the full
width of the voxel. The solver used to give the whole voxel the speed of the
gap. This leaked momentum. The force was then 11 to 22% too low at 0.4, 0.6
and 0.7, and the loads on plate and piston differed by up to 10%. Now the
fluid of such a face carries the momentum ρ α A h u, where α is its open part.
The [friction](voxel-pipe.md#friction-at-a-wall) acts on the same mass.

[Fixed solids](voxel-cut-cells.md) outside of `MovingCutTank` still use the full
mass.
