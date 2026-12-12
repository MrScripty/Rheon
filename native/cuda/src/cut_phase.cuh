// Scalar donor transport. Both cells read the same phase and mixture mass
// flux. The sparse region supplies integrated donor traces and endpoints.
// A block records the worst continuity violation and its matching bound.
#pragma once
namespace cut::phase {
struct Parameters {
    double full, dt, liquid, gas, gamma64, gamma128;
    int steps;
    double reservoir[6];

    __device__ double rho(double fraction) const {
        return fraction * liquid + (1.0 - fraction) * gas;
    }
};

struct Data {
    double *volume_scale, *old_defect, *trace, *out;
    double *q[3], *h[3], *j[3];
};

// The donor tail can legitimately reach gradual underflow. Retain those
// binary64 values only in the scalar arithmetic. Volume rates, mixture mass,
// Courant numbers and their continuity checks keep their normal-or-zero gate.
__device__ double scalar(double value) {
    return isfinite(value) ? value : CUDART_NAN;
}

__device__ double donor(Shape s, Parameters c, Data f, int d, Coord p, double q) {
    if (q > 0.0) {
        if (!s.wraps(d) && p.v[d] == 0) return c.reservoir[2 * d];
        p = s.previous(p, d);
    } else if (p.v[d] == s.n[d]) {
        if (!s.wraps(d)) return c.reservoir[2 * d + 1];
        p.v[d] = 0;
    }
    return f.trace[s.cell(p)];
}

__global__ void flux(Shape s, Parameters c, Data f, int d) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= s.faces(d)) return;
    double q = f.q[d][i];
    if (q == 0.0) {
        f.h[d][i] = f.j[d][i] = 0.0;
        return;
    }
    Coord p = s.face_coord(d, i);
    double h = scalar(q * donor(s, c, f, d, p, q));
    double mass = checked(mul(c.gas, q) + scalar((c.liquid - c.gas) * h));
    f.h[d][i] = h;
    // Force the cell audit to reject a lost mass transfer or reversed sign.
    f.j[d][i] = mass != 0.0 && ((mass > 0.0) == (q > 0.0)) ? mass : CUDART_NAN;
}

__device__ momentum::Audit cell(Shape s, Parameters c, Data f, int i) {
    double volume = f.volume_scale[i];
    if (volume == 0.0) {
        f.out[i] = f.old_defect[i] = f.volume_scale[i] = 0.0;
        return {};
    }
    Coord p{{i % s.n[0], (i / s.n[0]) % s.n[1], i / (s.n[0] * s.n[1])}};
    const bool local = c.steps > 1 && volume < 0.5 * c.full;
    double before = f.old_defect[i], trace = f.trace[i];
    double delta = 0, scale = before, incoming = 0, outgoing = 0;
    double residual = 0, qscale = 0, net = 0, jscale = 0;
    for (int d = 0; d < 3; ++d) {
        Coord hi = p;
        ++hi.v[d];
        int a = s.face(d, p), b = s.face(d, hi);
        double qa = f.q[d][a], qb = f.q[d][b], ja = f.j[d][a], jb = f.j[d][b];
        residual = checked(residual + checked(qb - qa));
        qscale = checked(qscale + fabs(qa) + fabs(qb));
        net = checked(net + checked(jb - ja));
        jscale = checked(jscale + fabs(ja) + fabs(jb));
        for (int side = 0; side < 2; ++side) {
            double q = side ? qb : qa;
            double num = divide(mul(c.dt, fabs(q)), volume);
            if (side ? q < 0.0 : q > 0.0) {
                incoming = checked(incoming + num);
                double from = donor(s, c, f, d, side ? hi : p, q);
                delta = scalar(delta + scalar(num * scalar(from - trace)));
                double magnitude = fabs(from) + fabs(trace);
                scale = scalar(scale + num * magnitude);
                if (scale != 0.0 || (num > 0.0 && magnitude > 0.0))
                    scale = scalar(nextafter(scale, CUDART_INF));
            } else {
                outgoing = checked(outgoing + num);
            }
        }
    }
    double integrated = scalar(before + delta);
    double after = local ? f.out[i] : integrated;
    f.out[i] = after;
    f.volume_scale[i] = scale;
    double old = mul(volume, c.rho(before)), next = mul(volume, c.rho(after));
    double defect = checked(checked(next - old) + mul(c.dt, net));
    f.old_defect[i] = defect;
    double expected = mul(mul(c.dt, c.rho(trace)), residual);
    double bound = up(mul(c.gamma128, old + next + c.dt * jscale + c.dt * c.rho(before) * qscale));
    double number = fmax(incoming, outgoing) / (local ? c.steps : 1);
    if (!valid(incoming) || !valid(outgoing) || !isfinite(integrated) || !valid(defect) ||
        !valid(expected) || !valid(bound) || !isfinite(scale))
        number = CUDART_NAN;
    momentum::Audit result{number, fabs(defect), fabs(defect - expected), bound};
    if (local) {
        double budget = c.gamma64 * scale;
        // Add an absolute one-ulp allowance per scalar operation when
        // the usual relative bound itself reaches the subnormal range.
        if (budget < DBL_MIN) budget += 64.0 * 0x1p-1074;
        budget = nextafter(budget, CUDART_INF);
        if (!isfinite(budget)) result.courant = CUDART_NAN;
        result.merge({0, 0, fabs(after - integrated), budget});
    }
    return result;
}

