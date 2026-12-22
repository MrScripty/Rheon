// Constant-density MAC channel pressure inverse. X and Z are periodic.
// Reflect cell centres evenly at both impermeable Y faces, so the Fourier
// operator on 2*ny rows restricts to the discrete Neumann operator.
#pragma once
#include "channel_common.cuh"
#include <cufft.h>
#include <cmath>
#include <cstdint>
#include <initializer_list>

namespace channel {
namespace poisson {
constexpr int threads = 256;
inline int blocks_for(int n) { return (n + threads - 1) / threads; }

struct Coefficients {
    double ax, ay, az; // face areas
    double wx, wy, wz; // integrated negative Laplacian weights
};

__global__ void eigenvalues(Grid g, Coefficients c, double* table) {
    int k = blockIdx.x * blockDim.x + threadIdx.x;
    const int mx = g.nx / 2 + 1;
    const int my = g.ny + 1;
    if (k < mx) {
        double s = sinpi(double(k) / g.nx);
        table[k] = 4.0 * c.wx * s * s;
    }
    if (k < my) {
        double s = sinpi(double(k) / (2 * g.ny));
        table[mx + k] = 4.0 * c.wy * s * s;
    }
    if (k <= g.nz / 2) {
        double s = sinpi(double(k) / g.nz);
        table[mx + my + k] = 4.0 * c.wz * s * s;
    }
}

// Each real row has room for floor(nx/2)+1 complex numbers in place.
// The physical row and its reflection receive the same integrated RHS.
__global__ void assemble(Grid g, Coefficients c, const double* u, double dt,
                         double* rhs, double* padded) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= g.n) return;
    int x = i % g.nx, y = i / g.nx % g.ny, z = i / (g.nx * g.ny);
    int right = i + 1 - (x == g.nx - 1 ? g.nx : 0);
    int front = i + g.nx * g.ny - (z == g.nz - 1 ? g.n : 0);
    const double *v = u + g.n, *w = v + g.n;
    double top = y == g.ny - 1 ? 0.0 : v[i + g.nx];
    double b = (c.ax * (u[i] - u[right]) + c.ay * (v[i] - top)
                + c.az * (w[i] - w[front])) / dt;
    int pitch = 2 * (g.nx / 2 + 1);
    int row = 2 * g.ny * z;
    rhs[i] = b;
    padded[x + pitch * (row + y)] = b;
    padded[x + pitch * (row + 2 * g.ny - 1 - y)] = b;
}

__global__ void invert(Grid g, int count, const double* table, cufftDoubleComplex* modes) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= count) return;
    if (i == 0) {
        modes[0] = make_cuDoubleComplex(0.0, 0.0);
        return;
    }
    int mx = g.nx / 2 + 1;
    int x = i % mx, y = i / mx % (2 * g.ny), z = i / (2 * g.ny * mx);
    double eigen = table[x] + table[mx + min(y, 2 * g.ny - y)]
                 + table[mx + g.ny + 1 + min(z, g.nz - z)];
    // Both transforms are unnormalised and the reflected domain has 2N cells.
    double scale = 1.0 / (2.0 * g.n * eigen);
    modes[i].x *= scale;
    modes[i].y *= scale;
}

// Read only the inverse transform when taking differences. Every thread
// writes one pressure and its own three lower faces, including the seams.
// Reapply the spatial operator at every row including the gauge cell.
__global__ void correct(Grid g, Coefficients c, double* u, double dt, const double* padded,
                        const double* rhs, double* pressure, double* residual) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= g.n) return;
    int x = i % g.nx, y = i / g.nx % g.ny, z = i / (g.nx * g.ny);
    int pitch = 2 * (g.nx / 2 + 1), plane = pitch * (2 * g.ny);
    int t = x + y * pitch + z * plane;
    double gauge = padded[0];
    double p = padded[t] - gauge;
    double left = p - (padded[t + (x == 0 ? g.nx - 1 : -1)] - gauge);
    double right = p - (padded[t + (x == g.nx - 1 ? 1 - g.nx : 1)] - gauge);
    double low = y == 0 ? 0.0 : p - (padded[t - pitch] - gauge);
    double high = y == g.ny - 1 ? 0.0 : p - (padded[t + pitch] - gauge);
    double back = p - (padded[t + (z == 0 ? g.nz - 1 : -1) * plane] - gauge);
    double front = p - (padded[t + (z == g.nz - 1 ? 1 - g.nz : 1) * plane] - gauge);
    double ap = c.wx * left + c.wx * right + c.wy * low + c.wy * high
              + c.wz * back + c.wz * front;
    pressure[i] = p;
    residual[i] = rhs[i] - ap;
    u[i] -= dt * (left / g.dx);
    u[i + g.n] = y == 0 ? 0.0 : u[i + g.n] - dt * (low / g.dy);
    u[i + 2 * g.n] -= dt * (back / g.dz);
}
} // namespace poisson

