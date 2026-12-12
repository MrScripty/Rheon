// The ordinary interior part of donor and centered transport, using the cut strain
// allocation before viscosity runs. Rust retains boundaries and cut faces.
#pragma once
namespace cut {
namespace momentum {
struct Parameters {
    double full, dt, liquid, gas, gamma;
    double area[3]; // all zero for ordinary stages
    int stage; // zero for donor, 1..3 for centered SSPRK3
};
struct Input {
    double *geometry, *before, *after, *defect;
    double *donor[3], *flux[3], *out[3];
};

struct Audit {
    double courant, continuity, error, budget;

    __device__ void merge(Audit other) {
        if (!valid(other.courant))
            courant = CUDART_NAN;
        else if (other.courant > courant)
            courant = other.courant;
        continuity = fmax(continuity, other.continuity);
        if (other.error - other.budget > error - budget) {
            error = other.error;
            budget = other.budget;
        }
    }
    __device__ Totals store() const { return {courant, continuity, error, budget}; }
};

__device__ double mass(Parameters params, double f) {
    return mul(params.full, f * params.liquid + (1.0 - f) * params.gas);
}

__device__ double transfer(double rate, double speed) {
    double value = rate * speed;
    return fabs(value) < DBL_MIN ? 0.0 : checked(value);
}

__device__ double dual_mass(Parameters params, double* fraction, int i, int j) {
    return checked(0.5 * mass(params, fraction[i]) + 0.5 * mass(params, fraction[j]));
}

// Centered speeds require the two endpoint masses at the neighboring
// velocity. Exclude the second low layer on the component axis so neither
// half-cell ever touches an exterior face. The host checks the same halo.
// A full cell carries its previous pressure in place of the volume
// during incremental stages. A non-full cell then carries a NaN marker.
__device__ bool full_cell(Parameters params, Input f, int i) {
    return params.area[0] > 0 ? isfinite(f.geometry[i]) : f.geometry[i] == params.full;
}

__device__ bool full_stencil(Shape s, Input f, Parameters params, Coord p, int a, int i, int j) {
    if (p.v[a] < 2) return false;
    int stride = 1;
    for (int b = 0; b < 3; ++b) {
        if (!full_cell(params, f, i-stride) || !full_cell(params, f, i+stride) ||
            !full_cell(params, f, j-stride) || !full_cell(params, f, j+stride)) return false;
        stride *= s.n[b];
    }
    return true;
}

__device__ Audit face(Shape s, Input f, Parameters params, Coord p, int a) {
    Coord lo = p;
    --lo.v[a];
    int i = s.cell(lo), j = s.cell(p);
    int index = s.face(a, p);
    if (!full_cell(params, f, i) || !full_cell(params, f, j) ||
        (params.stage && !full_stencil(s, f, params, p, a, i, j))) {
        f.out[a][index] = CUDART_NAN;
        return {};
    }
    double old = dual_mass(params, f.before, i, j);
    double next = dual_mass(params, f.after, i, j);
    double transport = 0, net = 0, scale = 0, outgoing = 0;
    // The lower and upper dual faces use the identical ordered pair of
    // primal fluxes as the neighbouring control volume on their other side.
    for (int b = 0; b < 3; ++b) {
        for (int side = 0; side < 2; ++side) {
            Coord first = lo, second = p;
            first.v[b] += side;
            second.v[b] += side;
            double q =
                checked(0.5 * f.flux[b][s.face(b, first)] + 0.5 * f.flux[b][s.face(b, second)]);
            double signed_q = side ? q : -q;
            net = checked(net + signed_q);
            outgoing = checked(outgoing + fmax(0.0, signed_q));
            scale = checked(scale + fabs(q));
            if (q == 0) continue;
            Coord neighbor = p;
            neighbor.v[b] += side ? 1 : -1;
            double speed = f.donor[a][signed_q < 0 ? s.face(a, neighbor) : index];
            if (params.stage) {
                Coord other_lo = neighbor;
                --other_lo.v[a];
                int k = s.cell(other_lo), l = s.cell(neighbor);
                double before = dual_mass(params, f.before, k, l);
                double after = dual_mass(params, f.after, k, l);
                if (!valid(before) || !valid(after)) return {CUDART_NAN, 0, 0, 0};
                double minimum = fmin(fmin(old, next), fmin(before, after));
                double maximum = fmax(fmax(old, next), fmax(before, after));
                double blend = 0.5 * divide(minimum, maximum);
                double down = f.donor[a][signed_q < 0 ? index : s.face(a, neighbor)];
                speed = checked((1.0 - blend) * speed + blend * down);
            }
            transport = checked(transport + transfer(signed_q, speed));
        }
    }
    double half = 0.5 * old + 0.5 * next;
    double current = params.stage == 3 ? half : (params.stage == 2 ? next : old);
    double number = divide(mul(params.dt, outgoing), current);
    double defect = checked(checked(next - old) + mul(params.dt, net));
    double expected = 0.5 * f.defect[i] + 0.5 * f.defect[j];
    double bound = up(mul(params.gamma, old + next + params.dt * scale));
    if (params.area[a] > 0) {
        double jump = checked(f.geometry[j] - f.geometry[i]);
        transport = checked(transport + mul(params.area[a], jump));
    }
    double value = checked(mul(current, f.donor[a][index]) - transfer(params.dt, transport));
    // Original velocity is local to this thread. All neighbor reads use
    // the distinct stage input. No extra face allocation is necessary.
    if (params.stage >= 2) {
        double original = mul(old, f.out[a][index]);
        value = params.stage == 2 ? checked(0.75 * original + 0.25 * value)
                                  : checked(original / 3.0 + (2.0 / 3.0) * value);
    }
    f.out[a][index] = divide(value, params.stage == 2 ? half : next);
    if (!valid(defect) || !valid(bound) || !valid(f.out[a][index])) number = CUDART_NAN;
    return {number, fabs(defect), fabs(defect - expected), bound};
}

__device__ Audit reduce(Audit value) {
    __shared__ Audit temp[block_size];
    int k = threadIdx.x;
    temp[k] = value;
    __syncthreads();
    for (int stride = block_size / 2; stride > 0; stride /= 2) {
        if (k < stride) temp[k].merge(temp[k + stride]);
        __syncthreads();
    }
    return temp[0];
}

__global__ void advance(Shape s, Input f, Parameters params, Totals* sums) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    Audit t{};
    if (i < s.cells) {
        Coord p{{i % s.n[0], (i / s.n[0]) % s.n[1], i / (s.n[0] * s.n[1])}};
        bool inside = true;
        for (int d = 0; d < 3; ++d)
            inside &= p.v[d] > 0 && p.v[d] + 1 < s.n[d];
        for (int d = 0; d < 3; ++d) {
            if (inside) t.merge(face(s, f, params, p, d));
            else f.out[d][s.face(d, p)] = CUDART_NAN;
            if (p.v[d] == 0) {
                Coord high = p;
                high.v[d] = s.n[d];
                f.out[d][s.face(d, high)] = CUDART_NAN;
            }
        }
    }
    Audit result = reduce(t);
    if (threadIdx.x == 0) sums[blockIdx.x] = result.store();
}

__global__ void finish(Totals* sums, int count) {
    Audit t{};
    for (int i = threadIdx.x; i < count; i += block_size) {
        Totals a = sums[i];
        t.merge({a.dissipated, a.scale, a.prescribed, a.tiny});
    }
    Audit result = reduce(t);
    if (threadIdx.x == 0) sums[0] = result.store();
}

int run(Owner& owner, int stage, const double* const* original, const double* parameters, const double* const* cells,
        const double* const* donors, const double* const* flux, double* const* out, double* audit) {
    Parameters params{parameters[0], parameters[1], parameters[2], parameters[3], parameters[4],
                      {parameters[5], parameters[6], parameters[7]}, stage};
    Shape s = owner.shape;
    s.periodic = 0; // MAC seam storage is distinct. Rust owns seam copies.
    Fields& fields = owner.fields;
    cudaStream_t stream = owner.stream;
    Input input{fields.mu, fields.mass[0], fields.mass[1], fields.mass[2], {}, {}, {}};
    int code = cudaMemcpyAsync(fields.mu, cells[0], s.cells * sizeof(double),
                               cudaMemcpyHostToDevice, stream);
    for (int d = 0; !code && d < 3; ++d) {
        input.donor[d] = fields.u[d];
        input.flux[d] = fields.ku[d];
        input.out[d] = fields.bound[d];
        size_t bytes = s.faces(d) * sizeof(double);
        code = cudaMemcpyAsync(fields.mass[d], cells[d + 1], s.cells * sizeof(double),
                               cudaMemcpyHostToDevice, stream);
        if (!code)
            code =
                cudaMemcpyAsync(input.donor[d], donors[d], bytes, cudaMemcpyHostToDevice, stream);
        if (!code)
            code = cudaMemcpyAsync(input.flux[d], flux[d], bytes, cudaMemcpyHostToDevice, stream);
        if (!code && stage >= 2)
            code = cudaMemcpyAsync(input.out[d], original[d], bytes, cudaMemcpyHostToDevice, stream);
    }
    int count = blocks(s.cells);
    if (!code) {
        advance<<<count, block_size, 0, stream>>>(s, input, params, fields.sums);
        code = cudaGetLastError();
    }
    if (!code) {
        finish<<<1, block_size, 0, stream>>>(fields.sums, count);
        code = cudaGetLastError();
    }
    if (!code)
        code = cudaMemcpyAsync(audit, fields.sums, sizeof(Totals), cudaMemcpyDeviceToHost, stream);
    for (int d = 0; !code && d < 3; ++d)
        code = cudaMemcpyAsync(out[d], input.out[d], s.faces(d) * sizeof(double),
                               cudaMemcpyDeviceToHost, stream);
    int done = cudaStreamSynchronize(stream);
    return code ? code : done;
}
} // namespace momentum
} // namespace cut

extern "C" int rheon_cut_momentum(cut::Owner* owner, int stage, const double* const* original,
                                  const double* parameters,
                                  const double* const* cells, const double* const* donors,
                                  const double* const* flux, double* const* out, double* audit) {
    DeviceScope scope(0);
    if (scope.status) return scope.status;
    return cut::momentum::run(*owner, stage, original, parameters, cells, donors, flux, out, audit);
}
