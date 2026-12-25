# Limits and start of a pressure solve

Each step of a [moving tank](../../src/voxel_material/step/rigid.rs) solves for
the pressure twice. The first solve gives the mean flow that carries the water
during the step, the second one the flow at its end. Both stop when the residual
falls below a fraction of the right-hand side and no voxel gains or loses volume
faster than `divergence_limit`.

## Choosing the limits

The examples used a divergence limit of 1e-5 1/s in every flow. In the
[pump](voxel-pump.md) water crosses about 3800 voxels per second, so this limit
asked for an error of 3e-9 of the flow, even in the smallest sliver at a wall.
About 20 of its 50 iterations served nothing else.

`PressureSettings::for_flow(speed, spacing)` follows the flow instead:

| Setting | Value |
| --- | --- |
| Relative residual | 1e-6 |
| Divergence limit | 1e-5 × speed / spacing |

The error of a solve does not add up over the steps, because every solve starts
from the actual flow and removes what the last one left. The volume of the water
follows the error directly, so take a smaller limit for a long run in which the
exact amount of water matters.

## Bodies at rest

If no body moves during a step, two things save iterations with the multigrid
solvers on the CPU and the GPU:

- The flow at the end of the last step already fits the bodies. The first solve
  accepts it if it meets the divergence limit.
- The second solve starts from the last pressure. It scales this pressure so that
  the error in the energy norm is smallest, so it is never worse than a start
  from zero.

A step with a moving body does neither. There the last pressure left 60% to 90%
of the residual and saved about 5% of the iterations in the pump.

## Measurements

Mean iterations of the second solve before and after, on the GPU:

| Scene | Bodies | Before | After |
| --- | --- | ---: | ---: |
| [Wing](voxel-wing.md), 32 voxels, 3 s | still | 24.2 | 13.1 |
| [Cylinder](voxel-cylinder.md), 12 voxels, 10 s | still | 21.6 | 14.6 |
| [Stirred tank](voxel-stirred-tank.md), 48 voxels, half a turn | moving | 28.8 | 19.4 |
| Pump, 48 voxels, a quarter turn | moving | 52.5 | 37.9 |
| [Washing machine](voxel-washer.md), 48 voxels, 0.35 s | moving | 44.9 | 33.0 |

The first solve took 7 iterations on the wing at 24 voxels before. A
[test](../../tests/voxel_moving_cut/still.rs) checks that it needs none now. The
limits account for the whole difference where bodies move.

Every printed digit of the drag, lift, power number, torque and angular momentum
stayed the same at the end of the wing, cylinder, tank and washing machine runs.
The kinetic energy in the washing machine changed by 2e-5 of its value. In the
pump some steps were retried at other times, which gave 157 instead of 159 steps.
Its mean shaft power changed from 406.9 W to 406.4 W and its head from −0.370 m
to −0.378 m, both during the start.

The time saved is smaller, because the pressure is only a part of a step. With
the pressure on the CPU, the wing at 24 voxels took 46 instead of 57 seconds of
processor time (median of three runs). With the GPU the pressure iterations were
already cheap. The pump took 469 instead of 519 s of processor time and the tank
282 instead of 340 s, while the wing, the cylinder and the washing machine did
not become measurably faster. Other programs kept the machine busy, so these times
are rough.
