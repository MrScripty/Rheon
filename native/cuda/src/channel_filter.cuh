#pragma once
#include "channel_measure.cuh"

namespace channel {
namespace filter {

struct Boxes {
    int fx, fy, fz, nx, ny, area, bins;
};

// Use one lane per small box, or an entire warp for a large box. In the
// latter case every lane visits the same boxes in the same order.
template<bool wide>
__global__ void moments(Grid g, Boxes b, const double* u, double* parts) {
    int warp = (blockIdx.x * blockDim.x + threadIdx.x) / 32;
    int lane = threadIdx.x % 32;
    int y = warp / b.bins;
    if (y >= b.ny) return;
    int volume = b.fx * b.fy * b.fz;
    int first = wide ? warp % b.bins : (warp % b.bins) * 32 + lane;
    int stride = wide ? b.bins : b.bins * 32;
    double row[7]{};
    for (int q = first; q < b.area; q += stride) {
        int start = (q % b.nx) * b.fx + g.nx * (y * b.fy + g.ny * (q / b.nx) * b.fz);
        double mean[3]{};
        for (int r = wide ? lane : 0; r < volume; r += wide ? 32 : 1) {
            int i = start + r % b.fx + g.nx * (r / b.fx % b.fy + g.ny * (r / (b.fx * b.fy)));
            Neighbours nb(g, i);
            #pragma unroll
            for (int a = 0; a < 3; ++a) {
                int face = a * g.n + i;
                mean[a] += .5 * (u[face] + u[face + nb.high[a]]);
            }
        }
        // Each physical cell has the same volume. Form products only
        // after averaging the three centred components over the box.
        #pragma unroll
        for (int a = 0; a < 3; ++a) {
            if (wide) mean[a] = warp_result<false>(mean[a]);
            mean[a] /= volume;
            row[a] += mean[a];
            row[a + 3] += mean[a] * mean[a];
        }
        row[6] += mean[0] * mean[1];
    }
    #pragma unroll
    for (int k = 0; k < 7; ++k) {
        double sum = wide ? row[k] : warp_result<false>(row[k]);
        if (!lane) parts[7 * warp + k] = sum;
    }
}

__global__ void average_planes(Boxes b, const double* parts, double* rows) {
    int y = (blockIdx.x * blockDim.x + threadIdx.x) / 32;
    if (y >= b.ny) return;
    int lane = threadIdx.x % 32;
    #pragma unroll
    for (int k = 0; k < 7; ++k) {
        double partial = 0.;
        for (int q = lane; q < b.bins; q += 32)
            partial += parts[7 * (y * b.bins + q) + k];
        double sum = warp_result<false>(partial);
        if (!lane) rows[7 * y + k] = sum / b.area;
    }
}

inline int measure(Grid g, cudaStream_t stream, const double* u, int fx, int fy, int fz,
                   Plane* scratch, int bins, double* output) {
    int nx = g.nx / fx, area = nx * (g.nz / fz);
    Boxes b{fx, fy, fz, nx, g.ny / fy, area, bins < area ? bins : area};
    // Both arrays fit inside the existing partial reduction region. Leave
    // the full-height diagnostic rows and all prediction fields intact.
    static_assert(2 * 7 * sizeof(double) <= sizeof(Plane));
    double* parts = reinterpret_cast<double*>(scratch);
    double* rows = parts + 7 * b.bins * b.ny;
    int blocks = (b.ny * b.bins + 3) / 4;
    if (fx * fy * fz >= 32)
        moments<true><<<blocks, 128, 0, stream>>>(g, b, u, parts);
    else
        moments<false><<<blocks, 128, 0, stream>>>(g, b, u, parts);
    if (int e = cudaGetLastError()) return e;
    average_planes<<<(b.ny + 3) / 4, 128, 0, stream>>>(b, parts, rows);
    if (int e = cudaGetLastError()) return e;
    return cudaMemcpyAsync(output, rows, 7 * b.ny * sizeof(double), cudaMemcpyDeviceToHost, stream);
}
} // namespace filter
} // namespace channel
