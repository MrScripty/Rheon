# Momentum when the fine block reaches the openings

The 16³ bracket inlet run grows from a 28 × 28 × 24 block to full
32³ coverage at 1 ms. The [transfer test](../../src/voxel_material/step/refinement/transfer/growth_tests/open_moment.rs)
isolates growth at that instant, before the next physical step. It
compares the reported jump with both a direct integral of staggered
momentum and a prediction from normal volume rates.
The [open bracket comparison](voxel-composite-momentum.md) follows the
same transfer through the accepted interval and compares the resulting
drag with a uniform fine simulation.

## Why matching total flow can leave an X momentum jump

Only the newly refined shell changes. It contains full rectangular
fluid cells of constant density ρ. Measure x from the centre of the
unit cube. For a shell cell c, use outward volume rates q on its faces
and let D be their sum, equal to volume times discrete divergence.
Then

```text
Pₓ(c)/ρ = V (uₓ,low + uₓ,high)/2
        = Σ_faces (x_face − x_c) q_face
        = Σ_faces x_face q_face − x_c D_c .
```

Faces normal to Y and Z have zero X displacement from their own cell
centre. Summing over the shell cancels contributions on internal faces.
The overlap stays fixed, so the composite momentum change equals

```text
ΔPₓ/ρ = Σ_old tiles (x_parent Q_parent − Σ_four x_fine Q_fine)
       + (Lₓ/2) (ΔQ_in + ΔQ_out) − ΔΣ_shell x_c D_c .
```

Here Q on the old interface points **out of the old block**, opposite
to the shell normal. Both opening rates point along positive X. The
side walls are sealed. The test uses the actual face velocities and
areas on both grids, retaining even the small divergence term.

When a tile preserves its total rate, its contribution reduces to
Σ (x_parent − x_fine) Q_fine. Only tiles normal to Y or Z contribute,
with offsets of ±¼ of the parent X spacing. A split can preserve total
flow while moving its first moment. With the overlap and opening totals
fixed, no divergence-free velocity change inside the shell can alter
that X momentum. Even allowing divergence of 10⁻⁸ s⁻¹ in both fields
bounds the divergence contribution by ρ Lₓ V_shell 10⁻⁸ s⁻¹, below
4.3 × 10⁻⁹ N·s here. The argument relies on the full-fluid shell and
the stated boundaries. A remaining artificial boundary or a periodic
X seam can carry a different first moment.

## Reproduction

Run `cargo test --locked --lib old_flux_moment_predicts -- --nocapture`.
The corresponding `voxel_wall_refinement` example arguments are
`cpu-mg 16 2 --two-way --inlet=0.1 --steps=2 --end-time=0.002 --grow=4,0.0005`.
Use the additional options in each row. Density is 1 kg/m³.

| Additional options | Reported ΔPₓ (µN·s) | Old subface offsets alone (µN·s) | Absolute error of full identity (N·s) |
|---|---:|---:|---:|
| `--independent-advection` | +5.80859384833 | +5.80859384847 | 4.83 × 10⁻²⁰ |
| `--coupled-inlet --shared-viscosity --pressure-passes=2` | +7.35947030771 | +7.35947030785 | 1.44 × 10⁻¹⁸ |
| Same coupled options plus `--subface-pressure` | +7.36582743915 | +7.36582743929 | 1.83 × 10⁻¹⁸ |

On this CPU run the offsets alone predicted each jump to within
1.41 × 10⁻¹⁶ N·s. The opening term was −2.78 × 10⁻¹⁷ N·s and the
signed divergence correction ranged from −1.61 to −1.58 × 10⁻¹⁶ N·s.
The full identity also includes the measured mismatch between each
raw parent rate and the sum of its four fine rates. The independent
volume integral agreed with the full prediction within 10⁻¹⁴ N·s.

The two coupled cases isolate the pressure option. The independent
case also changes initialization, advection, and viscous coupling.
These are changes at a fixed simulation time. They should be recorded
separately from physical impulses on the bracket.

## Balancing all three components

The experimental [`--balanced-inlet` option](voxel-subface-pressure.md#selecting-the-method) replaces `--coupled-inlet`
in the last row. It sets the first moments of the fine flux offsets
over the whole artificial boundary to zero during initialization and
each subsequent projection. Each tile still matches its parent rate.
This removes the dominant X term before the old interface disappears.

Splitting the newly covered pressure opening can still move the
transverse moments. At full coverage, the [momentum transfer](../../src/voxel_material/step/refinement/transfer/momentum.rs)
can redistribute normal flow **only on newly refined pressure tiles**.
For two neighbouring subfaces, subtract Q from the outward rate on
the lower one and add Q on the higher one. Increase the rate through
the connecting face by Q in the positive tangential direction. The
net rate in each cell is unchanged. The equal and opposite normal
changes cancel in momentum, and the connecting face adds ρ h Q to
the tangential component, with h the fine spacing in that direction.
Distribute the required change equally over all eligible pairs, then
check each tile's rate, the corrected momentum and the divergence.
Prescribed inlet speeds and all old fine faces remain fixed.

Run `cargo test --locked --lib balanced_full_growth -- --nocapture`
to compare this transfer with a control using the same balanced
state at 1 ms and no outlet redistribution. Reversing the inlet
swaps the two X boundaries while keeping the bracket fixed.

| Inlet side | Initial padding | Y change before redistribution (N·s) | Final X change (N·s) | Final Y change (N·s) | Final Z change (N·s) |
|---|---:|---:|---:|---:|---:|
| Low | 2 | −5.70 × 10⁻⁸ | −1.32 × 10⁻¹⁶ | 0 | −5.31 × 10⁻²² |
| High | 2 | +1.41 × 10⁻⁶ | +5.48 × 10⁻¹⁶ | +2.71 × 10⁻²⁰ | −6.76 × 10⁻²² |
| Low | 3 | −9.68 × 10⁻⁸ | −1.35 × 10⁻¹⁶ | 0 | −8.35 × 10⁻²⁴ |

With padding 3 part of the outlet is already refined. All those
face speeds remain unchanged. In the three runs, maximum divergence
after transfer stayed below 2 × 10⁻¹² s⁻¹. Each outlet tile kept
its pre-redistribution rate to within 10⁻¹⁸ m³/s. Independent volume
integrals gave momentum changes below 10⁻¹⁴ N·s in each component.
Cancelling the next step before commit and retrying reproduced the
reported transfer exactly.

These checks cover one bracket, a uniform-density liquid and two
aligned openings. The constraint changes the velocity and pressure
solution even before growth. Compare loads and pressure residuals
against a uniform grid before choosing this option. Always inspect
the reported momentum change, especially if the new shell lacks a
free transverse direction.
