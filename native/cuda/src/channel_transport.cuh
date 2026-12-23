#pragma once
#include "channel_common.cuh"

namespace channel {
// One thread advances all three unique lower faces of one cell. Frozen
// advecting mass fluxes are averaged onto each dual volume, matching the
// homogeneous Centered branch of voxel_material/transport.rs.
template<int stage>
__global__ void advect(Grid g, const double* original, const double* src,
                       double* dst, double dt, double* shear) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= g.n) return;
    Neighbours nb(g, i);
    int y = (i / g.nx) % g.ny;
    const double inv_h[3] = {1. / g.dx, 1. / g.dy, 1. / g.dz};
    #pragma unroll
    for (int a = 0; a < 3; ++a) {
        if (a == 1 && y == 0) {
            dst[g.n + i] = 0.;
            continue;
        }
        const int idx = a*g.n + i;
        const double u = src[idx];
        double flux = 0.;
        #pragma unroll
        for (int b = 0; b < 3; ++b) {
            const int j = b*g.n + i;
            const double low = .5*(original[j] + original[j + nb.low[a]]);
            const double high = a == b
                ? .5*(original[j] + original[j + nb.high[b]])
                : .5*(original[j + nb.high[b]] + original[j + nb.low[a] + nb.high[b]]);
            double left = .5*(src[idx + nb.low[b]] + u);
            double right = .5*(src[idx + nb.high[b]] + u);
            // Transport into a constrained normal face uses the donor.
            if (a == 1 && b == 1) {
                if (y == 1) left = low > 0. ? 0. : u;
                if (y == g.ny - 1) right = high > 0. ? u : 0.;
            }
            const double down = low*left;
            flux += (high*right - down)*inv_h[b];
            if (a == 0 && b == 1) {
                // Positive shear transports +X momentum towards the low wall.
                if (stage == 0) shear[i] = -down / 6.;
                if (stage == 1) shear[i] -= down / 6.;
                if (stage == 2) shear[i] -= (2./3.)*down;
            }
        }
        double next = u - dt*flux;
        if (stage == 1) next = .75*original[idx] + .25*next;
        if (stage == 2) next = original[idx]/3. + (2./3.)*next;
        dst[idx] = next;
    }
}

// Warp reductions are deterministic. Map all nonfinite maxima to +infinity
// so fmax cannot conceal a failed trial from the host.
template<bool maximum>
__device__ inline double combine(double a, double b) {
    if (maximum) return isfinite(a) && isfinite(b) ? fmax(a,b) : CUDART_INF;
    return a + b;
}
template<bool maximum>
__device__ inline double warp_result(double v) {
    #pragma unroll
    for (int d = 16; d; d >>= 1) {
        v = combine<maximum>(v, __shfl_down_sync(0xffffffff, v, d));
    }
    return v;
}

struct Driving {
    double sum, bound;
};

// One block per chunk, then a single block for the entire domain.
template<bool final>
__global__ void drive_sum(Grid g, const double* u, const double* spectral,
                          Driving* parts, int count, Driving* total) {
    __shared__ Driving buffer[8];
    double sum = 0., bound = 0.;
    for (int i = blockIdx.x*blockDim.x + threadIdx.x; i < count; i += blockDim.x*gridDim.x) {
        sum += final ? parts[i].sum : u[i];
        bound = combine<true>(bound, final ? parts[i].bound : spectral[i]);
    }
    const int lane = threadIdx.x % 32;
    Driving partial = {warp_result<false>(sum), warp_result<true>(bound)};
    if (!lane) buffer[threadIdx.x / 32] = partial;
    __syncthreads();
    if (threadIdx.x < 32) {
        partial = lane < 8 ? buffer[lane] : Driving{0.,0.};
        Driving result = {warp_result<false>(partial.sum), warp_result<true>(partial.bound)};
        if (!lane) {
            if (final) *total = result;
            else parts[blockIdx.x] = result;
        }
    }
}

__device__ inline double energy(int n, const double* u, int i) {
    return .5*(u[i]*u[i]+u[i+n]*u[i+n]+u[i+2*n]*u[i+2*n]);
}

__global__ void drive_velocity(Grid g, double* field, double* stats,
                               double change, double remainder) {
    int i = blockIdx.x*blockDim.x + threadIdx.x;
    if (i >= g.n) return;
    stats[9*g.n+i] = energy(g.n,field,i);
    field[i] = (field[i] + change) + remainder;
    stats[8*g.n+i] = field[i];
}
} // namespace channel
