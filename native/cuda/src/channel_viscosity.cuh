// Unit-density channel, periodic in X and Z. The two fixed Y-normal faces
// share one zero in the packed MAC field. Tangential wall samples do not wrap.
#pragma once
#include "channel_common.cuh"
#include <cfloat>
#include <cmath>

namespace channel {
namespace viscous {

__device__ double average(const double* u, int i, int step) {
    return 0.5 * u[i] + 0.5 * u[i + step];
}

// Nicoud & Ducros, eqs. 10 and 13. Normalize before forming the matrix
// square and restore the scale in the square root of the viscosity.
__device__ double wale(Grid g, int i, const double* u, double length) {
    Neighbours p(g, i);
    double h[3] = {g.dx, g.dy, g.dz};
    double grad[3][3], square[3][3], scale = 0.0;
#pragma unroll
    for (int a = 0; a < 3; ++a) {
        const double* v = u + a * g.n;
        int step = p.high[a];
#pragma unroll
        for (int b = 0; b < 3; ++b) {
            if (a == b) {
                grad[a][b] = (v[i + step] - v[i]) / h[a];
            } else {
                double lo = b == 1 && p.bottom ? -average(v, i, step)
                                               : average(v, i + p.low[b], step);
                double hi = b == 1 && p.top ? -average(v, i, step)
                                            : average(v, i + p.high[b], step);
                grad[a][b] = (hi - lo) / (2.0 * h[b]);
            }
            if (!isfinite(grad[a][b])) return CUDART_NAN;
            scale = fmax(scale, fabs(grad[a][b]));
        }
    }
    if (scale == 0.0) return 0.0;
#pragma unroll
    for (int a = 0; a < 3; ++a) {
#pragma unroll
        for (int b = 0; b < 3; ++b) grad[a][b] /= scale;
    }
#pragma unroll
    for (int a = 0; a < 3; ++a) {
#pragma unroll
        for (int b = 0; b < 3; ++b)
            square[a][b] = grad[a][0] * grad[0][b] + grad[a][1] * grad[1][b]
                         + grad[a][2] * grad[2][b];
    }
    double mean = (square[0][0] + square[1][1] + square[2][2]) / 3.0;
    double s2 = 0.0, d2 = 0.0;
#pragma unroll
    for (int a = 0; a < 3; ++a) {
#pragma unroll
        for (int b = 0; b < 3; ++b) {
            double s = 0.5 * (grad[a][b] + grad[b][a]);
            double d = 0.5 * (square[a][b] + square[b][a]) - (a == b ? mean : 0.0);
            s2 += s * s;
            d2 += d * d;
        }
    }
    double norm = sqrt(d2);
    if (d2 < DBL_MIN) {
        norm = 0.0;
#pragma unroll
        for (int a = 0; a < 3; ++a) {
#pragma unroll
            for (int b = 0; b < 3; ++b) {
                double d = 0.5 * (square[a][b] + square[b][a]) - (a == b ? mean : 0.0);
                if (d != 0.0) norm = hypot(norm, d);
            }
        }
    }
    if (norm == 0.0) return 0.0;
    double denominator = s2 * s2 * sqrt(s2) + d2 * sqrt(norm);
    double root = length * (sqrt(scale) * norm) * sqrt(norm / denominator);
    return root * root;
}

__global__ void prepare(Grid g, const double* u, double* mu, double* eddy,
                        double nu, double length) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= g.n) return;
    double model = length == 0.0 ? 0.0 : wale(g, i, u, length);
    eddy[i] = model;
    mu[i] = nu + model;
}

