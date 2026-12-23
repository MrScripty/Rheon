# Engineering flow around CAD geometry at 128³

The [production follow-up](../../docs/implementation/voxel-128.md) covers
the Rust multigrid backend, compact CUDA stencil, convex rasterization
and desktop workflow developed after these experiments.

**Research recommendation.** Keep the conservative voxel solver and its acceptance checks. For general immersed objects, first test a multigrid preconditioner that follows the actual fluid connections and face coefficients. Keep [direct transforms and interface reduction](alternatives.md) for cases with the required structure. Independently, improve how CAD surfaces and narrow passages enter the equations. A converged pressure solve cannot recover a gap already lost during voxelization.

## What worked with objects

The [open-channel experiment](objects.py) reproduces the initial projection in [VoxelMaterialSimulation](../../src/voxel_material/step.rs). A unit cube starts with 1 m/s on its low-X inlet and zero elsewhere. The high-X face has zero prescribed pressure at a half-cell distance. The other faces and internal solids block normal flow. As in the Rust constructor, the projection interval is 1 s for initialization. No physical time elapses. The layered case has densities of 1,000 and 1.2 kg/m³ across the sphere's equator. The other cases use 1 kg/m³.

| Fixed object at 128³ | Correction faces | Full Poisson solves | Median seconds [range] | Maximum divergence (s⁻¹) |
|---|---:|---:|---:|---:|
| One voxelized sphere | 10,000 | 26 | 1.240 [1.235–1.484] | 1.63e-9 |
| Eight separate spheres | 29,856 | 27 | 1.444 [1.362–1.611] | 1.25e-9 |
| Sphere crossing two fluid layers | 24,720 | 28 | 1.546 [1.447–1.753] | 4.18e-9 |
| One-cell-thick plate with a hole and edge clearance | 20,464 | 53 | 2.876 [2.645–3.131] | 1.30e-9 |

The plate required almost twice as many solves as the eight spheres despite fewer correction faces. Use measured convergence as well as face counts to decide when to use this approach. All twelve projections met the original full residual and predicted and stored divergence limits. Outlet volume flow differed from 1 m³/s by at most 2.1e-14 m³/s. The earlier 12.63× comparison used a sealed, obstacle-free fixture and a different baseline. **No production speed ratio is established for these object cases.**

The [checks](test_objects.py) include an analytical empty channel and a small independent dense matrix built from fluid neighbors alone. A separate temporary Rust probe compared every face velocity with the initial state from `VoxelMaterialSimulation::new_with_solid_mask` using the same X-fastest mask, density field and inlet. Rust 1.92.0, release mode, no default features, CPU, working tree based on `f68c1327`, 2 GiB managed memory limit, [desktop pressure settings](../../src/bin/desktop/voxel_material_setup.rs). At 32³ the maximum absolute differences were 1.57e-11, 1.30e-11, 3.82e-11 and 1.48e-11 m/s in table order. At 128³ the single sphere differed by at most 9.88e-11 m/s. The other three 128³ cases used the physical stencil and face checks only. These tests do not establish no-slip accuracy, drag, heat transfer, evolving interfaces, moving solids or compressible behavior.

### How the obstacle extension works