__global__ void advance(Shape s, Parameters c, Data f, Totals* sums) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    momentum::Audit value{};
    if (i < s.cells) value = cell(s, c, f, i);
    auto result = momentum::reduce(value);
    if (threadIdx.x == 0) sums[blockIdx.x] = result.store();
}

int run(Owner& owner, int periodic, int steps, const double* params, const double* reservoir,
        const double* const* cells, const double* const* q, double* const* h, double* const* j,
        double* const* outputs, double* audit) {
    Parameters c{params[0], params[1], params[2], params[3], params[4], params[5], steps, {}};
    for (int i = 0; i < 6; ++i)
        c.reservoir[i] = reservoir[i];
    Shape s = owner.shape;
    s.periodic = periodic;
    Fields& a = owner.fields;
    Data f{a.mu, a.bound[0], a.bound[1], a.bound[2], {}, {}, {}};
    auto stream = owner.stream;
    size_t bytes = s.cells * sizeof(double);
    // The old fraction and volume buffers become the defect and scale
    // outputs once a cell has consumed its own initial data. Only the
    // immutable trace array is indexed by neighbouring cells.
    int code = cudaMemcpyAsync(f.volume_scale, cells[0], bytes, cudaMemcpyHostToDevice, stream);
    if (!code)
        code = cudaMemcpyAsync(f.old_defect, cells[1], bytes, cudaMemcpyHostToDevice, stream);
    if (!code) code = cudaMemcpyAsync(f.trace, cells[2], bytes, cudaMemcpyHostToDevice, stream);
    if (!code && steps > 1)
        code = cudaMemcpyAsync(f.out, outputs[0], bytes, cudaMemcpyHostToDevice, stream);
    for (int d = 0; !code && d < 3; ++d) {
        f.q[d] = a.u[d];
        f.h[d] = a.mass[d];
        f.j[d] = a.ku[d];
        code = cudaMemcpyAsync(f.q[d], q[d], s.faces(d) * sizeof(double), cudaMemcpyHostToDevice,
                               stream);
    }
    for (int d = 0; !code && d < 3; ++d) {
        flux<<<blocks(s.faces(d)), block_size, 0, stream>>>(s, c, f, d);
        code = cudaGetLastError();
    }
    int count = blocks(s.cells);
    if (!code) {
        advance<<<count, block_size, 0, stream>>>(s, c, f, a.sums);
        code = cudaGetLastError();
    }
    if (!code) {
        momentum::finish<<<1, block_size, 0, stream>>>(a.sums, count);
        code = cudaGetLastError();
    }
    if (!code)
        code = cudaMemcpyAsync(audit, a.sums, sizeof(Totals), cudaMemcpyDeviceToHost, stream);
    double* result[] = {f.out, f.old_defect, f.volume_scale};
    for (int d = 0; !code && d < 3; ++d) {
        size_t face_bytes = s.faces(d) * sizeof(double);
        code = cudaMemcpyAsync(outputs[d], result[d], bytes, cudaMemcpyDeviceToHost, stream);
        if (!code) code = cudaMemcpyAsync(j[d], f.j[d], face_bytes, cudaMemcpyDeviceToHost, stream);
        if (!code && h)
            code = cudaMemcpyAsync(h[d], f.h[d], face_bytes, cudaMemcpyDeviceToHost, stream);
    }
    int done = cudaStreamSynchronize(stream);
    return code ? code : done;
}
} // namespace cut::phase

extern "C" int rheon_cut_phase(cut::Owner* owner, int periodic, int steps, const double* params,
                               const double* reservoir, const double* const* cells,
                               const double* const* q, double* const* h, double* const* j,
                               double* const* outputs, double* audit) {
    DeviceScope scope(0);
    if (scope.status) return scope.status;
    return cut::phase::run(*owner, periodic, steps, params, reservoir, cells, q, h, j, outputs,
                           audit);
}