// Factors of |c|/sqrt(mass) for the absolute row-sum stability bound.
// The mass is the cell volume for every free face. Fixed faces contribute
// to neither the sum of factors nor the maximum over velocity rows.
struct Coefficients {
    double volume, inv[3], alpha[3], wall, wall_alpha;
    Coefficients(Grid g, double nu)
        : volume(g.dx * g.dy * g.dz), inv{1.0 / g.dx, 1.0 / g.dy, 1.0 / g.dz},
          wall(nu * ((volume / g.dy) / g.dy)) {
        double root = std::nextafter(std::sqrt(volume), 0.0);
        for (int a = 0; a < 3; ++a) alpha[a] = std::nextafter(inv[a] / root, INFINITY);
        wall_alpha = std::nextafter(1.0 / root, INFINITY);
    }
};

__device__ double up(double v) {
    // Every factor in the bound is nonnegative. Advancing one binary64
    // encoding is nextafter(v, +inf) for positive finite v. Preserve zero
    // and leave a failed bound nonfinite for the host to reject.
    return __longlong_as_double(__double_as_longlong(v) + (v > 0.0));
}

struct Strain {
    double weight, rate;
    __device__ double power() const { return weight * (rate * rate); }
};

struct Force {
    double ku, bound;

    __device__ void add(Strain row, double c, double alpha, double sum) {
        if (row.weight == 0.0) return;
        ku += (row.weight * c) * row.rate;
        bound = up(bound + up(up(row.weight * alpha) * sum));
    }

    // Accumulate in increasing strain index even at a periodic seam.
    __device__ void pair(Strain positive, Strain negative, bool reversed,
                         double c, double alpha, double pos_sum, double neg_sum) {
        if (reversed) add(negative, -c, alpha, neg_sum);
        add(positive, c, alpha, pos_sum);
        if (!reversed) add(negative, -c, alpha, neg_sum);
    }
};

struct Shear {
    double mu, rate;
    __device__ Strain row(double volume) const { return {mu * volume, rate}; }
};

// Edge i touches the four cells i, i-a, i-b and i-a-b. The two signed
// offsets refer to the previous cell along each axis, including seams.
__device__ Shear edge(const double* mu, const double* u, const double* v,
                      int i, int da, int db, double ca, double cb) {
    double m0 = mu[i], m1 = mu[i + da], m2 = mu[i + db], m3 = mu[i + da + db];
    double m = fmin(fmin(m0, m1), fmin(m2, m3));
    double harmonic = m == 0.0 ? 0.0 : m * (4.0 / (m / m0 + m / m1 + m / m2 + m / m3));
    double rate = -ca * u[i + db] + ca * u[i] - cb * v[i + da] + cb * v[i];
    return {harmonic, rate};
}

template<int A, int B>
__device__ Shear shear_pair(Grid g, const Neighbours& p, int i, const Coefficients& c,
                            const double* u, const double* mu, Force& a, Force& b,
                            double& power) {
    const double *va = u + A * g.n, *vb = u + B * g.n;
    double ca = c.inv[B], cb = c.inv[A], aa = c.alpha[B], ab = c.alpha[A];
    double sum = up(up(up(up(aa) + aa) + ab) + ab);
    Shear here{};
    if ((A != 1 && B != 1) || !p.bottom)
        here = edge(mu, va, vb, i, p.low[A], p.low[B], ca, cb);
    Strain center = here.row(c.volume);
    power += center.power();
    // Each edge owns its dissipation once. Gather the two neighbouring
    // edges for the transpose without scatter writes to another thread.
    if (A != 1 || !p.bottom) {
        Strain high{};
        int step = p.high[B];
        if (B != 1 || !p.top)
            high = edge(mu, va, vb, i + step, p.low[A], -step, ca, cb).row(c.volume);
        a.pair(center, high, step < 0, ca, aa, sum, sum);
    }
    if (B != 1 || !p.bottom) {
        Strain high{};
        int step = p.high[A];
        if (A != 1 || !p.top)
            high = edge(mu, va, vb, i + step, -step, p.low[B], ca, cb).row(c.volume);
        b.pair(center, high, step < 0, cb, ab, sum, sum);
    }
    return here;
}

