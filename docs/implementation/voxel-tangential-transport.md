# Velocity accuracy where voxel density changes

**Increasing density reduced velocity error at every measured increment**
in both smooth tests. The largest initial sideways error in the vortex
came from advective momentum transfer at the two changes of spacing.
Moving the interpolated velocity to the physical interface reduced that
error. It also allowed unphysical growth of shear disturbances. The
energy-preserving alternative reduced the error less. All options are
experimental. Production and desktop defaults are unchanged.

## Comparison

Use the [translating vortex and oblique wave](voxel-viscous-decay.md)
with the same density, viscosity, face quadrature and energy budgets.
The exterior has half the stated voxel density on each axis. The slab
occupies 0.25 to 0.75 m along X and spans Y and Z. All slab cases have
shared advection, shared viscosity with fixed normal offsets, two
additional pressure passes and the same zero-mean pressure transfer.
CUDA runs use device multigrid for pressure. The new interface updates
run on the host. Nothing in this study measures a speedup.

| Report | CLI argument | Tangential transport | Shared shear |
|---|---|---|---|
| Uniform | `uniform` | Uniform grid | Uniform grid |
| Reference | `zero-mean` | Arithmetic midpoint | Linear |
| Affine | `affine` | Interpolate to the plane | Linear |
| Cubic | `cubic` | Arithmetic midpoint | Cubic |
| Direct | `combined` | Interpolate to the plane | Cubic |
| Balanced | `skew` | Skew-symmetric correction | Cubic |

### Vortex

Final vector RMS velocity errors in mm/s at 62.5 ms on CPU. These
runs use 128 steps. Only X and Y vary in this solution. The uniform
grid has N × N × 8 cells. The slab has the same local spacing.

| N per metre | Uniform | Reference | Affine | Cubic | Direct | Balanced |
|---:|---:|---:|---:|---:|---:|---:|
| 16 | 0.86576 | 6.95463 | 4.13582 | 6.93014 | 4.13167 | 4.81381 |
| 24 | 0.38757 | 4.42143 | 1.94768 | 4.39072 | 1.93544 | 2.33473 |
| 32 | 0.21911 | 3.25014 | 1.12118 | 3.22185 | 1.10745 | 1.41605 |
| 48 | 0.10011 | 2.01013 | 0.50202 | 1.98990 | 0.49035 | 0.74324 |
| 64 | 0.06078 | 1.33173 | 0.27677 | 1.31768 | 0.26789 | 0.49577 |
| 96 | 0.03744 | 0.66309 | 0.11795 | 0.65576 | 0.11303 | 0.29036 |
| 128 | 0.03223 | 0.37961 | 0.06841 | 0.37534 | 0.06571 | 0.19586 |

At 128/m, the reference, direct and balanced peak component errors
were 3.729, 0.266 and 1.035 mm/s. The coarse uniform control at
64/m beat even the direct rule in RMS. Check the time step separately.
The same 128/m endpoint with smaller steps gave these RMS errors in mm/s.

| Steps | Uniform | Reference | Direct | Balanced |
|---:|---:|---:|---:|---:|
| 128 | 0.03223 | 0.37961 | 0.06571 | 0.19586 |
| 256 | 0.01970 | 0.38288 | 0.05966 | 0.19437 |
| 512 | 0.01523 | 0.38476 | 0.05786 | 0.19406 |

At 512 steps uniform 64/m gave 0.05494 mm/s. The balanced result
changes little with step size here. A smaller step alone cannot
recover the uniform grid accuracy. These trends apply to this
solution, time and grid placement.

### Three-dimensional wave

Final vector RMS error in µm/s on CUDA at 7.8125 ms after 16 steps.
Here N applies to all three axes of a one-metre cube.

| N per metre | Uniform | Reference | Affine | Cubic | Direct | Balanced |
|---:|---:|---:|---:|---:|---:|---:|
| 16 | 576.93 | 1479.30 | 1424.31 | 1479.02 | 1424.00 | 1460.07 |
| 32 | 157.47 | 612.43 | 549.42 | 608.91 | 545.48 | 561.98 |
| 64 | 40.11 | 234.17 | 180.18 | 230.01 | 174.68 | 181.22 |
| 128 | 9.95 | 85.80 | 54.55 | 83.36 | 50.54 | 54.23 |

At 128/m the slab requires 62.5% of the device array bytes of
uniform 128³. Uniform 64³ remains more accurate here. A future
comparison should also measure time at matched error.

## Locating the initial error

`step_with_periodic_stages` on the uniform and refined solvers exposes
trial velocities after transport and diffusion. Use only the geometry
and velocity inside the callback. The trial pressure and clock may be
stale. A retry can repeat observations. Use the last pair only after
success and discard observations on failure or cancellation. The
[example](../../examples/support/vortex_stages.rs) saves its own
snapshots and checks the accepted clock. The solver needs no new
persistent velocity arrays.

