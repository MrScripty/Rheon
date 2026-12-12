// Build the full symmetric pressure graph directly in the PCG allocation.
// All copies and kernels for this pass use the PCG stream. The Rust token
// excludes any other use of either owner until the candidate is downloaded.
#pragma once
namespace cut::projection {
struct Controls {
    double dt, liquid, gas, full;
    double pressure[6]; // NaN on sides without a prescribed pressure.
    __device__ double rho(double f) const { return f * liquid + (1.0 - f) * gas; }
};

struct Data {
    double* fraction;
    double *predictor[3], *area[3], *density[3], *weight[3];
};

Data storage(Fields f) {
    Data fields{f.mu, {}, {}, {}, {}};
    for (int d = 0; d < 3; ++d) {
        fields.predictor[d] = f.u[d];
        fields.area[d] = f.bound[d];
        fields.density[d] = f.mass[d];
        fields.weight[d] = f.ku[d];
    }
    return fields;
}

__global__ void faces(Shape s, Controls c, Data f, int d) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= s.faces(d)) return;
    Coord hi = s.face_coord(d, i);
    Coord lo = hi;
    if (hi.v[d] == s.n[d]) hi.v[d] = s.wraps(d) ? 0 : s.n[d] - 1;
    if (lo.v[d] > 0 || s.wraps(d)) lo = s.previous(lo, d);
    double rho = 0.5 * c.rho(f.fraction[s.cell(lo)]) + 0.5 * c.rho(f.fraction[s.cell(hi)]);
    double area = f.area[d][i];
    double weight = area / (rho * s.h[d]);
    if (!valid(rho) || !valid(mul(rho, c.full)) || !(rho > 0) ||
        (area > 0 && (!(weight > 0) || !valid(weight))))
        rho = CUDART_NAN;
    f.density[d][i] = rho;
    f.weight[d][i] = weight;
}

__global__ void rows(Shape s, Controls c, Data f, mg::Level a, const double* volume) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= s.cells) return;
    Coord p{{i % s.n[0], (i / s.n[0]) % s.n[1], i / (s.n[0] * s.n[1])}};
    double net = 0, diagonal = 0, boundary = 0;
    for (int d = 0; d < 3; ++d) {
        Coord hi = p;
        ++hi.v[d];
        int low = s.face(d, p), high = s.face(d, hi);
        net += f.area[d][high] * f.predictor[d][high] - f.area[d][low] * f.predictor[d][low];
        bool inside = p.v[d] > 0 || s.wraps(d);
        a.edge(d, i) = inside ? f.weight[d][low] : 0.0;
        if (inside)
            diagonal += f.weight[d][low];
        else if (isfinite(c.pressure[2 * d]))
            diagonal += 2.0 * f.weight[d][low];
        if (hi.v[d] < s.n[d] || s.wraps(d))
            diagonal += f.weight[d][high];
        else if (isfinite(c.pressure[2 * d + 1]))
            diagonal += 2.0 * f.weight[d][high];
    }
    double rhs = -net / c.dt;
    // Retain the host's x,y,z reduction order on edges and corners.
    for (int d = 0; d < 3; ++d) {
        for (int side = 0; side < 2; ++side) {
            double prescribed = c.pressure[2 * d + side];
            if (p.v[d] != side * (s.n[d] - 1) || !isfinite(prescribed)) continue;
            Coord face = p;
            face.v[d] += side;
            double w = 2.0 * f.weight[d][s.face(d, face)];
            boundary += w;
            rhs += w * prescribed;
        }
    }
    if (volume[i] == 0.0) diagonal = boundary = 1.0;
    a.boundary(i) = boundary;
    a.stencil[i] = diagonal;
    // Host RHS validation also rejects invalid device-only coefficients.
    a.rhs[i] = (diagonal > 0 && isfinite(diagonal) && boundary >= 0 && isfinite(boundary))
                   ? rhs
                   : CUDART_NAN;
}

__global__ void correct(Shape s, Controls c, Data f, int d, const double* pressure) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= s.faces(d)) return;
    Coord hi = s.face_coord(d, i);
    double u = f.predictor[d][i], rho = f.density[d][i];
    bool wall = hi.v[d] == 0 || hi.v[d] == s.n[d];
    if (wall && !s.wraps(d)) {
        int side = hi.v[d] != 0;
        double prescribed = c.pressure[2 * d + side];
        if (isfinite(prescribed)) {
            hi.v[d] -= side;
            double p = pressure[s.cell(hi)];
            double delta = side ? prescribed - p : p - prescribed;
            u -= c.dt * (delta / (rho * (0.5 * s.h[d])));
        }
    } else if (f.area[d][i] > 0.0) {
        if (hi.v[d] == s.n[d]) hi.v[d] = 0;
        Coord lo = s.previous(hi, d);
        u -= c.dt * ((pressure[s.cell(hi)] - pressure[s.cell(lo)]) / (rho * s.h[d]));
    }
    // Both copies of a periodic seam read the same original input.
    f.weight[d][i] = u;
}
} // namespace cut::projection

