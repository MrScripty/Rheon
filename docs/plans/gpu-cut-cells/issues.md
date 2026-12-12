# Integration issues

- Resolved. CUDA Jacobi removes cell zero before upload. CUDA multigrid now
  uploads the entire fine stencil, masks isolated dry rows and applies the
  chosen reference inside the device recurrence. Open faces keep their
  boundary diagonal. The host checks all rows against the physical operator.
- Resolved. Centroid-only wall pressure gave an erroneous hydrostatic torque
  on a small octahedron. Each patch now retains the six independent central
  second moments. The pressure gradient contribution is included in torque.
- Resolved. Treating the MAC wall sample as a velocity measured inside a thin
  sliver restricted the cylinder's first step to 24 microseconds. Wall shear
  now uses the normal distance to a resolved sample on the fluid side.
  Edge stress uses a harmonic mean of the integrated coefficients. The
  explicit stability bound is still checked. The first two 128³ collapse
  steps now accept 2 ms apiece.
- Resolved. The first over-limit cell need not be the most restrictive.
  Cut cells now use the maximum incoming or outgoing volume rate divided
  by local volume for the initial timestep cap and endpoint retry.
- Scope. Cut geometry accepts a fixed convex body and a connected fluid
  region. A locally split voxel requires more than one pressure unknown,
  so the builder rejects that case. Heat and binary diffusion are supported.
  Moving geometry, capillarity, cell merging, cut-cell authoring and archive
  support remain future work. Recording rejects these runs explicitly.
- Validation scope. Displaced volume and hydrostatic force refer to the
  supplied triangulation. Engineering use of a transient wall load requires
  a case-specific convergence study.
