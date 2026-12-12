# Incremental pressure on stationary cut cells

One integration owner in the existing working tree. Keep user changes,
single-grid defaults, earlier constructor identities and numerical gates.
The previous study found pressure impulse more sensitive than shear to
the extent of a nested block. Investigate splitting separately from
spatial resolution.

1. Match the old pressure impulse on each staggered control volume to
   the actual mass and pressure correction used by projection. Preserve
   sealed hydrostatics, correct the timestep estimator's pressure history,
   and start a fresh pressure solve after a block grows.
2. Use the same three stages on full CUDA stencils, keeping irregular
   stencils on the host. Validate native buffer use and resource limits.
3. Expose through both cut examples and desktop for fixed sealed or
   periodic meshes. Bind the new geometry and method to versions distinct
   from the earlier draft, frozen input and recording identities.
4. Check an independent force and momentum balance, pressure history,
   cancellation, archive and cold replay, CPU/CUDA agreement, and the
   bracket through 128³. Compare at matched time. Record limitations.
   Scope excludes open flow, moving solids, changes to the surface
   reconstruction, two-way refinement and turbulence certification.

Completed. See the [execution record](execution-ledger.md),
[findings](issues.md) and [pressure study](../../implementation/voxel-validation.md#incremental-pressure-on-the-bracket).