Using the notation in the [exact solution](voxel-viscous-decay.md#translating-vortex),
let f be the fluctuation from the translating mean. With angle X or
Y chosen for the measured component, the pressure acceleration is
πA² sin(2X) or πA² sin(2Y). This quantity is constant across that
component's face. The advective acceleration is its negative minus
U times the X derivative of f. The viscous term is −8π²νf. Average
each term on the physical face before comparing. The
[reference](../../examples/support/vortex_rates.rs) includes a
quadrature check.

For each stage subtract the initial analytic acceleration from the
observed increment divided by Δt. This includes finite-step and
splitting errors. The total uses the final velocity minus the initial
velocity. With signed errors a, v and p, its mean square is the mean
of a² + v² + p² + 2(av + ap + vp). The
[checker](../../tools/vortex_rates.py) verifies this identity, the
matrix of cross moments and nonoverlapping coverage in each direction.

CPU RMS errors in m/s² at 128/m, Δt = 1/2048 s and U = +0.25 m/s.
The first four columns of numbers are for the Y component.

| Method | Transport | Viscous | Pressure | Y total | Vector total |
|---|---:|---:|---:|---:|---:|
| Uniform | 0.000875 | 0.000339 | 0.001042 | 0.000496 | 0.000733 |
| Reference | 0.027322 | 0.001432 | 0.002692 | 0.027602 | 0.027689 |
| Affine | 0.002201 | 0.001651 | 0.002598 | 0.002816 | 0.002966 |
| Cubic | 0.027322 | 0.001284 | 0.002659 | 0.027255 | 0.027343 |
| Direct | 0.002201 | 0.001118 | 0.002564 | 0.002436 | 0.002625 |
| Balanced | 0.005892 | 0.001125 | 0.002661 | 0.005915 | 0.006062 |

In X the reference transport and pressure errors are 0.03319 and
0.02783 m/s². Cancellation leaves a total of 0.00219 m/s² after
including viscosity. In Y the bands within two fine spacings of either
transition contain 99.91% of the reference squared error and 33.01% of
the balanced squared error. The latter redistributes part of the error
across a wider stencil.

The direct and balanced variants reduced the first-step vector error
in all 39 matching CPU cases. These cover three mean speeds (−0.25,
0 and +0.25 m/s), seven densities at Δt = 1/2048 s and two additional
step sizes at 32, 64 and 128/m. At 128/m and +0.25 m/s with a 16-fold
smaller step the reference, direct and balanced errors were 0.02916,
0.00263 and 0.00615 m/s². Cubic shear alone improved 26 of 39 cases.

## What changed at the transition

For each shared tangential flux let A denote a coarse velocity and B a
fine velocity, and let h denote fine normal spacing. The distances from
the transition are h and h/2. The arithmetic midpoint of the samples
lies h/4 to the coarse side. P interpolates the coarse velocity at the
fine transverse address. Odd edges use adjacent endpoints, and the
other transverse coordinate uses a centred slope at a quarter of the
coarse spacing. The [affine trace](../../src/voxel_material/transport/reflux/trace.rs)
is (PA + 2B)/3. This is exact for linear velocity at the plane.

For shear depending only on the normal coordinate, PA = A. With mass
rate m positive outward from the fine region the change in power from
replacing the arithmetic midpoint is −m(A − B)²/6. Flow into the fine
grid can therefore add energy even with opposite momentum impulses.
The [solver pulse test](../../src/voxel_material/step/refinement/periodic/trace_tests.rs)
measures a gain of 0.00252023 J for the affine update, with loss for
the other two rules. The test compares the actual three-stage update
against an independently assembled 12-layer ring, including reversed
flow, each axis and a wrapped neighbour.

The balanced rule adds m(pqᵀ − qpᵀ)u to momentum rate at each stage.
Here p = e_A − e_B selects the difference of the two samples. For the
normal part of q, use six positions x = (−1, −3, ½, 1½, 2½, 3½)
in fine widths and weights w = (2, 2, 1, 1, 1, 1). The weighted
mean position is zero and Σwx² = 41. A fitted slope shifted by a
quarter width gives qᵢ = wᵢxᵢ/164. Add (74/164)(P − e_Aᵀ) as a
row to qᵀ for the transverse shift. The midpoint already supplies
half that displacement and the normal fit supplies 8/164. Both p
and q sum to zero. Skew symmetry gives zero instantaneous work from
the added term. The full time step still has transport, pressure
and viscous contributions.

The [shear stencil](../../src/voxel_material/viscosity/interface/shear.rs)
optionally replaces a two-point midpoint with (−1, 9, 9, −1)/16 on
four periodic coarse endpoints. It uses the transpose for forces
and includes the absolute weights in the explicit stability bound.
The same normal distance and remaining transverse slope apply.

## Shear stability and the next candidate

The [reduced transport test](../../tools/periodic_shear_modes.py)
evolves an inviscid tangential profile with constant normal velocity.
It uses √M times velocity, so singular values of the update bound
velocity norm gain and their squares bound kinetic energy gain.
At 128/m and fine Courant number 0.4, every tested method has
spectral radius one to roundoff. The affine rule's largest gains
are 1.105 per step, 3.064 over one transit and 4.627 over ten.
The other rules stay at unity to roundoff for the four densities and
two Courant numbers tested. This is a test of a restricted operator.

There is a reason to change the coarse stencil too. For a unit ramp
normal to one transition, replacing just the midpoint flux changes
the desired momentum rate at the two adjacent cells by opposite
nonzero amounts. The ramp dotted into this change is nonzero.
Any local skew-symmetric correction has zero dot product with the
ramp and cannot reproduce that entire rate correction while leaving
all other rates centered.

A **one-dimensional prototype** changes the exchange over consecutive
triples throughout the coarse region. Write wᵢ for cell width in fine
units, dᵢ = (wᵢ + wᵢ₊₁)/2 and bᵢ = eᵢ₊₁ − eᵢ. For unit positive
mass flux add the following to the centred momentum operator.

```text
tᵢ = (wᵢ² − 1)/(8 dᵢ₋₁ dᵢ)
Σᵢ tᵢ (bᵢ bᵀᵢ₋₁ − bᵢ₋₁ bᵀᵢ)
```

This preserves constants, momentum and instantaneous kinetic energy.
It vanishes on fine triples. On a linear ramp the extra coefficient
multiplying bᵢ is tᵢdᵢ₋₁ − tᵢ₊₁dᵢ₊₁ = (wᵢ − wᵢ₊₁)/4. The corrected
flux therefore lies at the actual interface. The ramp test excludes
samples whose stencil crosses the discontinuity at the periodic seam.

For a single sine wave of amplitude 1 m/s, compute the worst RMS
error over all phases after one circuit. The largest singular value
of the two mass-weighted error columns for sine and cosine gives
that maximum. At Courant number 0.4 the three-cell rule gave 69.46,
18.60, 4.92 and 1.26 mm/s at 16, 32, 64 and 128/m. At 128/m the
balanced rule gave 4.64 mm/s. The [three-cell study](voxel-cycle-transport.md)
extends this rule to variable mass fluxes and transverse variation
in the 3D solver, including a periodic slab around the bracket.

## Checks and reproduction

The 76 vortex histories contain 13,824 accepted steps. The 252 initial
profiles contain 39,786 component planes. Across 18 CPU and CUDA pairs
the maximum difference in reported velocity RMS was 9.18 × 10⁻¹⁷ m/s
or less. Across 18 matched initial profiles the largest difference in
plane total RMS was below 8.67 × 10⁻¹⁴ m/s². The two pressure work
identities closed to 1.88 × 10⁻¹⁶ J per step. The largest accumulated
energy accounting discrepancy was 2.07 × 10⁻¹⁴ J. Pressure still does
work on stored velocities. At 128/m the balanced run measured 26.0 nJ
over 128 steps. Correct accounting alone cannot establish accuracy.

```sh
out=$(mktemp -d)
cargo build --locked --release --features parallel,cuda \
    --example voxel_vortex --example voxel_oblique_wave
bin=target/release/examples
for method in zero-mean affine cubic combined skew
do
    "$bin/voxel_vortex" cpu-mg 32 128 "$method" 2 > "$out/$method.csv"
    "$bin/voxel_vortex" cpu-mg 32 128 "$method" 2 --rates -0.25 > "$out/rate-$method.csv"
    "$bin/voxel_oblique_wave" cuda-mg 32 "$method" > "$out/wave-$method.csv"
done
python3 -B tools/vortex_decay.py "$out"/{zero-mean,affine,cubic,combined,skew}.csv
python3 -B tools/vortex_rates.py "$out"/rate-*.csv
python3 -B tools/oblique_wave.py "$out"/wave-*.csv
python3 -B tools/periodic_shear_modes.py > "$out/shear.csv"
PYTHONPATH=tools python3 -B -m unittest test_vortex_rates test_periodic_shear_modes
```

Use Bash and Python 3.11 or newer with NumPy for the matrix checks.
Omit CUDA and the cube commands for a CPU-only vortex study. With
`--rates`, the steps argument sets Δt = (1/16 s)/steps and only
one step runs. Use `uniform 0` for the vortex uniform control and
`uniform` for the wave control. These periodic studies have no
solids, cut surfaces, phase boundaries or forcing. They establish
no uncertainty bound for CAD drag, turbulence or wall stress.
