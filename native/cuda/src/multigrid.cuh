// Aggregation multigrid for the integrated voxel operator. See
// src/pressure/multigrid.rs for the matching CPU transfer. All levels here use
// damped Jacobi sweeps, while the CPU relaxes coarse levels in two colors.
#pragma once

namespace mg {
constexpr double damping = 0.9;
constexpr double correction = 1.7;
constexpr int coarse_sweeps = 16;
// Every level costs a few kernel launches, and a W-cycle doubles their number
// from each level to the next. It pays off from about this many cells of the
// finest grid per visit of the coarsest level.
constexpr int cells_per_visit = 20000;

struct Level {
    int nx, ny, nz, n;
    double* stencil; // diagonal (coarse: relaxation), boundary, three lower edges
    double* rhs;
    double* x;
    double* work;

    __device__ double& boundary(int i) const { return stencil[size_t(n) + i]; }
    __device__ double& edge(int d, int i) const { return stencil[size_t(2 + d) * n + i]; }
};

struct Neighbors {
    int xm, xp, ym, yp, zm, zp;

    __device__ Neighbors(const Level& a, int i) {
        const int plane = a.nx * a.ny;
        const int x = i % a.nx;
        const int y = (i / a.nx) % a.ny;
        xm = x == 0 ? i + a.nx - 1 : i - 1;
        xp = x == a.nx - 1 ? i + 1 - a.nx : i + 1;
        ym = y == 0 ? i + plane - a.nx : i - a.nx;
        yp = y == a.ny - 1 ? i + a.nx - plane : i + a.nx;
        zm = i < plane ? i + a.n - plane : i - plane;
        zp = i >= a.n - plane ? i + plane - a.n : i + plane;
    }
};

// A solid identity row is disconnected in the physical operator. Remove
// its diagonal from the transfer and use zero to suppress interpolation.
__global__ void mask_solids(Level a) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= a.n || a.boundary(i) != 1.0 || a.stencil[i] != 1.0) return;
    Neighbors j(a, i);
    if (a.edge(0, i) == 0 && a.edge(0, j.xp) == 0 &&
        a.edge(1, i) == 0 && a.edge(1, j.yp) == 0 &&
        a.edge(2, i) == 0 && a.edge(2, j.zp) == 0) {
        a.stencil[i] = 0;
        a.boundary(i) = 0;
    }
}

// A single thread owns an aggregate. The z,y,x loops keep a deterministic
// child order, include odd trailing rows and avoid atomic floating sums.
template<bool coefficients>
__global__ void aggregate(Level fine, Level coarse) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= coarse.n) return;
    const int x0 = 2 * (i % coarse.nx);
    const int y0 = 2 * ((i / coarse.nx) % coarse.ny);
    const int z0 = 2 * (i / (coarse.nx * coarse.ny));
    double sum = 0.0, wx = 0.0, wy = 0.0, wz = 0.0;
    for (int z = z0; z < z0 + 2 && z < fine.nz; ++z) {
        for (int y = y0; y < y0 + 2 && y < fine.ny; ++y) {
            for (int x = x0; x < x0 + 2 && x < fine.nx; ++x) {
                int j = x + fine.nx * (y + fine.ny * z);
                if constexpr (coefficients) {
                    // P^T A P drops all internal edges and any collapsed seam.
                    sum += fine.boundary(j);
                    if (x == x0 && coarse.nx > 1) wx += fine.edge(0, j);
                    if (y == y0 && coarse.ny > 1) wy += fine.edge(1, j);
                    if (z == z0 && coarse.nz > 1) wz += fine.edge(2, j);
                } else {
                    sum += fine.rhs[j] - fine.work[j];
                }
            }
        }
    }
    if constexpr (coefficients) {
        coarse.boundary(i) = sum;
        coarse.edge(0, i) = wx;
        coarse.edge(1, i) = wy;
        coarse.edge(2, i) = wz;
    } else {
        coarse.rhs[i] = sum;
        coarse.x[i] = coarse.stencil[i] * sum;
    }
}

