// Cut-cell bulk strain. Rust supplies the transported mass at each MAC
// degree of freedom and the integrated viscosity of each cell. Only the
// interior rank-one strains run here. The host adds both types of walls.
#pragma once
#include <cfloat>

namespace cut {
struct Coord {
    int v[3];
};

struct Shape {
    int n[3], cells, periodic;
    // The host adds the normal strains that a moving wall takes part in.
    int moving;
    double h[3];

    __host__ __device__ int faces(int d) const { return cells + cells / n[d]; }
    __host__ __device__ bool wraps(int d) const { return (periodic & (1 << d)) != 0; }

    __device__ Coord face_coord(int d, int i) const {
        int nx = n[0] + (d == 0), ny = n[1] + (d == 1);
        return {{i % nx, (i / nx) % ny, i / (nx * ny)}};
    }
    __device__ int cell(Coord p) const { return p.v[0] + n[0] * (p.v[1] + n[1] * p.v[2]); }
    __device__ int face(int d, Coord p) const {
        if (p.v[d] == n[d] && wraps(d)) p.v[d] = 0;
        return p.v[0] + (n[0] + (d == 0)) * (p.v[1] + (n[1] + (d == 1)) * p.v[2]);
    }
    __device__ Coord previous(Coord p, int d) const {
        if (--p.v[d] < 0) p.v[d] += n[d];
        return p;
    }
    // Adjacent stencils sharing a velocity must have different colors,
    // including the last-to-first edge of an odd periodic line.
    __device__ int color(Coord p, int d) const {
        if (wraps(d) && (n[d] & 1) && p.v[d] == n[d] - 1) return 2;
        return p.v[d] & 1;
    }
};

__device__ bool valid(double x) {
    return x == 0.0 || (isfinite(x) && fabs(x) >= DBL_MIN);
}
__device__ double checked(double x) {
    return valid(x) ? x : CUDART_NAN;
}
__device__ double up(double x) {
    return x == 0 ? 0.0 : checked(nextafter(checked(x), CUDART_INF));
}
__device__ double mul(double a, double b) {
    double v = a * b;
    return v == 0 && a != 0 && b != 0 ? CUDART_NAN : checked(v);
}
__device__ double divide(double a, double b) {
    double v = a / b;
    return v == 0 && a != 0 ? CUDART_NAN : checked(v);
}

struct Totals {
    double dissipated, scale, prescribed, tiny;

