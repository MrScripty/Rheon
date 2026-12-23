# Streamwise transport of k and ω

The [graded CPU solver](voxel-layered.md) can now vary the transport
of turbulence independently of momentum. The default uses donor values
in all directions. `ScalarTransport::LimitedX` reconstructs the values
of k and ω crossing interior X faces. It leaves Y and Z transport,
the momentum method, boundary flux rules, the SST coefficients and
the pressure solver unchanged.

## Using the option

Import `ScalarTransport` from `rheon::voxel_material::layered`. Before
the first accepted step call
`flow.set_scalar_transport(ScalarTransport::LimitedX)?`. To switch
back use `ScalarTransport::DonorCell`. Read the active choice with
`flow.scalar_transport()`. Both methods use the existing trial fields.
The limited update also uses one line of at most 256 doubles on the
stack. Rejection and cancellation leave the accepted fields unchanged.

The [backward step example](../../examples/voxel_graded_backstep.rs)
accepts `--limited-scalars-x` after the momentum and disturbance
arguments and before `--clock`. It writes `scalar_transport.csv`.
The [paired comparison](../../tools/graded_transport_compare.py)
requires a common scalar method in each donor and limited momentum
pair. It reports the selection as `scalar_x`. Older runs without the
file used donor transport. A comparison of scalar methods therefore
needs two pairs, with the same momentum choice compared across pairs.

## What is limited

Consider a face where the old X velocity carries fluid from cell i
to cell j. Let b be the adjacent cell behind i. All three cells must
be wet. An opening, the riser or a missing upstream cell leaves the
donor flux unchanged. For each transported quantity q use

```text
C = |u_face| Δt / Δx
R = 1 − sum of outgoing donor and explicit diffusion weights at i
s = minmod(q_i − q_b, q_j − q_i)
D = ½ min(C (1 − C), R) s
```

The minmod function returns the smaller signed jump when the signs
agree and zero otherwise. C (1 − C) / 2 integrates the linear change
over the part of a cell swept past a face in a uniform translation.
R accounts for losses across **all** faces, including explicit
diffusion in X and Z. The existing stability check requires R ≥ 0.

The [implementation](../../src/voxel_material/layered/scalars/limited.rs)
first computes the full explicit donor update of each wet row. For
each face it then subtracts D from the source and adds D to the
receiver using only old values for the stencil. The volumes along
X are equal even when Y is graded. The corrections therefore cancel
in the volume integral.

At the receiver, D shifts at most half the imported donor weight
toward the receiver's own old value. At the source, subtracting D
moves part of its retained weight toward the old upstream value.
Each of at most two exports uses at most R/2. The corrected weights
remain nonnegative. The weight sum is the same as in the original
update, including any residual velocity divergence. This bound applies
to the explicit transport substep. Production, destruction, cross
diffusion and the implicit wall-normal solve then act on its result.

## Exact translation control

The [transport test](../../src/voxel_material/layered/scalars/tests/limited.rs)
moves a smooth pulse by ⅛ m in a 1 m duct with speed +1 or −1 m/s.
The pulse is 64 s³ (1 − s)³ over a quarter-metre interval, where s
runs from zero to one. It is zero outside. Integrating its polynomial
gives the exact initial and final cell averages. The test disables
diffusion and sources to isolate transport. The time step maintains
C = 0.5. Each intermediate state must stay in [0, 1] and conserve
the inventory. A second, constant field must remain constant.

| X cells | Donor RMS error | Limited RMS error |
|---:|---:|---:|
| 32 | 0.076960 | 0.039294 |
| 64 | 0.046774 | 0.014635 |
| 128 | 0.026143 | 0.005736 |

Both directions gave the same errors. At 128 cells the reduction is
78.1%. This measures numerical spreading in the isolated transport
test. Turbulent wake accuracy requires separate comparisons with
measurements.

Other controls activate the R bound with strong transverse flow,
reverse the X velocity, export from both sides of one cell, exclude
dry values and reject excessive Courant numbers. The
[public tests](../../tests/voxel_layered_scalar_transport.rs) reconstruct
the streamwise k transfers from changes in column inventory with
implicit destruction and wall terms removed. They cover outlet
backflow, combined limited momentum, retries and the original memory
limit.

```sh
cargo test --locked --no-default-features --lib layered::scalars -- --nocapture
cargo test --locked --no-default-features --release --test voxel_layered_scalar_transport --example voxel_graded_backstep
python3 -B -S -m unittest discover -s tools -p 'test_graded*compare.py'
```
