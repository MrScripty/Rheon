# Reducing the 128³ pressure solve

Rheon's [voxel projection](../../src/voxel_material/pressure.rs) admits a useful change of variable. Divide pressure by cell density. In a region of uniform density, the equation for this new variable is the **same unit-weight Poisson equation in either fluid**. Only faces where density changes need a correction. This suggests three choices for a given step.

| Structure of the current pressure operator | Candidate | What determines the cost |
|---|---|---|
| Uniform or layered, separable boundaries | Direct transform | Number of full transforms and tridiagonal solves |
| A few sharp interfaces in a box | Uniform Poisson inverse plus an interface solve | Number of unequal-density faces and full Poisson solves |
| Density gradients throughout the volume or complex connectivity | Multigrid with coefficient-dependent interpolation | Hierarchy setup, memory traffic and cycles to convergence |

For a curved, sharp interface, try the [fifth prototype](interface.py) first. On the same 128³ water sphere, it took a median 1.041 s versus 13.149 s for mixed multigrid. The median of three paired ratios was **12.63×**. These measurements cover the Python pressure solve. The cost of an accepted production timestep remains open.

## Matched 128³ trials

All trials passed [the four full-grid checks](README.md#what-a-passing-result-establishes). The water sphere had a relative residual of 1.57e-13, maximum pressure error of 2.55e-10 Pa, maximum face speed error of 2.70e-13 m/s and maximum corrected divergence of 1.19e-10 s⁻¹. The solver used only the density and assembled source. No known pressure, interface geometry or velocity solution entered the solve.

| Fixture | Method | Density-change faces | Work per solve | Solve seconds in order | Median (s) |
|---|---|---:|---|---|---:|
| Water sphere | Mixed multigrid | 24,202 | 149 V-cycles | 14.419, 13.149, 13.145 | 13.149 |
| Water sphere | Interface | 24,202 | 26 Poisson solves | 1.460, 1.020, 1.041 | 1.041 |
| Air bubble | Interface | 24,202 | 30 Poisson solves | 1.253, 1.224, 1.236 | 1.236 |
| Four-cell transition | Interface | 218,117 | 50 Poisson solves | 2.619, 2.658, 2.761 | 2.658 |
| Uniform | Interface | 0 | 1 Poisson solve | 0.071, 0.071, 0.080 | 0.071 |
| Flat layers | Interface | 16,384 | 4 Poisson solves | 0.205, 0.201, 0.218 | 0.205 |

Linux x86-64, Intel Core Ultra 9 275HX, one pinned core, Python 3.12.9, NumPy 2.5.4 and SciPy 1.18.1. Setup and pressure reconstruction are timed. Data generation and final verification are outside the timer. The matched trials alternated order after a 16³ warm-up. Paired ratios ranged from 9.88× to 12.89×. An earlier three-pair run before extracting the pressure reference diagnostic gave a median 12.25×. These small samples characterize this implementation and fixture only.

Reproduce from the repository root with NumPy and SciPy installed. Choose an available core on other hosts.

```sh
cd experiments/pressure_128
OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 taskset -c 4 python3 -B - <<'PY'
from run import Fixture, run
for method in ("interface", "mixed"):
    run(method, Fixture(16, "sphere"))
for trial in range(3):
    order = ("interface", "mixed")
    for method in order if trial % 2 == 0 else reversed(order):
        print(run(method, Fixture(128, "sphere")), flush=True)
for case in ("bubble", "diffuse", "uniform", "layers"):
    for trial in range(3):
        print(case, run("interface", Fixture(128, case)), flush=True)
PY
```

## Cross-check against the working Rust solver

A separate local probe used the in-progress working tree based on `f68c1327`, Rust 1.92.0, release mode and a 2 GiB workspace limit. It sent the 128³ profiles and original predictors in X-fastest order. It reconstructed fractions as `(ρ − 1.2) / (1000 − 1.2)`, made a [material state](../../src/voxel_material/state.rs) with those two pure densities, and rebuilt each face density from its adjacent half-cells. [PressureOperator](../../src/operator.rs) rebuilt the RHS from the predictor at 0.002 s. The [desktop pressure settings](../../src/bin/desktop/voxel_material_setup.rs) use relative residual 1e-11, absolute residual 1e-12 and divergence 1e-8 s⁻¹.

With feature `accepted-pressure-warm-start`, [solve_rhs_with_initial_pressure](../../src/pressure.rs) accepted each reconstructed pressure with the iteration budget set to **zero**. The probe then called `correct_candidate_f64` and `divergence_f64` on the original faces.

| 128³ manufactured case | Rust full residual L2 | Maximum stored velocity divergence (s⁻¹) |
|---|---:|---:|
| Water sphere | 1.82e-13 | 1.19e-10 |
| Air bubble | 7.74e-14 | 1.08e-10 |
| Four-cell transition | 3.24e-13 | 8.24e-11 |

Starting cold, the existing CPU [MaterialProjectionWorkspace](../../src/voxel_material/pressure.rs) converged on the water sphere in 1,645 of 2,000 iterations. The CUDA workspace rejected its shape before dispatch. The [CUDA wrapper](../../native/cuda/src/lib.rs) caps the total at 64³ cells, while the [desktop editor](../../src/bin/desktop/voxel_material_authoring.rs) and [run specification](../../src/bin/desktop/run_sets/voxel_material.rs) cap each side at 64. The [numerical API](../../src/voxel_material/mod.rs) permits 128³. These are independent capacity limits. A candidate running in Rust or CUDA will need its own workspace accounting and a matched whole-step comparison.

## An exact interface reduction for the sealed cube

Start from the [integrated stencil](grid.py) `A p = b` with cubic cell width `h`, positive cell densities and arithmetic face densities. Write `D = diag(ρ)`, `p = D q`, and `f = b/h`. The contribution from a face between cells i and j to row i, divided by h, is

```text
2(ρᵢqᵢ − ρⱼqⱼ)/(ρᵢ + ρⱼ) = (qᵢ − qⱼ) + δᵢⱼ(qᵢ + qⱼ)
δᵢⱼ = (ρᵢ − ρⱼ)/(ρᵢ + ρⱼ)
```

Row j receives the opposite contribution. Let L be the positive unit-weight box Laplacian. For each unequal-density face, put one column `eᵢ − eⱼ` into U and one column `δᵢⱼ(eᵢ + eⱼ)` into V, where e denotes a cell basis vector. Then `A D / h = L + U Vᵀ`. This identity follows directly from Rheon's face formula.

Let G solve the uniform problem by discrete cosine transform with the constant mode set to zero. Check compatibility of b first. Every column of U sums to zero. With `y = Vᵀ q`, eliminating the cell unknowns gives

```text
(I + Vᵀ G U) y = Vᵀ G f
q = G (f − U y)
p = D q
```

Mean-zero q fixes the ambiguity because the null vector of AD is `D⁻¹ 1`, which has positive mean. Subtract the recovered pressure at cell zero from every pressure to restore Rheon's sealed-box gauge. [The prototype](interface.py) applies the generally nonsymmetric face system with [GMRES](https://doi.org/10.1137/0907058). [Deng, Ito and Li](https://doi.org/10.1016/S0021-9991%2802%2900028-1) also combine interface unknowns with a fast 3D Poisson solver in a different discretization based on jump conditions.

The [128³ sphere](grid.py) has 8,056, 8,078 and 8,068 density changes along the three axes, or **24,202 face unknowns** for 2,097,152 cells. Each application still performs a full 3D transform pair. A dense binary64 face matrix would occupy 4.36 GiB. Storing 41 face vectors for a restart length of 40 costs 7.57 MiB, excluding transform buffers and other workspace. For a checkerboard all `3 × 127 × 128² = 6,242,304` internal faces differ and those same vectors cost 1.91 GiB. Count faces before allocating. Dropping small jumps changes the operator unless the approximation is confined to a preconditioner.

## How the four existing experiments fit

**Separate every invariant axis.** The [layered transform](transform.py) retains all 16,384 horizontal modes and solves a 128-cell line per mode. The pressure source can vary arbitrarily in 3D subject to compatibility. With one invariant axis, transform that axis alone and solve independent 2D systems. The [square cylinder](../../examples/voxel_square_cylinder_wake.rs) spans its periodic Z direction and uses constant density, making it a candidate for this extension. Its pressure outlet stays in each transverse problem. [Costa's one-axis solver](https://arxiv.org/abs/2106.03583) demonstrates this decomposition. The existing sealed-box transform cannot directly handle that scene.

**Improve multigrid before reducing precision further.** The [multigrid experiment](multigrid.py) combines density-dependent coarse face weights with fixed geometric interpolation. Try interpolation P based on the actual face conductances and coarse matrices `Pᵀ A P` so pressure errors can vary across weak connections. Include setup costs and extra coarse storage. [MacLachlan, Tang and Vuik](https://www.math.mun.ca/~smaclachlan/research/bubbles.pdf) examine this choice in bubbly flows. The [recorded sphere comparison](README.md#recorded-128³-runs) found a median paired 1.76× gain using binary32 corrections, with 149 cycles in both versions. Keep the original operator, outer residual and updates in binary64. [Tamstorf, Benzaken and McCormick](https://arxiv.org/abs/2007.06628) analyze why correction cycles can tolerate lower precision.

**Higher dimensions help when the data compress.** A reshape into 4 or 5 indices preserves all 2²¹ entries. The [tensor train](tensor_train.py) already uses 21 binary indices. [Quantics folding](https://www.mis.mpg.de/publications/preprint-repository/article/2009/issue-55) can exploit low ranks, but the experiment's 308 pressure-core values describe a three-mode solution. Dense encoding and reconstruction remain, the direct transform was faster on the same input, and [a broadband input exceeds the rank cap](test_pressure.py).

For example, a 4D array of 128 × 128 × 16 × 8 entries can encode Z as `8a + b`. A step from b = 7 to b = 0 must carry into a to preserve the original neighbor. Giving a and b independent spatial neighbors would change the equation. Packing four real pressures into a quaternion similarly leaves four independent real values to update. Any method returning every binary64 voxel pressure must still write at least 16 MiB. The opportunity is to avoid repeatedly iterating over that many values or to make each pass cheaper.

## Pressure as a field plus one reference value

The [gravity diagnostic](gauge.py) tests a second representation. Starting from rest, apply −9.81 m/s² along Z for 0.002 s on the interior faces. Use the same density profiles as above. Solve for mean-zero q and perform one additional solve for the residual. Remove numerical mean drift only from the correction equation. Measure both representations of the same refined result against the original forcing.

In a sealed box, pressure differences can be computed from `P = D q` while keeping the reference `P[0]` separately. The value presented at cell i is `P[i] − P[0]`. Subtracting the reference first and rounding every cell to binary64 can lose the small differences that drive flow in the light fluid. The bubble's reference was 4,093.106 Pa.

| 128³ gravity case | Relative residual, separate reference | Relative residual, shifted voxels | Maximum divergence, shifted voxels (s⁻¹) |
|---|---:|---:|---:|
| Flat layers | 2.97e-14 | 9.89e-12 | 2.48e-11 |
| Water sphere | 1.05e-13 | 2.40e-13 | 3.88e-13 |
| Air bubble | 6.53e-14 | **3.08e-11** | 1.24e-10 |
| Four-cell transition | 1.06e-13 | 2.41e-13 | 3.89e-13 |

Run `OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 python3 -B experiments/pressure_128/gauge.py` from the repository root. This diagnostic reports failures too. The shifted bubble misses the pressure criterion despite passing the divergence check. Its RHS norm was 0.10839, so the relative limit of 1e-11 governs over the absolute limit of 1e-12. The separate reference gave 2.18e-13 s⁻¹ maximum divergence. This tests the discrete equation and face correction. Only the flat layers have an independent hydrostatic velocity reference here.

Rheon currently expects a [gauge-zero pressure array](../../src/pressure.rs). The separate reference would need explicit handling by the residual, gradient, force, inspection and recording paths. Reconstructing a shifted array and handing it to the present solver brings back the rounding error. Pressure outlets fix an absolute datum and need their own treatment.

## What would establish a production improvement

Use the original [full residual, compatibility and predicted divergence tests](../../src/pressure.rs) and [stored face divergence test](../../src/voxel_material/pressure.rs) after reconstruction. For the interface method, if `r = Vᵀ G f − (I + Vᵀ G U) y`, then `b − A p = −h U r` in exact arithmetic. A relative face residual alone cannot establish the required physical accuracy.

Compare [whole accepted steps](../../src/voxel_material/step.rs) against CPU and CUDA Jacobi-PCG separately at equal simulated time and accuracy. Include setup, transfers, rejected attempts, peak memory, phase balance and forces. The Python experiments cover frozen projections. Moving fractions can spread density differences, and changing boundaries require separate derivations.

One untested extension for a fixed immersed solid in a closed, connected fluid is to give its interior a fictitious unit Laplacian and zero source. Cancel each fluid–solid edge of L with `−(eᵢ − eⱼ)(eᵢ − eⱼ)ᵀ` except for one attachment per face-connected solid. Summing the solid rows forces zero flux through the lone attachment while avoiding an extra free constant per solid. Discard the fictitious values and verify against the original [blocked-face operator](../../src/operator.rs).