__global__ void relaxation(Level a) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= a.n) return;
    Neighbors j(a, i);
    double d = a.boundary(i) + a.edge(0, i) + a.edge(0, j.xp)
             + a.edge(1, i) + a.edge(1, j.yp) + a.edge(2, i) + a.edge(2, j.zp);
    // Zero degree is permitted at coarse levels. Overflow must propagate
    // to the PCG breakdown check rather than disabling an active row.
    a.stencil[i] = !isfinite(d) ? CUDART_NAN : (d > 0 ? damping / d : 0.0);
}

__device__ inline double multiply(Level a, const double* input, int i) {
    Neighbors j(a, i);
    const double center = input[i];
    double value = a.boundary(i) * center;
    add_edge(value, input, center, j.xm, a.edge(0, i));
    add_edge(value, input, center, j.xp, a.edge(0, j.xp));
    add_edge(value, input, center, j.ym, a.edge(1, i));
    add_edge(value, input, center, j.yp, a.edge(1, j.yp));
    add_edge(value, input, center, j.zm, a.edge(2, i));
    add_edge(value, input, center, j.zp, a.edge(2, j.zp));
    return value;
}

__global__ void apply(Level a, const double* input, double* output, int gauge) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < a.n) output[i] = i == gauge ? 0.0 : multiply(a, input, i);
}

// Lift the eliminated residual onto the compatible full system. Pairwise
// reduction uses compensation both within each block and across block sums.
struct Accumulator {
    double sum, error;
    __device__ void add(double x) {
        double next = sum + x;
        error += fabs(sum) >= fabs(x) ? (sum - next) + x : (x - next) + sum;
        sum = next;
    }
};

template<bool final>
__global__ void reduce(const double* input, int n, double* output, int gauge) {
    __shared__ Accumulator partial[block_size];
    int t = threadIdx.x;
    Accumulator local{};
    for (int i = blockIdx.x * blockDim.x + t; i < n; i += blockDim.x * gridDim.x) {
        if (final || i != gauge) local.add(input[i]);
    }
    partial[t] = local;
    for (int step = block_size / 2; step > 0; step /= 2) {
        __syncthreads();
        if (t < step) {
            partial[t].add(partial[t + step].sum);
            partial[t].add(partial[t + step].error);
        }
    }
    if (t == 0) {
        double total = partial[0].sum + partial[0].error;
        if constexpr (final) output[gauge] = -total;
        else output[blockIdx.x] = total;
    }
}

__global__ void initial_smooth(Level a) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < a.n) a.x[i] = a.stencil[i] > 0 ? damping * a.rhs[i] / a.stencil[i] : 0.0;
}

__global__ void prolong(Level fine, Level coarse) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= fine.n || fine.stencil[i] == 0.0) return;
    int x = i % fine.nx;
    int y = (i / fine.nx) % fine.ny;
    int z = i / (fine.nx * fine.ny);
    int j = x / 2 + coarse.nx * (y / 2 + coarse.ny * (z / 2));
    fine.x[i] += correction * coarse.work[j];
}

__global__ void post_smooth(Level a, bool finest) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= a.n) return;
    double defect = a.rhs[i] - multiply(a, a.x, i);
    double d = a.stencil[i];
    double update = finest ? (d > 0 ? damping * defect / d : 0.0) : d * defect;
    a.work[i] = a.x[i] + update;
}

// At most eight cells, all in the same block. The restriction already
// performed the first Jacobi sweep from a zero initial guess.
__global__ void coarsest(Level a) {
    int i = threadIdx.x;
    double* x = a.x;
    double* next = a.work;
    for (int step = 1; step < coarse_sweeps; ++step) {
        next[i] = x[i] + a.stencil[i] * (a.rhs[i] - multiply(a, x, i));
        __syncthreads();
        double* swap = x;
        x = next;
        next = swap;
    }
    static_assert(coarse_sweeps % 2 == 0, "final sweep must write work");
}

__global__ void transpose_lift(Level a, int gauge) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= a.n) return;
    double shift = gauge < 0 ? 0.0 : a.work[gauge];
    a.x[i] = a.stencil[i] == 0 ? 0.0 : a.work[i] - shift;
    if (i == gauge) a.rhs[i] = 0.0;
}

