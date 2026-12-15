# SST transport and equilibrium in a plane channel

**The 3D solver now advances k and ω with the mean flow in an empty
channel.** This is an experimental Reynolds-averaged model for a
single fluid and two stationary parallel no-slip walls. It has no
inlet, outlet or embedded geometry. The two tangential axes must be
periodic. It is available through the numerical API and example.
The desktop, recording format and CAD defaults are unchanged.
For velocity inlets and pressure faces see the separate
[open flat plate study](voxel-sst-plate.md). The [graded channel
study](voxel-sst-layers.md) uses both production laws, constructs
a 3D inlet and measures the influence of end shear.

Use three different checks when assessing this implementation.

1. Does each transient update apply the intended scalar fluxes and sources?
2. Do repeated 3D steps preserve a solution of the coupled stationary equations?
3. How accurate is a stationary SST prediction against an independent reference?

## Transient mean flow

The [local equations](voxel-sst-law.md) follow the SST-2003m variant
in the [Turbulence Modeling Resource](https://tmbwg.github.io/turbmodels/sst.html).
Pressure includes the isotropic turbulent stress. Recover the mechanical
mean pressure by subtracting 2ρk/3 with consistent pressure gauges.
A resolved turbulent velocity field and an SST mean field have different
interpretations. The kinetic energy k represents modeled fluctuations.

Use a fresh [ForcedCutSimulation::new_channel](../../src/voxel_material/step/forced.rs)
with positive molecular viscosity. Initialize a solenoidal mean velocity
and supply one k and ω value per cell, with X fastest. k is nonnegative
in m²/s² and ω is positive in s⁻¹. Choose a single model per simulation.
WALE and SST cannot be enabled together.

```rust
flow.enable_channel_sst(&initial_k, &initial_omega)?;
let result = flow.step_channel_at_bulk_speed(dt, Axis::X, target, |_| false)?;
let (k, omega) = flow.channel_sst().unwrap();
let budget = flow.channel_sst_report().unwrap();
```

The [transport implementation](../../src/voxel_material/viscosity/channel_sst.rs)
uses each accepted state as the input to a new trial. It evaluates
velocity gradients at cell centres, scalar gradients from the two
adjacent face slopes and wall distance along the nonperiodic axis.
The same lagged eddy viscosity enters both the stress update and the
turbulence model. Interior scalar diffusion uses the arithmetic mean of
the two total diffusivities. Momentum retains the existing harmonic
coefficient for mixed strain. Wall diffusion uses molecular viscosity,
k = 0 and the [smooth-wall ω value](voxel-sst-law.md#smooth-wall)
at half a cell from the first centre. No wall function is applied.

For each scalar q, let L be donor-cell advection and diffusion, P
production, D the destruction rate per unit q and C the signed
cross-diffusion source, zero for k. The first-order update is

```text
q_new = [q + Δt (L + P + max(C, 0))] / [1 + Δt (D + max(−C, 0)/ω)]
```

The explicit sum of outgoing advection and diffusion weights must
stay at or below 0.95. If it exceeds the bound, the ordinary retry
path shortens the interval. The implicit sink keeps a positive
denominator even near the wall. The solver rejects inadmissible
results. It never clips a negative field to zero.

The volume-mean budgets include the actual destruction and signed
cross term after implicit treatment. Advective and internal diffusive
transfers cancel in the sum. The wall term is positive into the fluid.
The two fields and their reports become visible only with an accepted
momentum and pressure step. The reported viscosity refers to the
accepted interval's input. The host budget covers twelve doubles per
cell plus the model descriptor and any extra vector capacity.
Scalar transport runs on the host, including when CUDA accelerates
bulk stress and pressure.

The [independent transfer test](../../tests/voxel_sst_transport.rs)
scatters each face flux to its two neighbours on a 9 × 8 × 7 grid
with a three-dimensional velocity curl. Both updated fields matched
in all 504 cells. It shares the constitutive law with the main solver.
[Additional tests](../../tests/voxel_sst_channel_contract.rs)
cover orientation, density, budget limits, zero energy, retries, and
cancellation. Conservation of the individual scalar updates does not
establish a discrete identity between mean strain work and modeled
energy production.

## Steady reference and the 3D check

The [half-channel calculation](../../examples/voxel_sst_channel.rs)
uses N equal cells from the wall to the symmetry plane. In a fully
developed mean flow the advective derivatives vanish. At each iterate
the momentum solution integrates linear total shear from the wall and
scales the pressure drive to maintain the prescribed bulk speed.
Tridiagonal diffusion solves update k and ω with implicit sinks.
All three fields and the drive use a relaxation weight of 0.45.

For each equation, divide the absolute integrated imbalance by the
sum of the absolute incoming and outgoing diffusive fluxes and the
magnitudes of all integrated sources. Require the maximum of these
ratios and relative bulk velocity error to be at most 10⁻¹⁰. An
unconverged iteration returns an error. The default comparison
uses arithmetic means for all interior face coefficients.

To reproduce the 3D momentum stencil exactly, `--check-3d` switches
the steady momentum coefficient to a harmonic mean. It reflects that
solution about the centre, then runs the [3D integrator](../../examples/voxel_sst_channel/equilibrium.rs)
on 4 × 2N × 4 cells. The code checks all three staggered velocity
arrays, both turbulence fields, both wall tractions and the drive
on every step. A CPU run uses channel pressure modes. The CUDA
configuration uses multigrid and GPU bulk stress.

| N per half-gap | Full 3D Y count | Arithmetic steady wall, Pa | Harmonic steady wall, Pa |
|---:|---:|---:|---:|
| 16 | 32 | 1.03117 | 0.92119 |
| 32 | 64 | 0.96324 | 0.93680 |
| 64 | 128 | 0.96196 | 0.95392 |
| 128 | 256 | 0.98915 | 0.98682 |

Across 512 accepted steps (64 per grid and backend), the largest
velocity drift was 1.56 × 10⁻¹⁰ m/s, the maximum relative k drift
5.69 × 10⁻¹⁰ and relative ω drift below 2.57 × 10⁻¹¹. Wall and drive
discrepancies from the matching equilibrium stayed below 2.74 × 10⁻¹¹
in Pa and Pa/m respectively. These tests cover preservation of
stationary solutions. The accepted physical duration varies by grid.

## Comparison with DNS

The case uses [Lee and Moser (2015)](https://doi.org/10.1017/jfm.2015.268)
at nominal friction Reynolds number 182.088. See [reference scaling](../../tools/channel_dns.md).
Unit density and a 1 m half-height give ν = 1/182.088 m²/s, bulk
velocity 15.690975649174892 m/s and reference stress 1 Pa.
The [analysis](../../tools/channel_sst.py) checks all discrete balances,
the closure coefficients, linear shear and the k budget independently.
Compare U and k with slab-averaged DNS mean velocity and half the
sum of the three DNS variances. Compare the modeled shear with
−⟨u′v′⟩ at cell interfaces. Errors are RMS differences divided by
reference RMS. Wall bias keeps its sign.

The following results use the **arithmetic steady calculation**.
N counts cells in a one-dimensional half-channel. The numerical
3D voxel limit is unchanged.

| N | First centre y⁺ | Wall bias | Mean U | Energy k | Modeled shear |
|---:|---:|---:|---:|---:|---:|
| 8 | 11.38 | +30.47% | 16.77% | 2200.38% | 45.86% |
| 16 | 5.69 | +3.12% | 1.97% | 31.82% | 6.41% |
| 32 | 2.85 | −3.68% | 1.60% | 38.42% | 5.85% |
| 64 | 1.42 | −3.80% | 1.43% | 38.64% | 5.68% |
| 128 | 0.71 | −1.09% | 1.36% | 36.63% | 3.61% |
| 256 | 0.36 | +1.57% | 1.36% | 34.75% | 4.30% |
| 512 | 0.18 | +3.33% | 1.37% | 33.56% | 5.93% |
| 1024 | 0.09 | +4.35% | 1.39% | 32.89% | 7.02% |

All 15 grid sizes converged with initial k factors 0.1, 1 and 10.
The coarse 8-cell solution has a very small equation residual yet
grossly overpredicts k. Between 128 and 1024 cells, friction bias
crosses zero and the mean profile changes little. A single grid with
a small friction error gives weak evidence of accuracy. The grid
sequence still shows sensitivity to near-wall resolution and substantial
model discrepancy in turbulent energy. It supplies no general accuracy
bound for separated flow or loads on CAD parts.

## Replay

Run from the repository root with an existing verified LM180 directory
or [fetch the reference](../../tools/channel_dns.md#acquisition-and-replay).

```sh
cargo build --locked --release --no-default-features --example voxel_sst_channel
bin=target/release/examples/voxel_sst_channel
out=$(mktemp -d)
for n in 8 12 16 24 32 48 64 96 128 192 256 384 512 768 1024; do
  for a in 0.1 1 10; do
    "$bin" "$n" "$a" > "$out/n${n}a${a}.csv"
  done
done
python3 -B -S tools/channel_sst.py "$out/report" lm180 "$out"/*.csv
"$bin" --check-3d 64 64 > "$out/cpu64.csv"
cargo test --locked --no-default-features --example voxel_sst_channel \
  --test voxel_sst_transport --test voxel_sst_channel_contract
```

For GPU pressure and stress, rebuild with `--features cuda,parallel`
on supported hardware and append `--cuda` to the `--check-3d` command.
The [companion study](voxel-channel-resolution.md) examines resolved
fluctuations with WALE, a different turbulence model.