    __device__ double product(double a, double b) {
        double v = a * b;
        if (fabs(v) < DBL_MIN && a != 0 && b != 0) {
            tiny = up(tiny + DBL_MIN);
            return 0.0;
        }
        return checked(v);
    }
    __device__ double square(double w, double x, bool outward) {
        double sq = x * x;
        if (x != 0 && sq < DBL_MIN) {
            double scaled = product(w, x);
            return product(outward ? up(scaled) : scaled, x);
        }
        return product(w, outward ? up(sq) : checked(sq));
    }
    __device__ void add(Totals other) {
        dissipated = checked(dissipated + other.dissipated);
        scale = up(scale + other.scale);
        prescribed = checked(prescribed + other.prescribed);
        tiny = up(tiny + other.tiny);
    }
};
static_assert(sizeof(Totals) == 4 * sizeof(double));

struct Fields {
    double* mu;
    double *u[3], *mass[3], *ku[3], *bound[3];
    Totals* sums;
};

struct Dof {
    int axis, index;
    double c;
};

__device__ Totals strain(Fields f, Dof* terms, int count, double w) {
    Totals result{};
    if (w == 0.0) return result;
    double value = 0, absolute = 0, sum = 0, alpha[4]{};
    for (int k = 0; k < count; ++k) {
        Dof t = terms[k];
        double m = f.mass[t.axis][t.index], u = f.u[t.axis][t.index];
        if (m == 0 && u == 0) continue;
        double part = mul(t.c, u);
        value = checked(value + part);
        absolute = up(absolute + up(fabs(part)));
        if (m > 0) {
            alpha[k] = up(divide(fabs(t.c), nextafter(sqrt(m), 0.0)));
            sum = up(sum + alpha[k]);
        }
    }
    result.dissipated = result.square(w, value, false);
    result.scale = up(result.square(w, absolute, true));
    for (int k = 0; k < count; ++k) {
        Dof t = terms[k];
        double m = f.mass[t.axis][t.index];
        if (m == 0) {
            double u = f.u[t.axis][t.index];
            if (u != 0)
                result.prescribed =
                    checked(result.prescribed + result.product(u, mul(mul(w, t.c), value)));
            continue;
        }
        double& force = f.ku[t.axis][t.index];
        double& bound = f.bound[t.axis][t.index];
        force = checked(force + mul(mul(w, t.c), value));
        bound = up(bound + up(mul(up(mul(w, alpha[k])), sum)));
        if (!valid(force) || !valid(bound)) result.dissipated = CUDART_NAN;
    }
    return result;
}

__device__ Totals sample(Shape s, Fields f, Coord p, int a, int b) {
    const double mu = f.mu[s.cell(p)];
    if (mu == 0.0) return {};
    if (a == b) {
        Coord high = p;
        ++high.v[a];
        double c = divide(1.0, s.h[a]);
        Dof terms[2] = {{a, s.face(a, p), -c}, {a, s.face(a, high), c}};
        if (s.moving && (f.mass[a][terms[0].index] == 0 || f.mass[a][terms[1].index] == 0))
            return {};
        return strain(f, terms, 2, mul(2.0, mu));
    }
    if ((!s.wraps(a) && p.v[a] == 0) || (!s.wraps(b) && p.v[b] == 0)) return {};
    Coord pa = s.previous(p, a), pb = s.previous(p, b);
    double w[4] = {mu, f.mu[s.cell(pa)], f.mu[s.cell(pb)], f.mu[s.cell(s.previous(pa, b))]};
    double minimum = fmin(fmin(w[0], w[1]), fmin(w[2], w[3]));
    if (minimum == 0) return {};
    double ca = divide(1.0, s.h[b]), cb = divide(1.0, s.h[a]);
    Dof terms[4] = {{a, s.face(a, pb), -ca},
                    {a, s.face(a, p), ca},
                    {b, s.face(b, pa), -cb},
                    {b, s.face(b, p), cb}};
    double denom = 0;
    for (int k = 0; k < 4; ++k) {
        if (f.mass[terms[k].axis][terms[k].index] == 0) return {};
        denom = checked(denom + divide(minimum, w[k]));
    }
    return strain(f, terms, 4, mul(minimum, divide(4.0, denom)));
}

__device__ Totals reduce(Totals value) {
    __shared__ Totals temp[block_size];
    int k = threadIdx.x;
    temp[k] = value;
    __syncthreads();
    for (int stride = block_size / 2; stride > 0; stride /= 2) {
        if (k < stride) temp[k].add(temp[k + stride]);
        __syncthreads();
    }
    return temp[0];
}

__global__ void assemble(Shape s, Fields f, int a, int b, int color, int colors) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    Totals t{};
    if (i < s.cells) {
        Coord p{{i % s.n[0], (i / s.n[0]) % s.n[1], i / (s.n[0] * s.n[1])}};
        int c = s.color(p, a) + (a == b ? 0 : s.color(p, b));
        if (c % colors == color) t = sample(s, f, p, a, b);
    }
    Totals total = reduce(t);
    if (threadIdx.x == 0) f.sums[blockIdx.x].add(total);
}

__global__ void finish_totals(Totals* sums, int n) {
    Totals t{};
    for (int i = threadIdx.x; i < n; i += block_size)
        t.add(sums[i]);
    Totals total = reduce(t);
    if (threadIdx.x == 0) sums[0] = total;
}