struct Hierarchy {
    // Halving 1000 cells with odd sizes rounded up reaches two in nine steps.
    static constexpr int max_levels = 10;
    Level level[max_levels]{};
    int last = 0;
    double* storage = nullptr;

    ~Hierarchy() { if (storage) cudaFree(storage); }

    int allocate(Level finest) {
        level[0] = finest;
        size_t values = 0;
        while (level[last].nx > 2 || level[last].ny > 2 || level[last].nz > 2) {
            if (last == max_levels - 1) return -4;
            const Level& fine = level[last++];
            Level& a = level[last];
            a.nx = (fine.nx + 1) / 2;
            a.ny = (fine.ny + 1) / 2;
            a.nz = (fine.nz + 1) / 2;
            a.n = a.nx * a.ny * a.nz;
            values += 8 * size_t(a.n);
        }
        int code = cudaMalloc(&storage, values * sizeof(double));
        if (code) return code;
        double* next = storage;
        for (int i = 1; i <= last; ++i) {
            Level& a = level[i];
            a.stencil = next;
            a.rhs = next + size_t(5) * a.n;
            a.x = next + size_t(6) * a.n;
            a.work = next + size_t(7) * a.n;
            next += size_t(8) * a.n;
        }
        return 0;
    }

    int prepare(cudaStream_t stream) const {
        mask_solids<<<blocks(level[0].n), block_size, 0, stream>>>(level[0]);
        int code = cudaGetLastError();
        for (int i = 1; !code && i <= last; ++i) {
            const Level& a = level[i];
            aggregate<true><<<blocks(a.n), block_size, 0, stream>>>(level[i-1], a);
            if (int failure = cudaGetLastError()) return failure;
            relaxation<<<blocks(a.n), block_size, 0, stream>>>(a);
            code = cudaGetLastError();
        }
        return code;
    }

    // Improve x on one level, starting from its first smoothing sweep. The
    // result is in work.
    int descend(cudaStream_t stream, int i) const {
        const Level& a = level[i];
        if (i == last) {
            coarsest<<<1, a.n, 0, stream>>>(a);
            return cudaGetLastError();
        }
        const Level& b = level[i+1];
        for (int visit = 0; visit < visits(i); ++visit) {
            apply<<<blocks(a.n), block_size, 0, stream>>>(a, a.x, a.work, -1);
            if (int failure = cudaGetLastError()) return failure;
            aggregate<false><<<blocks(b.n), block_size, 0, stream>>>(a, b);
            if (int failure = cudaGetLastError()) return failure;
            if (int failure = descend(stream, i + 1)) return failure;
            prolong<<<blocks(a.n), block_size, 0, stream>>>(a, b);
            if (int failure = cudaGetLastError()) return failure;
        }
        post_smooth<<<blocks(a.n), block_size, 0, stream>>>(a, i == 0);
        return cudaGetLastError();
    }

    // A V-cycle on small grids and a W-cycle on large ones. Do not mix them.
    // The CPU version explains why the cycle can become indefinite when a
    // level with two visits lies above one with a single visit.
    int visits(int i) const {
        return i > 0 && (level[0].n >> last) >= cells_per_visit ? 2 : 1;
    }

    int cycle(cudaStream_t stream, int gauge) const {
        const Level& first = level[0];
        // Reuse the Krylov product for temporary partial sums and A*x.
        int nblocks = blocks(first.n);
        if (gauge >= 0) {
            reduce<false><<<nblocks, block_size, 0, stream>>>(first.rhs, first.n, first.work, gauge);
            if (int failure = cudaGetLastError()) return failure;
            reduce<true><<<1, block_size, 0, stream>>>(first.work, nblocks, first.rhs, gauge);
            if (int failure = cudaGetLastError()) return failure;
        }
        initial_smooth<<<nblocks, block_size, 0, stream>>>(first);
        int code = cudaGetLastError();
        if (!code) code = descend(stream, 0);
        if (code) return code;
        transpose_lift<<<nblocks, block_size, 0, stream>>>(first, gauge);
        return cudaGetLastError();
    }
};
} // namespace mg
