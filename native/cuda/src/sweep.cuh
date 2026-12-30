// Momentum transport of a moving tank for faces in open fluid. Every value
// agrees in every bit with src/voxel_material/transport/sweep/rows.rs. The host
// treats the faces near walls, water surfaces and the ends of the domain.
//
// NaN marks work for the other side. A face with a NaN weight on entry is
// plain. The host does what is still NaN on return.
#pragma once

namespace sweep {
struct Parameters {
    double dt, volume, liquid, gas, gamma, allowance;
    double share; // part of the mass that moves, for the axis
    int limited, stretched;
};

struct View {
    cut::Shape s;
    double *flux[3], *fraction[2];
    double *weight, *initial, *shift, *out;
    double *width[3], *gap[3];
};

// Neighborhood of a control. Side 2 b + 1 is the high one along axis b.
struct Control {
    int d, index, dims[3], stride[3];
    cut::Coord p;
    int base[3];       // face of each axis at the position of the control
    int across[3];     // stride along d on the faces of each axis
    int normal[3];     // stride along its own axis on the faces of each axis
    bool inside;

    __device__ Control(const View& f, int d, int i) : d(d), index(i) {
        for (int b = 0; b < 3; ++b) dims[b] = f.s.n[b] + (b == d);
        stride[0] = 1;
        stride[1] = dims[0];
        stride[2] = dims[0] * dims[1];
        p = f.s.face_coord(d, i);
        inside = p.v[0] >= 2 && p.v[0] + 2 < dims[0] && p.v[d] >= 1 && p.v[d] < f.s.n[d];
        for (int b = 0; b < 3; ++b) {
            const int x = f.s.n[0] + (b == 0), y = f.s.n[1] + (b == 1);
            const int strides[3] = {1, x, x * y};
            base[b] = p.v[0] + x * (p.v[1] + y * p.v[2]);
            across[b] = strides[d];
            normal[b] = strides[b];
        }
    }
    __device__ int room(int b, bool high) const {
        return high ? dims[b] - 1 - p.v[b] : p.v[b];
    }
    // Inflow in kg. Clears `plain` for a flow that the host has to reject.
    __device__ double flow(const View& f, double dt, int b, bool high, bool& plain) const {
        const double* j = f.flux[b] + base[b];
        double first, second;
        if (b == d) {
            first = high ? j[0] : j[-normal[b]];
            second = high ? j[normal[b]] : j[0];
        } else {
            first = high ? j[normal[b] - across[b]] : j[-across[b]];
            second = high ? j[normal[b]] : j[0];
        }
        const double rate = 0.5 * first + 0.5 * second;
        const double mass = rate * (high ? -dt : dt);
        if (rate != 0) plain &= fabs(mass) >= DBL_MIN && isfinite(mass) && fabs(rate) >= DBL_MIN;
        return mass;
    }
};

__device__ double density(const Parameters& a, double f) {
    return f * a.liquid + (1.0 - f) * a.gas;
}

__device__ double dual_mass(const View& f, const Parameters& a, const Control& c, int time) {
    cut::Coord low = c.p;
    --low.v[c.d];
    const double* fraction = f.fraction[time];
    return 0.5 * (a.volume * density(a, fraction[f.s.cell(low)]) +
                  a.volume * density(a, fraction[f.s.cell(c.p)]));
}

__device__ double size(const View& f, const Parameters& a, const Control& c) {
    if (!a.stretched) return 1.0;
    const int u = (c.d + 1) % 3, v = (c.d + 2) % 3;
    return f.gap[c.d][c.p.v[c.d]] * (f.width[u][c.p.v[u]] * f.width[v][c.p.v[v]]);
}

// Weight of a plain control, or NaN. Sets the error of its mass balance.
__device__ double weigh_control(const View& f, const Parameters& a, const Control& c,
                                double& error) {
    const double old = dual_mass(f, a, c, 0), fresh = dual_mass(f, a, c, 1);
    const double heavy = fmax(a.liquid, a.gas);
    const double scale = heavy * a.volume;
    const double budget = cut::up(cut::mul(a.gamma, scale + old + fresh)) + a.allowance;
    bool plain = old >= DBL_MIN && fresh >= DBL_MIN && isfinite(old) && isfinite(fresh);
    double incoming = 0, outgoing = 0;
    for (int b = 0; b < 3; ++b)
        for (int high = 0; high < 2; ++high) {
            if (c.room(b, high) < 1) continue;
            const double flow = c.flow(f, a.dt, b, high, plain);
            incoming += fmax(flow, 0.0);
            outgoing += fmax(-flow, 0.0);
        }
    const double part = size(f, a, c);
    const double change = part * (fresh - old) + (outgoing - incoming);
    const double moving = part * (old * a.share);
    const double kept = moving - outgoing + incoming;
    plain &= outgoing <= 0.5 * moving && kept >= DBL_MIN;
    plain &= change == 0 || fabs(change) >= DBL_MIN;
    if (!plain || !(fabs(change) <= budget)) return CUDART_NAN;
    error = fabs(change);
    return -kept;
}

__global__ void weigh(View f, Parameters a, int d, int faces, double* largest) {
    __shared__ double part[block_size];
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    double error = 0;
    if (i < faces) {
        const bool plain = isnan(f.weight[i]);
        // The update reads this mark before it writes the speed.
        f.out[i] = plain ? 0.0 : CUDART_NAN;
        if (plain) {
            const Control c(f, d, i);
            if (c.inside) f.weight[i] = weigh_control(f, a, c, error);
        }
    }
    const int t = threadIdx.x;
    part[t] = error;
    for (int step = block_size / 2; step > 0; step /= 2) {
        __syncthreads();
        if (t < step) part[t] = fmax(part[t], part[t + step]);
    }
    if (t == 0) largest[blockIdx.x] = part[0];
}

__global__ void largest_of(double* values, int count) {
    __shared__ double part[block_size];
    const int t = threadIdx.x;
    double own = 0;
    for (int i = t; i < count; i += block_size) own = fmax(own, values[i]);
    part[t] = own;
    for (int step = block_size / 2; step > 0; step /= 2) {
        __syncthreads();
        if (t < step) part[t] = fmax(part[t], part[t + step]);
    }
    if (t == 0) values[0] = part[0];
}

// Whether two masses differ by less than a factor of two.
__device__ bool similar(double a, double b) { return a > 0.5 * b && a < 2.0 * b; }

__device__ double updated(const View& f, const Parameters& a, const Control& c) {
    const double* speed = f.initial + c.index;
    const double* weight = f.weight + c.index;
    const double u = speed[0], own = -weight[0];
    // Comparisons with a NaN fail, so that its neighbors go to the host.
    bool plain = own > 0;
    double delta = 0;
    for (int b = 0; b < 3; ++b)
        for (int high = 0; high < 2; ++high) {
            if (c.room(b, high) < 1) continue;
            const double flow = c.flow(f, a.dt, b, high, plain);
            const int step = high ? c.stride[b] : -c.stride[b];
            const double next = speed[step], next_mass = -weight[step];
            plain &= next_mass >= 0;
            if (!a.limited) {
                const double gain = flow * (next - u);
                delta += flow > 0 ? gain : 0.0;
                continue;
            }
            const bool enters = flow > 0;
            // Fluid leaves the donor for the receiver. The one before the
            // donor gives the slope.
            const bool known = enters ? c.room(b, high) >= 2 : c.room(b, !high) >= 1;
            const int far = enters ? 2 * step : -step;
            const double before = known ? speed[far] : 0.0;
            const double before_mass = known ? -weight[far] : 0.0;
            const double donor = enters ? next : u, donor_mass = enters ? next_mass : own;
            const double ahead = (enters ? u : next) - donor;
            const double ahead_mass = enters ? own : next_mass;
            const double back = donor - before;
            const double limit = fmin(fabs(back), fabs(ahead));
            const double slope = fmin(0.25 * fabs(back + ahead), limit);
            const double shift = f.shift[c.index + (enters ? step : 0)];
            const double most = limit * fmax(1.0 - fabs(flow) / donor_mass, 0.0);
            const double part = fmin(fmax(slope + (ahead > 0 ? shift : -shift), 0.0), most);
            const bool sloped = donor_mass > 0 && back * ahead > 0 && known;
            auto same = [&](double m) { return m == 0 || similar(m, donor_mass); };
            plain &= !sloped || flow == 0 || (same(before_mass) && same(ahead_mass));
            const double half = sloped ? copysign(part, ahead) : 0.0;
            const double gain = flow * (enters ? donor + half - u : half);
            delta += flow != 0 ? gain : 0.0;
        }
    const double value = u + delta / own;
    // Smaller speeds have rules of their own.
    plain &= value == 0 || (fabs(value) >= 1e-140 && isfinite(value));
    plain &= value != 0 || delta == 0 || u != 0;
    return plain ? value : CUDART_NAN;
}

__global__ void update(View f, Parameters a, int d, int faces) {
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= faces || isnan(f.out[i])) return;
    const Control c(f, d, i);
    f.out[i] = c.inside ? updated(f, a, c) : CUDART_NAN;
}