extern "C" int rheon_prepare_cut_projection(Pcg* pcg, cut::Owner* owner, int periodic,
                                            const double* cfg, const double* prescribed,
                                            const double* volumes, const double* fractions,
                                            const double* const* velocity,
                                            const double* const* areas, double* const* density,
                                            double* rhs) {
    using namespace cut::projection;
    DeviceScope scope(pcg->device);
    if (scope.status) return scope.status;
    cut::Shape s = owner->shape;
    if (pcg->nx != s.n[0] || pcg->ny != s.n[1] || pcg->count != s.cells || !pcg->hierarchy.storage)
        return -4;
    s.periodic = periodic;
    Controls c{cfg[3], cfg[4], cfg[5], cfg[6], {}};
    for (int i = 0; i < 6; ++i)
        c.pressure[i] = prescribed[i];
    auto stream = pcg->stream;
    Data f = storage(owner->fields);
    int code =
        cudaMemcpyAsync(f.fraction, fractions, pcg->vector_size(), cudaMemcpyHostToDevice, stream);
    if (!code)
        code = cudaMemcpyAsync(pcg->product(), volumes, pcg->vector_size(), cudaMemcpyHostToDevice,
                               stream);
    for (int d = 0; !code && d < 3; ++d) {
        s.h[d] = cfg[d];
        size_t bytes = s.faces(d) * sizeof(double);
        code = cudaMemcpyAsync(f.predictor[d], velocity[d], bytes, cudaMemcpyHostToDevice, stream);
        if (!code)
            code = cudaMemcpyAsync(f.area[d], areas[d], bytes, cudaMemcpyHostToDevice, stream);
    }
    for (int d = 0; !code && d < 3; ++d) {
        faces<<<blocks(s.faces(d)), block_size, 0, stream>>>(s, c, f, d);
        code = cudaGetLastError();
    }
    if (!code) {
        rows<<<blocks(s.cells), block_size, 0, stream>>>(s, c, f, pcg->finest(), pcg->product());
        code = cudaGetLastError();
    }
    if (!code) code = cudaMemsetAsync(pcg->pressure(), 0, pcg->vector_size(), stream);
    if (!code)
        code = cudaMemcpyAsync(rhs, pcg->residual(), pcg->vector_size(), cudaMemcpyDeviceToHost,
                               stream);
    for (int d = 0; !code && d < 3; ++d)
        code = cudaMemcpyAsync(density[d], f.density[d], s.faces(d) * sizeof(double),
                               cudaMemcpyDeviceToHost, stream);
    return finish(*pcg, code);
}

extern "C" int rheon_begin_cut_projection(Pcg* pcg, int gauge) {
    DeviceScope scope(pcg->device);
    if (scope.status) return scope.status;
    if (gauge < -1 || gauge >= pcg->count || !pcg->hierarchy.storage) return -4;
    pcg->gauge = gauge;
    int code = 0;
    if (gauge >= 0) code = cudaMemsetAsync(pcg->residual() + gauge, 0, sizeof(double), pcg->stream);
    if (!code) code = pcg->hierarchy.prepare(pcg->stream);
    if (code) return finish(*pcg, code);
    return precondition(*pcg, true);
}

extern "C" int rheon_correct_cut_projection(Pcg* pcg, cut::Owner* owner, int periodic,
                                            const double* cfg, const double* prescribed,
                                            double* const* velocity) {
    using namespace cut::projection;
    DeviceScope scope(pcg->device);
    if (scope.status) return scope.status;
    cut::Shape s = owner->shape;
    if (pcg->nx != s.n[0] || pcg->ny != s.n[1] || pcg->count != s.cells) return -4;
    s.periodic = periodic;
    Controls c{cfg[3], cfg[4], cfg[5], cfg[6], {}};
    for (int i = 0; i < 6; ++i)
        c.pressure[i] = prescribed[i];
    for (int d = 0; d < 3; ++d)
        s.h[d] = cfg[d];
    auto stream = pcg->stream;
    Data f = storage(owner->fields);
    int code = 0;
    for (int d = 0; !code && d < 3; ++d) {
        correct<<<blocks(s.faces(d)), block_size, 0, stream>>>(s, c, f, d, pcg->pressure());
        code = cudaGetLastError();
    }
    for (int d = 0; !code && d < 3; ++d)
        code = cudaMemcpyAsync(velocity[d], f.weight[d], s.faces(d) * sizeof(double),
                               cudaMemcpyDeviceToHost, stream);
    return finish(*pcg, code);
}