struct Pressure {
    size_t bytes = 0;
    Pressure() = default;
    Pressure(const Pressure&) = delete;
    Pressure& operator=(const Pressure&) = delete;
    ~Pressure() {
        if (forward) cufftDestroy(forward);
        if (inverse) cufftDestroy(inverse);
        if (work) cudaFree(work);
        if (padded) cudaFree(padded);
    }

    int init(Grid g, cudaStream_t stream, size_t limit) {
        if (forward || inverse || g.nx < 2 || g.ny < 2 || g.nz < 2
            || g.nx > 1000 || g.ny > 1000 || g.nz > 1000 || g.n != g.nx * g.ny * g.nz
            || !(g.dx > 0 && g.dy > 0 && g.dz > 0)) return cudaErrorInvalidValue;
        grid = g;
        queue = stream;
        double ax = g.dy * g.dz, ay = g.dz * g.dx, az = g.dx * g.dy;
        coeff = {ax, ay, az, ax / g.dx, ay / g.dy, az / g.dz};
        for (double w : {coeff.wx, coeff.wy, coeff.wz})
            if (!std::isnormal(w)) return cudaErrorInvalidValue;

        // One stream executes the plans in sequence. Disable automatic
        // allocation before planning so their scratch is charged just once.
        size_t workspace = 0;
        int code = plan(forward, CUFFT_D2Z, workspace);
        if (!code) code = plan(inverse, CUFFT_Z2D, workspace);
        if (code) return code;
        modes = (g.nx / 2 + 1) * 2 * g.ny * g.nz;
        int entries = (g.nx / 2 + 1) + (g.ny + 1) + (g.nz / 2 + 1);
        size_t data = sizeof(double) * (size_t(2) * modes + entries);
        if (workspace > SIZE_MAX - data) return cudaErrorInvalidValue;
        bytes = data + workspace;
        if (bytes > limit) return -4;
        if (workspace) {
            if (int e = cudaMalloc(&work, workspace)) return e;
            if (int e = cufftSetWorkArea(forward, work)) return 20000 + e;
            if (int e = cufftSetWorkArea(inverse, work)) return 20000 + e;
        }
        if (int e = cudaMalloc(&padded, data)) return e;
        table = padded + size_t(2) * modes;
        poisson::eigenvalues<<<poisson::blocks_for(entries), poisson::threads, 0, queue>>>(
            g, coeff, table);
        return cudaGetLastError();
    }

    int project(double* velocity, double* pressure, double* rhs, double* residual, double dt) {
        if (!padded || !std::isfinite(dt) || dt <= 0.0) return cudaErrorInvalidValue;
        auto spectrum = reinterpret_cast<cufftDoubleComplex*>(padded);
        int blocks = poisson::blocks_for(grid.n);
        poisson::assemble<<<blocks, poisson::threads, 0, queue>>>(
            grid, coeff, velocity, dt, rhs, padded);
        if (int e = cudaGetLastError()) return e;
        if (int e = cufftExecD2Z(forward, padded, spectrum)) return 20000 + e;
        poisson::invert<<<poisson::blocks_for(modes), poisson::threads, 0, queue>>>(
            grid, modes, table, spectrum);
        if (int e = cudaGetLastError()) return e;
        if (int e = cufftExecZ2D(inverse, spectrum, padded)) return 20000 + e;
        poisson::correct<<<blocks, poisson::threads, 0, queue>>>(
            grid, coeff, velocity, dt, padded, rhs, pressure, residual);
        return cudaGetLastError();
    }

private:
    Grid grid{};
    poisson::Coefficients coeff{};
    int modes = 0;
    cudaStream_t queue = nullptr;
    cufftHandle forward = 0, inverse = 0;
    double *padded = nullptr, *table = nullptr;
    void* work = nullptr;

    int plan(cufftHandle& handle, cufftType type, size_t& workspace) const {
        size_t size = 0;
        if (int e = cufftCreate(&handle)) return 20000 + e;
        if (int e = cufftSetAutoAllocation(handle, 0)) return 20000 + e;
        if (int e = cufftSetStream(handle, queue)) return 20000 + e;
        if (int e = cufftMakePlan3d(handle, grid.nz, 2 * grid.ny, grid.nx, type, &size))
            return 20000 + e;
        if (size > workspace) workspace = size;
        return 0;
    }
};
} // namespace channel