struct Owner {
    cudaStream_t stream = nullptr;
    double* storage = nullptr;
    double* largest = nullptr;
    View view{};
    Parameters parameters{};

    ~Owner() {
        if (storage) cudaFree(storage);
        if (stream) cudaStreamDestroy(stream);
    }

    int create(const int* n) {
        cut::Shape& s = view.s;
        s.cells = n[0] * n[1] * n[2];
        s.periodic = 0;
        size_t values = 2 * size_t(s.cells), widest = 0;
        for (int d = 0; d < 3; ++d) {
            s.n[d] = n[d];
            s.h[d] = 0;
        }
        for (int d = 0; d < 3; ++d) {
            values += s.faces(d) + 2 * size_t(n[d]) + 1;
            widest = std::max(widest, size_t(s.faces(d)));
        }
        const size_t sums = widest / block_size + 1;
        int code = cudaStreamCreateWithFlags(&stream, cudaStreamNonBlocking);
        if (!code) code = cudaMalloc(&storage, (values + 4 * widest + sums) * sizeof(double));
        if (code) return code;
        double* next = storage;
        auto take = [&](size_t count) { double* v = next; next += count; return v; };
        for (int d = 0; d < 3; ++d) view.flux[d] = take(s.faces(d));
        for (double*& v : view.fraction) v = take(s.cells);
        for (int d = 0; d < 3; ++d) {
            view.width[d] = take(n[d]);
            view.gap[d] = take(n[d] + 1);
        }
        view.weight = take(widest);
        view.initial = take(widest);
        view.shift = take(widest);
        view.out = take(widest);
        largest = take(sums);
        return 0;
    }