struct Owner {
    Shape shape{};
    Fields fields{};
    double* data = nullptr;
    cudaStream_t stream = nullptr;
    ~Owner() {
        if (data) cudaFree(data);
        if (stream) cudaStreamDestroy(stream);
    }
    int create(int x, int y, int z, size_t bytes) {
        shape = {{x, y, z}, x * y * z, 0, 0, {}};
        size_t field_count = shape.cells;
        for (int d = 0; d < 3; ++d)
            field_count += size_t(4) * shape.faces(d);
        if (bytes != field_count * sizeof(double) + blocks(shape.cells) * sizeof(Totals)) return -4;
        int code = cudaStreamCreateWithFlags(&stream, cudaStreamNonBlocking);
        if (!code) code = cudaMalloc(&data, bytes);
        if (code) return code;
        fields.mu = data;
        double* next = data + shape.cells;
        for (int d = 0; d < 3; ++d) {
            const size_t n = shape.faces(d);
            fields.u[d] = next;
            fields.mass[d] = next + n;
            fields.ku[d] = next + 2 * n;
            fields.bound[d] = next + 3 * n;
            next += 4 * n;
        }
        fields.sums = reinterpret_cast<Totals*>(next);
        return 0;
    }
    int run(int periodic, int moving, const double* h, const double* const* u, double* const* ku,
            double* const* bounds, double* totals) {
        shape.periodic = periodic;
        shape.moving = moving;
        int nblocks = blocks(shape.cells);
        int code = cudaMemcpyAsync(fields.mu, ku[0], shape.cells * sizeof(double),
                                   cudaMemcpyHostToDevice, stream);
        for (int d = 0; !code && d < 3; ++d) {
            shape.h[d] = h[d];
            size_t bytes = shape.faces(d) * sizeof(double);
            code = cudaMemcpyAsync(fields.u[d], u[d], bytes, cudaMemcpyHostToDevice, stream);
            if (!code)
                code = cudaMemcpyAsync(fields.mass[d], bounds[d], bytes, cudaMemcpyHostToDevice,
                                       stream);
            if (!code) code = cudaMemsetAsync(fields.ku[d], 0, 2 * bytes, stream);
        }
        if (!code) code = cudaMemsetAsync(fields.sums, 0, nblocks * sizeof(Totals), stream);
        for (int a = 0; !code && a < 3; ++a) {
            for (int b = a; !code && b < 3; ++b) {
                int colors =
                    ((shape.wraps(a) && (shape.n[a] & 1)) || (shape.wraps(b) && (shape.n[b] & 1)))
                        ? 3
                        : 2;
                for (int c = 0; !code && c < colors; ++c) {
                    assemble<<<nblocks, block_size, 0, stream>>>(shape, fields, a, b, c, colors);
                    code = cudaGetLastError();
                }
            }
        }
        if (!code) {
            finish_totals<<<1, block_size, 0, stream>>>(fields.sums, nblocks);
            code = cudaGetLastError();
        }
        if (!code)
            code = cudaMemcpyAsync(totals, fields.sums, sizeof(Totals), cudaMemcpyDeviceToHost,
                                   stream);
        for (int d = 0; !code && d < 3; ++d) {
            size_t bytes = shape.faces(d) * sizeof(double);
            code = cudaMemcpyAsync(ku[d], fields.ku[d], bytes, cudaMemcpyDeviceToHost, stream);
            if (!code)
                code = cudaMemcpyAsync(bounds[d], fields.bound[d], bytes, cudaMemcpyDeviceToHost,
                                       stream);
        }
        int done = cudaStreamSynchronize(stream);
        return code ? code : done;
    }
};
} // namespace cut

extern "C" int rheon_cut_create(int x, int y, int z, size_t bytes, cut::Owner** out) {
    *out = nullptr;
    if (x < 4 || x > 1000 || y < 4 || y > 1000 || z < 4 || z > 1000) return -4;
    DeviceScope scope(0);
    if (scope.status == cudaErrorNoDevice) return -3;
    if (scope.status) return scope.status;
    cudaDeviceProp props{};
    int query = cudaGetDeviceProperties(&props, 0);
    if (query) return query;
    if (props.major * 10 + props.minor < 75) return -2;
    std::unique_ptr<cut::Owner> owner(new (std::nothrow) cut::Owner);
    if (!owner) return cudaErrorMemoryAllocation;
    int code = owner->create(x, y, z, bytes);
    if (!code) *out = owner.release();
    return code;
}
extern "C" void rheon_cut_destroy(cut::Owner* owner) {
    DeviceScope scope(0);
    delete owner;
}
extern "C" int rheon_cut_strain(cut::Owner* owner, int periodic, int moving, const double* h,
                                const double* const* u, double* const* ku, double* const* bounds,
                                double* totals) {
    DeviceScope scope(0);
    if (scope.status) return scope.status;
    return owner->run(periodic, moving, h, u, ku, bounds, totals);
}
