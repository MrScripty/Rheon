# Slivers next to moving walls

A wall that moves through a fixed grid keeps creating very small pieces of
fluid and solid. A corner enters a voxel, an edge leaves a face, or a thin gap
closes. Areas and volumes are resolved to about 1e-12 of a voxel. A corner
that reaches 1e-4 voxels into its neighbor has an area of about 1e-8, which is
resolved, and a volume of about 1e-13, which is not. The solver used to reject
such a pose. A slow wall can stay in that range for many steps, so shorter
steps did not help and the run stopped.

## Rules

1. A voxel that a wall cuts and that has an open face keeps at least 1.8e-12
   of its volume in the fluid and in the solid.
2. In a voxel split into parts, a part without measurable volume is closed.
   The pressure solve sends the flow through the other openings.
3. A face that is open at one end of a step only, with a mean opening that
   rounds to zero, uses the mean of both ends.
4. A face that is closed at both ends of a step may open in between by up to
   1e-6 of its area on average. It then counts as closed. Larger temporary
   openings still need a shorter step.
5. The checks of the total volume allow for the first rule. They count only
   the voxels whose volume changes.
6. The edge of a blade or plate can separate the fluid in a voxel although
   both sides meet in the next one. If the edge ends at most 1/8 voxel beyond
   the face, and nothing else resolves the voxel, both sides count as one
   region. A wall that continues further still seals.
7. While an edge passes through a voxel, some fluid may change sides during
   the step. The step is accepted if that part is at most 1/64 of the voxel.
   A plate through the whole voxel has at least 1/32.

`step_bodies_up_to`, `step_up_to` and the steps of a free body also choose
their retries differently. A large divergence halves the step as before. A step
above a stability limit is shortened by the excess plus 10%, to between 0.5 and
0.9 of its length, because most of them exceed it by less than 3%. If the geometry of the end pose fails, the next trials take
0.5, 0.8, 0.35, 0.65 and 0.25 of the step, and then the same fractions of a
step one fifth as long. There are at most 24 retries. Halving alone soon ends
at poses so close together that they all fail for the same reason.

If two steps in a row fail like this, the length of the step matters rather than single
poses, as with the thin edge of a turning blade. The next steps then start with 1.3
times the last length that worked, and try 0.8, 0.65, 0.5, 0.35 and 0.25 of it. A
failed trial costs about a sixth of a step. With a ship propeller, this saves
21% of the steps and 10% of the time compared to a growth of 1.2 and the order above.

## Flow through pinholes

A corner can also leave an opening of a thousandth of a face between two
pockets. Water on one side drives air through it at tens of m/s.

- The fluid carries its momentum through a pocket. An opening keeps its
  difference from the mean flow of the face only as far as the flow upstream has
  the same difference. The speed then settles near √(p/ρ). It used to grow without
  bound.
- The limit on speed × step / voxel size uses the mean speed through a face, without
  regard to direction. The flow through a pinhole is implicit in time, so it does
  not need a limit of its own.

A column of water that collapses against a box turned by 17° needed 179 steps
for 0.25 s on 16³ voxels. Now it needs 86. On 32³ voxels, the number of steps for the first
0.2 s fell from about 300 to 128, and the fastest opening from 223 to 64 m/s.

## Search for poses that fail

An empty jug with 48 sides tips by 80° about its rim in 1.5 s on a grid of
4 mm. Each run covers the time from 0.1 to 1.5 s. When a step fails after all
retries, the search counts it and restarts a little later.

| Version | Grid positions | Steps | Retries | Steps that failed |
| --- | ---: | ---: | ---: | ---: |
| Rule 2 only, halving | 2 | 3562 | 3929 | 28 |
| Rule 2, new retries | 2 | 1663 | 1161 | 2 |
| Rules 2 and 3, new retries | 3 | 2486 | 1687 | 2 |
| All rules | 3 | 2160 | 178 | 0 |

The step limit was 2 ms. The first row also shortened its next step after each
retry, which explains part of its number of steps.

## Limits

- The error in `divergence` is a volume flux divided by the volume of the
  voxel. In a sliver it can exceed 1e-5 1/s although the flux is at rounding.
  Choose the limit [from the flow](voxel-solve-limits.md).
- A sliver that no face opens to is still rejected, and so is a voxel that a
  solid divides in a way the solver cannot partition.
- The search used one shape and no water. It cannot show that no pose fails.
