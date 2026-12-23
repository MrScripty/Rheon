# Near-wall resolution

The existing force and projection operators use a single spacing per
axis. The 64³ to 128³ bracket peak changed by 63%. The objective is
to resolve more of the velocity profile near a fixed body while keeping
the outer grid coarse. One implementation owner, existing checkout,
preserve local work, default methods, recordings and numerical gates.

1. Build a geometry-adapted 2:1 nested block, clipping the original mesh
   again. Bound both host and device allocations. Keep real periodic or
   sealed walls on axes covered in full. Start with a single homogeneous
   fluid and fixed geometry.
2. Drive fine interface velocities from conservative coarse fluxes.
   Project the finer 3D velocity with prescribed interface normals.
   Check each interface flux, actual divergence, phase balance, common
   timestep and atomic publication. Use one-way nesting, retaining the
   outer history unchanged by the inner solution.
3. Expose the method in Rust and the headless case. Test real CUDA and
   CPU paths, cancellation, bad inputs, hydrostatics, and comparison to
   a uniformly refined transient bracket at matched physical time.
   Measure coverage, memory, elapsed time, wall loads and stress.
4. After establishing the fixed-buffer comparison, permit outward
   growth along axes where independently evolved velocities disagree.
   Transfer only new full cells with a cube Laplacian solve, preserve
   the overlap and check divergence before stepping.
5. Document results and remaining work. Provide an offline comparison
   of matched wall vectors. Exclude feedback to the outer grid,
   turbulence validation and multi-material interface transport.

Completed. See the [execution record](execution-ledger.md),
[issues](issues.md) and [measurements](../../implementation/voxel-wall-refinement.md).