__global__ void advance(Grid g, Coefficients c, const double* u, const double* mu,
                        double* after, double* stats, double nu, double dt) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= g.n) return;
    size_t n = g.n;
    Neighbours p(g, i);
    Force force[3]{};
    double power = 0.0;
#pragma unroll
    for (int a = 0; a < 3; ++a) {
        const double* v = u + a * n;
        int prev = i + p.low[a];
        double h = c.inv[a], alpha = c.alpha[a];
        Strain here{2.0 * (mu[i] * c.volume), -h * v[i] + h * v[i + p.high[a]]};
        power += here.power();
        if (a == 1 && p.bottom) continue;
        Strain low{2.0 * (mu[prev] * c.volume), -h * v[prev] + h * v[i]};
        double single = up(alpha), both = up(single + alpha);
        bool next_to_bottom = a == 1 && (prev / g.nx) % g.ny == 0;
        force[a].pair(low, here, prev > i, h, alpha,
                      next_to_bottom ? single : both, a == 1 && p.top ? single : both);
    }
    Shear xy = shear_pair<0, 1>(g, p, i, c, u, mu, force[0], force[1], power);
    shear_pair<0, 2>(g, p, i, c, u, mu, force[0], force[2], power);
    shear_pair<1, 2>(g, p, i, c, u, mu, force[1], force[2], power);

    // Two half-panels support each tangential face. The stationary wall
    // uses only molecular viscosity even when WALE is active in this cell.
    int panels = 2 * (int(p.bottom) + int(p.top));
    for (int panel = 0; panel < panels; ++panel) {
#pragma unroll
        for (int a = 0; a < 3; a += 2) {
            Strain wall{c.wall, u[a * n + i]};
            power += wall.power();
            force[a].add(wall, 1.0, c.wall_alpha, up(c.wall_alpha));
        }
    }
    double correction = 0.0, work = 0.0, bound = 0.0;
#pragma unroll
    for (int a = 0; a < 3; ++a) {
        size_t face = a * n + i;
        double impulse = dt * force[a].ku;
        double delta = fabs(impulse) < DBL_MIN && c.volume < 1.0
                     ? -dt * (force[a].ku / c.volume) : -impulse / c.volume;
        after[face] = a == 1 && p.bottom ? 0.0 : u[face] + delta;
        correction += 0.5 * (delta * delta);
        work += u[face] * force[a].ku;
        bound = isfinite(force[a].bound) ? fmax(bound, force[a].bound) : CUDART_INF;
    }
    double drag = 2.0 * nu * u[i] / g.dy;
    stats[i] = bound;
    // Plane 1 was written before the stencil gather by prepare().
    stats[2 * n + i] = power / c.volume;
    stats[3 * n + i] = correction;
    stats[4 * n + i] = work / c.volume;
    stats[5 * n + i] = p.bottom ? drag : nu * xy.rate;
    stats[6 * n + i] = p.bottom ? 0.0 : (xy.mu - nu) * xy.rate;
    stats[7 * n + i] = p.top ? drag : 0.0;
    stats[8 * n + i] = 0.0;
    stats[9 * n + i] = 0.0;
}
} // namespace viscous

inline int diffuse(Grid g, cudaStream_t stream, const double* advected, double* after,
                   double* mu, double* stats, double nu, double cw, double dt) {
    constexpr int threads = 128;
    int blocks = 1 + (g.n - 1) / threads;
    viscous::Coefficients c(g, nu);
    double length = cw * std::cbrt(c.volume);
    viscous::prepare<<<blocks, threads, 0, stream>>>(g, advected, mu, stats + g.n, nu, length);
    cudaError_t status = cudaGetLastError();
    if (status != cudaSuccess) return status;
    viscous::advance<<<blocks, threads, 0, stream>>>(g, c, advected, mu, after, stats, nu, dt);
    return cudaGetLastError();
}
} // namespace channel