    int upload(double* to, const double* from, size_t count) {
        return cudaMemcpyAsync(to, from, count * sizeof(double), cudaMemcpyHostToDevice, stream);
    }

    int begin(const double* values, int limited, const double* const* flux,
              const double* const* fractions, const double* const* widths,
              const double* const* gaps) {
        parameters = {values[0], values[1], values[2], values[3], values[4], values[5],
                      1.0, limited, widths != nullptr};
        const cut::Shape& s = view.s;
        int code = 0;
        for (int d = 0; !code && d < 3; ++d) {
            code = upload(view.flux[d], flux[d], s.faces(d));
            if (!code && widths) code = upload(view.width[d], widths[d], s.n[d]);
            if (!code && widths) code = upload(view.gap[d], gaps[d], s.n[d] + 1);
        }
        for (int t = 0; !code && t < 2; ++t) code = upload(view.fraction[t], fractions[t], s.cells);
        const int done = cudaStreamSynchronize(stream);
        return code ? code : done;
    }

    int run(int d, double share, double* weights, const double* initial, const double* shift,
            double* out, double* error) {
        const int faces = view.s.faces(d), count = blocks(faces);
        parameters.share = share;
        int code = upload(view.weight, weights, faces);
        if (!code) code = upload(view.initial, initial, faces);
        if (!code && parameters.limited) code = upload(view.shift, shift, faces);
        if (!code) {
            weigh<<<count, block_size, 0, stream>>>(view, parameters, d, faces, largest);
            code = cudaGetLastError();
        }
        if (!code) {
            largest_of<<<1, block_size, 0, stream>>>(largest, count);
            code = cudaGetLastError();
        }
        if (!code) {
            update<<<count, block_size, 0, stream>>>(view, parameters, d, faces);
            code = cudaGetLastError();
        }
        const size_t bytes = faces * sizeof(double);
        if (!code) code = cudaMemcpyAsync(weights, view.weight, bytes, cudaMemcpyDeviceToHost, stream);
        if (!code) code = cudaMemcpyAsync(out, view.out, bytes, cudaMemcpyDeviceToHost, stream);
        if (!code) code = cudaMemcpyAsync(error, largest, sizeof(double), cudaMemcpyDeviceToHost, stream);
        const int done = cudaStreamSynchronize(stream);
        return code ? code : done;
    }
};
} // namespace sweep

extern "C" int rheon_sweep_create(const int* counts, sweep::Owner** out) {
    *out = nullptr;
    int available = 0;
    cudaError_t found = cudaGetDeviceCount(&available);
    if (found == cudaErrorNoDevice || (!found && available == 0)) return -3;
    if (found) return found;
    DeviceScope scope(0);
    if (scope.status) return scope.status;
    cudaDeviceProp props{};
    if (int code = cudaGetDeviceProperties(&props, 0)) return code;
    if (props.major * 10 + props.minor < 75) return -2;
    std::unique_ptr<sweep::Owner> owner(new (std::nothrow) sweep::Owner);
    if (!owner) return cudaErrorMemoryAllocation;
    const int code = owner->create(counts);
    if (!code) *out = owner.release();
    return code;
}
extern "C" void rheon_sweep_destroy(sweep::Owner* owner) {
    DeviceScope scope(0);
    delete owner;
}
extern "C" int rheon_sweep_begin(sweep::Owner* owner, const double* parameters, int limited,
                                 const double* const* flux, const double* const* fractions,
                                 const double* const* widths, const double* const* gaps) {
    DeviceScope scope(0);
    if (scope.status) return scope.status;
    return owner->begin(parameters, limited, flux, fractions, widths, gaps);
}
extern "C" int rheon_sweep_momentum(sweep::Owner* owner, int axis, double share, double* weights,
                                    const double* initial, const double* shift, double* out,
                                    double* error) {
    DeviceScope scope(0);
    if (scope.status) return scope.status;
    return owner->run(axis, share, weights, initial, shift, out, error);
}