Use the same [change of variable](alternatives.md#an-exact-interface-reduction-for-the-sealed-cube), with specific volume `a = 1/ρ` in fluid and `a = 0` in an auxiliary solid region. Leave the unit Laplacian between two solid cells. For a fluid cell i next to a solid cell j, the contrast `(aⱼ − aᵢ)/(aᵢ + aⱼ)` is exactly −1. The contribution to the fluid equation becomes

```text
(qᵢ − qⱼ) − (qᵢ + qⱼ) = −2 qⱼ
```

The solid row gets +2 qⱼ. Thus the solid subproblem is its internal graph Laplacian plus a positive diagonal on every exposed cell, with zero source. Every connected solid touches the fluid, so the unique solid solution is zero. This leaves exactly zero fluid flux through each wall. The experiment never stores a huge artificial density or selects an attachment cell. The earlier proposed single attachment remains untested.

The uniform inverse uses a type-IV cosine transform across X and type II across Y and Z. The X eigenvalues are `4 sin²(π(k + ½)/(2n))`, which account for the velocity inlet and half-cell pressure outlet. The outlet fixes the pressure reference. The physical check independently zeros blocked conductances, adds the [outlet diagonal](../../src/operator.rs), reconstructs velocities and differentiates the stored faces. A trapped fluid pocket would need another reference and is explicitly rejected.

The sealed experiment's GMRES tolerance of 2e-13 missed the 1e-8 s⁻¹ divergence limit on all four 128³ cases. A tighter 5e-15 exhausted the iteration limit for the plate. The table uses 2e-14 for every profile. This is a measured choice for these fixtures. For production, drive correction by the true cell residual and velocity limits, with a bounded restart or a general solver if convergence stalls.

### Reproduce the timings

Linux x86-64, Intel Core Ultra 9 275HX, one pinned core, Python 3.12.9, NumPy 2.5.4 and SciPy 1.18.1. Each timer includes connectivity checks, transform setup, face discovery, GMRES and pressure reconstruction. Geometry generation, RHS construction and final checks are outside the timer. From the repository root with NumPy and SciPy installed, change the affinity on hosts without CPU 4.

```sh
cd experiments/pressure_128
OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 taskset -c 4 python3 -B - <<'PY'
from objects import CASES, run
for case in CASES:
    run(16, case)
for trial in range(3):
    for case in CASES if trial % 2 == 0 else reversed(CASES):
        print(run(128, case), flush=True)
PY
```

## Start with the physical regime

| Intended result | Candidate model | Current scope |
|---|---|---|
| Viscous liquid flow, immiscible interfaces or nearly constant-density airflow | Conservative staggered-grid projection | The [voxel solver](../../src/voxel_material/README.md) supports variable material fractions, viscosity, solid loads and optional heat transfer. Heating leaves the constituent densities fixed. |
| Slow gas flow with significant thermal expansion, negligible acoustic effects | A low-Mach formulation with a divergence source derived from thermodynamics | A proposed extension. Filtering sound removes the acoustic timestep restriction while retaining expansion. [IAMR's low-speed equations](https://amrex-fluids.github.io/IAMR/docs_html/FluidsEqnsIntro.html) illustrate the distinction. |
| Shocks, pressure waves or other acoustically coupled flow | Conservative compressible flow, including viscous stress and heat flux when required | Rheon's [CPU gas solver](../../docs/api/compressible.md) advances inviscid ideal-gas Euler equations with whole-face boundaries. It lacks immersed bodies and viscous wall drag. Pressure follows from energy and density, so a faster Poisson solve does not accelerate this path. |

If one compressible scene spans a wide range of Mach numbers, consider [implicit acoustic and explicit material transport](https://arxiv.org/abs/2106.02506). This trades an acoustic stability restriction for an implicit solve. It can reuse multigrid infrastructure, although the operator and thermodynamic constraints differ from the incompressible projection. Resolving sound or shocks accurately can still require short intervals. For problems with compressible gas pockets coupled to liquid, the current two solvers would also need consistent interface kinematics, traction, energy and thermodynamics.

## Reduce work on the current grid

1. **Build the coarse pressure equations from the fluid graph.** Use regular stencils in unobstructed regions. Inside each coarse block, keep locally disconnected fluid pieces separate, respect periodic connections, and retain pressure outlets. Use face conductances to weight interpolation P and compare Galerkin coarsening `Pᵀ A P` against the [current geometric prototype](multigrid.py). A thin divider and a large density jump stress different parts of the algorithm. [Dick et al.](https://www.cs.cit.tum.de/fileadmin/w00cfj/cg/Research/Publications/2015/Fluid_simulation/MG-Poisson.pdf) study topology, and [MacLachlan et al.](https://www.math.mun.ca/~smaclachlan/research/bubbles.pdf) study discontinuous coefficients. Keep the cycle fixed, symmetric and positive definite for [PCG](https://petsc.org/main/manualpages/KSP/KSPCG/). Use [flexible GMRES](https://petsc.org/main/manualpages/KSP/KSPFGMRES/) if the preconditioner varies within a solve. Test binary32 corrections under binary64 refinement separately.
2. **Reuse work across steps.** Cache connectivity for fixed geometry. Refresh numerical weights when density changes. Compare a zero start, the last accepted pressure and a short history projected against the current operator, as suggested by [Fischer's successive right-hand sides](https://www.sciencedirect.com/science/article/pii/S0045782598000127). Rheon's [optional seeded CPU solver](../../src/pressure.rs) requires a sealed gauge. The [voxel projection](../../src/voxel_material/pressure.rs) uses the unseeded path. Discard stale guesses on topology changes and check each candidate against the current equations.
3. **Share the operator within a free-translation attempt.** With k active axes, [body motion](../../src/voxel_material/solid_motion.rs) and the [final projection](../../src/voxel_material/step.rs) request k + 2 projections with one density field. They solve for the predictor, k unit frame shifts and the shifted predictor. By linearity under these closed or periodic boundaries, the final pressure in SI units is `p_base + Σᵢ (Δvᵢ / Δt) p_unit,i`, where each unit solve uses a −1 m/s shift over 1 s. Try that combination as a seed, correct any residual and recheck stored divergence and coupled impulse. Unit responses can be reused across steps when their operator and shift fields are unchanged.
4. **Measure GPU traffic.** The [CUDA workspace](../../native/cuda/src/lib.rs) at the time of this study capped grids at 64³ total cells and [desktop authoring](../../src/bin/desktop/voxel_material_authoring.rs) capped each side at 64. With only the CUDA limit raised, each [recurrence start](../../native/cuda/src/jacobi_pcg.cu) at 128³ would upload 176 MiB of stencil rows plus 16 MiB of residual. Each [pressure download](../../src/voxel_material/cuda_pressure.rs) would add 16 MiB. Retaining unchanged rows across five nontrivial projections would avoid 704 MiB of uploads. These are byte counts. Profile setup, iterations, transfers, CPU transport and validation separately before inferring any whole-step speedup.

The most useful immediate comparison for a production developer is to freeze a real pressure problem after predictor assembly. Feed its identical face weights, open and blocked faces, RHS, pressure reference and tolerances to the current Jacobi-PCG and each candidate. Keep the original operator responsible for the final verdict. Measure total cost again inside the complete timestep, including cache rebuilds when fraction or connectivity changes.

## Spend resolution on geometry

The [convex mesh sampler](../../src/solid_mask.rs) originally capped cells times triangles at 128 million. That allowed **61 triangles at 128³** on this route. Row clipping has since removed that bottleneck. Explicit occupancy supports concavities, but uses whole cells, requires exterior clearance and [rejects disconnected fluid](../../src/voxel_material/flux_tree.rs). The separate [static obstacle geometry](../../src/static_obstacle.rs) already tracks fluid volumes, face areas and components for an axis-aligned box.

For more general CAD, test a [spatial index for triangle queries](https://doc.cgal.org/latest/AABB_tree/) and conservative embedded boundaries. Share cell fluid volumes, open face areas, centroids, wall normals and connectivity across fluxes, pressure, viscous stress and load integration. Resolve thin partitions by refinement or separate fluid pieces. Each disconnected sealed fluid region needs its own compatibility check and pressure reference. Small cut cells can force tiny explicit timesteps. [Weighted state redistribution](https://escholarship.org/uc/item/0v06k0nk) is a candidate to test for stability, bounds and conservation.

**A possible extension of the transform to partial openings.** Suppose two fluid cells share a face whose integrated pressure contribution is still `wᵢⱼ(pᵢ − pⱼ)`. In the transformed system divided by h, subtract the unit stencil's contribution. The remaining correction is `(wᵢⱼ ρᵢ / h − 1) qᵢ + (1 − wᵢⱼ ρⱼ / h) qⱼ`, with opposite signs in the two rows. This adds one face unknown for each changed connection. More general gradient reconstruction, multiple fluid regions within a voxel and moving cut cells require a separate derivation. This observation concerns the linear system alone.

If 128³ specifies the output lattice, try block refinement near walls, gaps, material interfaces and wakes. Match fluxes across levels and synchronize the projection as in [Almgren et al.](https://ccse.lbl.gov/Publications/almgren/abchw.pdf). Report volume-integrated conserved quantities and face-integrated fluxes on the requested grid. Retain loads evaluated on the resolved surface. Adaptive refinement changes the discrete problem, so keep the uniform grid when equivalence to its exact equations is required.

## Measure time to an engineering result

Compare wall time to the same physical endpoint or converged statistic at matched error. Include geometry setup, rebuilds, retries, transfers, memory and output. Check mass, momentum, energy when modeled, and the original pressure and face-divergence criteria. Separately refine space and time, shift the CAD surface by fractions of a cell, and compare pressure loss, drag, lift, wall heat transfer or shedding frequency with appropriate observations. [NASA's verification and validation tutorial](https://www.grc.nasa.gov/www/wind/valid/tutorial/tutorial.html) separates these checks. Rheon's [sphere at Re = 100](../../src/voxel_material/README.md#sphere-wake-at-reynolds-number-100) illustrates the issue. At 12 cells per diameter and 10 s, drag was within 3.4% of the reference, while wake length was still growing and 11.2% above the reference midpoint.

For turbulent design loads, specify the required mean or time-resolved quantities, turbulence model and near-wall resolution. The [Turbulence Modeling Resource](https://tmbwg.github.io/turbmodels/) provides reference problems, validation data and grids. A cube with 128 cells per side gives just 1.28 cells across a gap spanning 1% of its width. Test the gap itself. Its computed conductance may dominate a pressure-drop or cooling prediction.

For moving CAD, the [current body-attached frame](../../src/voxel_material/solid_motion.rs) supports translation along periodic directions. Independent bodies, rotation and changing fluid volumes require additional work. Test swept volumes against changes in cell occupancy and check fluid and body impulse together. Even a perfect static pressure solve leaves those moving-boundary balances untested.
