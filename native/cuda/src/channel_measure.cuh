#pragma once
#include "channel_transport.cuh"

namespace channel {
// Values returned to the Rust owner. Averages are over one XZ plane,
// except for maxima and the four pressure-system sums (21,22,26,27).
constexpr int width = 28;
struct Plane {
    double v[width];
};

template<bool initial, bool final>
__global__ void summarize(Grid g, const double* u, const double* advected, const double* stats,
                          const double* flux, const double* rhs, const double* residual,
                          const double* p, int bins, Plane* parts, Plane* output) {
    const int warp = (blockIdx.x * blockDim.x + threadIdx.x) / 32;
    const int lane = threadIdx.x % 32;
    const int y = final ? warp : warp / bins;
    if (y >= g.ny) return;
    const int area = g.nx*g.nz;
    Plane row = {};
    const int end = final ? bins : area;
    const int step = final ? 32 : bins * 32;
    for (int q = lane + (final ? 0 : (warp % bins)*32); q < end; q += step) {
        Plane point = {};
        if (final) {
            point = parts[y*bins+q];
        } else {
            const int i = q%g.nx + g.nx*(y+g.ny*(q/g.nx));
            Neighbours nb(g,i);
            const double h[3] = {g.dx,g.dy,g.dz};
            double net = 0., in = 0., out = 0.;
            #pragma unroll
            for (int a = 0; a < 3; ++a) {
                const double lo = u[a*g.n+i], hi = u[a*g.n+i+nb.high[a]];
                point.v[a] = .5*(lo+hi);
                point.v[a+3] = point.v[a]*point.v[a];
                net += (hi-lo)/h[a];
                in += (fmax(lo,0.)+fmax(-hi,0.))/h[a];
                out += (fmax(-lo,0.)+fmax(hi,0.))/h[a];
            }
            point.v[6] = point.v[0]*point.v[1];
            point.v[7] = energy(g.n,u,i);
            point.v[8] = fmax(in,out);
            point.v[9] = fabs(net);
            if (!initial) {
                point.v[10] = energy(g.n,advected,i);
                point.v[11] = stats[9*g.n+i];
                point.v[12] = stats[2*g.n+i];
                point.v[13] = stats[3*g.n+i];
                point.v[14] = stats[4*g.n+i];
                point.v[15] = stats[1*g.n+i];
                point.v[16] = stats[1*g.n+i];
                point.v[17] = stats[5*g.n+i];
                point.v[18] = stats[6*g.n+i];
                point.v[19] = flux[i];
                point.v[20] = stats[7*g.n+i];
                point.v[21] = rhs[i]*rhs[i];
                point.v[22] = residual[i]*residual[i];
                point.v[23] = fabs(residual[i]);
                point.v[24] = isfinite(p[i]) ? u[i]-stats[8*g.n+i] : CUDART_INF;
                point.v[25] = fabs(stats[4*g.n+i]);
                point.v[26] = rhs[i];
                point.v[27] = fabs(rhs[i]);
            }
        }
        #pragma unroll
        for (int k = 0; k < width; ++k) {
            const bool maximum = k == 8 || k == 9 || k == 16 || k == 23;
            row.v[k] = maximum ? combine<true>(row.v[k],point.v[k]) : row.v[k]+point.v[k];
        }
    }
    #pragma unroll
    for (int k = 0; k < width; ++k) {
        const bool maximum = k == 8 || k == 9 || k == 16 || k == 23;
        double r = maximum ? warp_result<true>(row.v[k]) : warp_result<false>(row.v[k]);
        if (!lane) {
            if (final) {
                const bool sum = k == 21 || k == 22 || k == 26 || k == 27;
                output[y].v[k] = maximum || sum ? r : r / area;
            } else {
                parts[warp].v[k] = r;
            }
        }
    }
}
} // namespace channel
