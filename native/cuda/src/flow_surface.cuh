// Water and air in the boxes of flow.cuh, which includes this file inside of
// its namespace. Mirrors src/voxel_flow/surface.rs, plane.rs and mixture.rs.

constexpr double pure = 1e-8;

__device__ double clamp01(double v) { return fmin(fmax(v, 0.0), 1.0); }
__device__ double cube(double v) { return v * v * v; }

struct Slopes {
    double m1, m2, m3;
    __device__ Slopes(double a, double b, double c) {
        const double high = fmax(a, fmax(b, c)), low = fmin(a, fmin(b, c));
        const double middle = fmax(fmin(a, b), fmin(fmax(a, b), c));
        m1 = low < 1e-7 ? 0.0 : low;
        const double sum = m1 + middle + high;
        m1 /= sum;
        m2 = middle / sum;
        m3 = high / sum;
    }
};

// Part of the unit cube with m · x <= a, for m >= 0 with a sum of 1.
__device__ double below(const double* m, double a) {
    if (a <= 0) return 0.0;
    if (a >= 1) return 1.0;
    const Slopes s(m[0], m[1], m[2]);
    const double m1 = s.m1, m2 = s.m2, m3 = s.m3, m12 = m1 + m2, b = fmin(a, 1.0 - a);
    double part;
    if (b < m1)
        part = cube(b) / (6.0 * m1 * m2 * m3);
    else if (b < m2)
        part = b * (b - m1) / (2.0 * m2 * m3) + m1 * m1 / (6.0 * m2 * m3);
    else if (b < fmin(m12, m3))
        part = m1 == 0 ? (2.0 * b - m2) / (2.0 * m3)
                       : (cube(b) - cube(b - m1) - cube(b - m2)) / (6.0 * m1 * m2 * m3);
    else if (m12 <= m3)
        part = (2.0 * b - m12) / (2.0 * m3);
    else
        part = (cube(b) - cube(b - m1) - cube(b - m2) - cube(b - m3)) / (6.0 * m1 * m2 * m3);
    return a > 0.5 ? 1.0 - part : part;
}

// The middle root of a cubic with three real ones.
__device__ double root(double a0, double a1, double a2, double a3) {
    a0 /= a3;
    a1 /= a3;
    a2 /= a3;
    const double p = a1 / 3.0 - a2 * a2 / 9.0;
    const double q = (a1 * a2 - 3.0 * a0) / 6.0 - a2 * a2 * a2 / 27.0;
    const double size = sqrt(fmax(-p, 0.0));
    const double angle = acos(fmin(fmax(q / (size * size * size), -1.0), 1.0)) / 3.0;
    return size * (sqrt(3.0) * sin(angle) - cos(angle)) - a2 / 3.0;
}

// Inverse of below.
__device__ double offset(const double* m, double part) {
    const double v = fmax(fmin(part, 1.0 - part), 0.0);
    const Slopes s(m[0], m[1], m[2]);
    const double m1 = s.m1, m2 = s.m2, m3 = s.m3, m12 = m1 + m2, product = m1 * m2 * m3;
    const double v1 = m1 * m1 / fmax(6.0 * m2 * m3, 1e-50);
    const double v2 = v1 + (m2 - m1) / (2.0 * m3);
    const double v3 = m12 <= m3
                          ? m12 / (2.0 * m3)
                          : (m3 * m3 * (3.0 * m12 - m3) + m1 * m1 * (m1 - 3.0 * m3) +
                             m2 * m2 * (m2 - 3.0 * m3)) /
                                fmax(6.0 * product, 1e-50);
    double a;
    if (v < v1)
        a = cbrt(6.0 * product * v);
    else if (v < v2)
        a = 0.5 * (m1 + sqrt(m1 * m1 + 8.0 * m2 * m3 * (v - v1)));
    else if (v < v3)
        a = root(cube(m1) + cube(m2) - 6.0 * product * v, -3.0 * (m1 * m1 + m2 * m2),
                 3.0 * m12, -1.0);
    else if (m12 <= m3)
        a = m3 * v + 0.5 * m12;
    else
        a = root(cube(m1) + cube(m2) + cube(m3) - 6.0 * product * v,
                 -3.0 * (m1 * m1 + m2 * m2 + m3 * m3), 3.0, -2.0);
    return part > 0.5 ? 1.0 - a : a;
}

// Normal out of the water from the 27 cells around and including a cell.
__device__ void normal(const double* f, double* n) {
    const int stride[3] = {1, 3, 9};
    double most = 0;
    for (int d = 0; d < 3; ++d) {
        const int a = (d + 1) % 3, b = (d + 2) % 3;
        const int sd = stride[d], sa = stride[a], sb = stride[b];
        auto column = [&](int i, int j) {
            const double* v = f + i * sa + j * sb;
            return v[0] + v[sd] + v[2 * sd];
        };
        auto layer = [&](int k) {
            const double* v = f + k * sd;
            return v[sb] + v[2 * sa + sb] + v[sa] + v[sa + 2 * sb] + v[sa + sb];
        };
        double own[3];
        own[d] = layer(0) > layer(2) ? 1.0 : -1.0;
        own[a] = 0.5 * (column(0, 1) - column(2, 1));
        own[b] = 0.5 * (column(1, 0) - column(1, 2));
        const double sum = fabs(own[0]) + fabs(own[1]) + fabs(own[2]);
        if (1.0 / sum > most) {
            most = 1.0 / sum;
            for (int e = 0; e < 3; ++e) n[e] = own[e] / sum;
        }
    }
    double own[3] = {0, 0, 0};
    for (int k = 0; k < 27; ++k) {
        const int c[3] = {k % 3, k / 3 % 3, k / 9};
        for (int d = 0; d < 3; ++d) {
            double weight = 1;
            for (int e = 0; e < 3; ++e)
                if (e != d && c[e] == 1) weight *= 2.0;
            own[d] += weight * f[k] * (1.0 - c[d]);
        }
    }
    const double sum = fabs(own[0]) + fabs(own[1]) + fabs(own[2]);
    if (sum > 0) {
        for (double& v : own) v /= sum;
        // Rounding must not decide between equally good ones.
        if (fmax(fabs(own[0]), fmax(fabs(own[1]), fabs(own[2]))) + 1e-6 < most)
            for (int e = 0; e < 3; ++e) n[e] = own[e];
    }
}

// Water in parts of a box inside of a cell with a plane.
__device__ double share(const Level& a, int q, const double* low, const double* size) {
    double rest = a.plane[q], sum = 0, m[3];
    for (int d = 0; d < 3; ++d) {
        const double n = a.normal[d][q], slope = n * size[d];
        rest -= n * low[d] + fmin(slope, 0.0);
        m[d] = fabs(slope);
        sum += m[d];
    }
    if (sum <= 1e-14) return rest >= 0 ? 1.0 : 0.0;
    for (double& v : m) v /= sum;
    return below(m, rest / sum);
}

// Height above the low side of a cell of the point of its plane closest to
// the center. False if the cell has no plane.
__device__ bool foot(const Level& a, int q, double& z) {
    double square = 0, sum = 0;
    for (int d = 0; d < 3; ++d) {
        const double n = a.normal[d][q];
        square += n * n;
        sum += n;
    }
    if (square == 0) return false;
    z = 0.5 + (a.plane[q] - 0.5 * sum) / square * a.normal[2][q];
    return true;
}

__device__ double density(const Level& a, double f) { return a.air + (1.0 - a.air) * clamp01(f); }

// Density times viscosity. The eddies are known already.
struct MixViscosity {
    Level a;
    double nu;
    __device__ void operator()(int q) const {
        const int c[3] = {q % a.s.m[0] - pad, q / a.s.m[0] % a.s.m[1] - pad,
                          q / a.s.stride[2] - pad};
        bool inside = true;
        for (int d = 0; d < 3; ++d) inside = inside && c[d] >= 0 && c[d] < a.s.n[d];
        const double part = clamp01(a.f[q]), air = a.air_nu * a.air;
        const double own = nu > 0 && air > 0 ? 1.0 / (part / nu + (1.0 - part) / air)
                                             : part * nu + (1.0 - part) * air;
        a.nu[q] = inside ? a.nu[q] * density(a, part) + own : own;
    }
};

struct WaterRate {
    Level a;
    __device__ double operator()(int i) const {
        const int q = a.s.cell(i);
        if (a.room[q] <= 0) return 0.0;
        // A sliver may have sides much larger than its room. Little flows there,
        // so it must not shorten all steps.
        // Only water could overflow where all three sweeps add to a cell. Air
        // may cross half a cell along each axis, but no more than one in total.
        double sum = 0, top = 0, sides = 0;
        for (int d = 0; d < 3; ++d) {
            const int t = a.s.stride[d];
            const double speed = fmax(fabs(a.old[d][q]), fabs(a.old[d][q + t]));
            sum += speed;
            top = fmax(top, speed);
            sides += a.open[d][q] + a.open[d][q + t];
        }
        if (a.f[q] <= 0.01) sum = fmax(top, 0.5 * sum);
        const double room = fmax(a.room[q], sides / 6.0);
        const double own =
            (sum / room + 6.0 * a.nu[q] / (a.h * density(a, a.f[q]))) / a.h;
        const double rate = 0.5 * (own + sqrt(own * own + 4.0 * a.gravity / a.h));
        return isnan(rate) ? CUDART_INF : rate;
    }
    __device__ static double join(double x, double y) { return fmax(x, y); }
};

// Keep the flow through the faces during the step, and the full cells.
struct KeepFlow {
    Level a;
    __device__ void operator()(int q) const {
        for (int d = 0; d < 3; ++d) a.old[d][q] = a.u[d][q] * a.open[d][q];
        a.full[q] = a.f[q] > 0.5 ? 1.0 : 0.0;
    }
};

struct Rub {
    Level a;
    int d;
    double dt;
    __device__ void operator()(int i) const {
        const int q = a.s.face(d, i), back = a.s.stride[d];
        const double *u = a.u[d] + q, *open = a.open[d] + q, *nu = a.nu + q;
        if (!(a.give[d][q] > 0)) {
            a.next[d][q] = u[0];
            return;
        }
        double gain = 0;
        for (int e = 0; e < 3; ++e) {
            const int t = a.s.stride[e];
            if (e == d) {
                gain += 2.0 * both(open[0], open[t]) * nu[0] * (u[t] - u[0]) -
                        2.0 * both(open[-t], open[0]) * nu[-t] * (u[0] - u[-t]);
                continue;
            }
            const double *w = a.u[e] + q, *side = a.open[e] + q;
            for (int k = 1; k >= 0; --k) {
                const int o = k * t;
                const double mean =
                    0.25 * (nu[o - back - t] + nu[o - t] + nu[o - back] + nu[o]);
                const double pull = both(open[o - t], open[o]) * both(side[o - back], side[o]) *
                                    mean * (u[o] - u[o - t] + w[o] - w[o - back]);
                gain += k ? pull : -pull;
            }
        }
        a.next[d][q] = u[0] + dt / (a.h * a.h) * a.light[d][q] * gain;
    }
};

// Water through the faces of an axis, and through the next faces around.
struct Wet {
    Level a;
    int d;
    double dt;
    __host__ int count() const {
        int all = 1;
        for (int e = 0; e < 3; ++e) all *= a.s.n[e] + 2 + (e == d);
        return all;
    }
    __device__ void operator()(int i) const {
        const int nx = a.s.n[0] + 2 + (d == 0), ny = a.s.n[1] + 2 + (d == 1);
        const int c[3] = {i % nx - 1, i / nx % ny - 1, i / (nx * ny) - 1};
        const int q = a.s.at(c[0], c[1], c[2]);
        const double all = a.old[d][q];
        if (all == 0) {
            a.wet[d][q] = 0;
            return;
        }
        const int donor = all > 0 ? q - a.s.stride[d] : q, at = c[d] - (all > 0);
        if (at < -1 || at > a.s.n[d]) {
            a.wet[d][q] = all * clamp01(a.f[donor]);
            return;
        }
        const double width =
            fmin(fmax(fabs(all) * dt / a.h / fmax(a.room[donor], 1e-12), 1e-12), 1.0);
        double low[3] = {0, 0, 0}, size[3] = {1, 1, 1};
        size[d] = width;
        low[d] = all > 0 ? 1.0 - width : 0.0;
        a.wet[d][q] = all * share(a, donor, low, size);
    }
};

// Speed of a parent next to a box that arrives in the middle of its cell. A jet
// from a small opening widens there, and the rest moves with the body.
struct Widen {
    Level a, outer;
    __device__ void operator()(int i) const {
        const Joint& j = a.joint[i];
        const int d = j.axis, high = j.outer + outer.s.stride[d];
        const int side = j.inward > 0 ? high : j.outer, far = j.inward > 0 ? j.outer : high;
        const double open = outer.open[d][side], wide = outer.open[d][far];
        if (open >= wide) return;
        const double body = outer.moving ? outer.carry[d][side] / (1 - open) : 0.0;
        double& u = outer.u[d][side];
        u = body + (u - body) * open / wide;
    }
};

struct RestrictWet {
    Level a, outer;
    int d;
    __device__ void operator()(int i) const {
        int size[3];
        for (int e = 0; e < 3; ++e) size[e] = a.high[e] - a.low[e] + (e == d);
        const int x = i % size[0], y = i / size[0] % size[1], z = i / (size[0] * size[1]);
        const int s = a.s.stride[(d + 1) % 3], t = a.s.stride[(d + 2) % 3];
        const double* wet = a.wet[d] + a.s.at(2 * x, 2 * y, 2 * z);
        outer.wet[d][outer.s.at(a.low[0] + x, a.low[1] + y, a.low[2] + z)] =
            0.25 * (wet[0] + wet[s] + wet[t] + wet[s + t]);
    }
};

// Runs after the fractions and the last ones changed places.
struct Sweep {
    Level a;
    int d;
    double dt;
    __device__ void operator()(int i) const {
        const int q = a.s.cell(i), t = a.s.stride[d];
        const double now = a.last[q], room = a.room[q];
        if (room <= 0) {
            a.f[q] = now;
            return;
        }
        const double all = a.old[d][q + t] - a.old[d][q];
        a.f[q] = now + dt / a.h / room * (a.wet[d][q] - a.wet[d][q + t] + a.full[q] * all);
    }
};

struct RestrictWater {
    Level a, outer;
    __device__ void operator()(int i) const {
        const int nx = a.high[0] - a.low[0], ny = a.high[1] - a.low[1];
        const int x = i % nx, y = i / nx % ny, z = i / (nx * ny);
        const int q = a.s.at(2 * x, 2 * y, 2 * z);
        double sum = 0, room = 0, plain = 0;
        for (int c = 0; c < 8; ++c) {
            const int p = q + (c & 1) + (c >> 1 & 1) * a.s.stride[1] + (c >> 2) * a.s.stride[2];
            sum += a.room[p] * a.f[p];
            room += a.room[p];
            plain += 0.125 * a.f[p];
        }
        outer.f[outer.s.at(a.low[0] + x, a.low[1] + y, a.low[2] + z)] =
            room > 0 ? sum / room : plain;
    }
};

struct AroundBox {
    Level a, outer;
    __device__ void operator()(int i) const {
        const Around& c = a.around[i];
        const double low[3] = {0.5 * (c.part & 1), 0.5 * (c.part >> 1 & 1), 0.5 * (c.part >> 2)};
        const double size[3] = {0.5, 0.5, 0.5};
        a.f[c.to] = share(outer, c.from, low, size);
    }
};

// Bits below 16 are the open cells beside a closed one. Else the fraction
// comes from above or from below.
__device__ void cover_cell(const Level& a, int q, int from) {
    const int sy = a.s.stride[1], sz = a.s.stride[2];
    double value;
    if (from == 16) {
        value = a.f[q + sz] > pure ? 1.0 : 0.0;
    } else if (from == 32) {
        value = a.f[q - sz] >= 1.0 - pure ? 1.0 : 0.0;
    } else {
        double sum = 0, count = 0;
        const int near[4] = {q - 1, q + 1, q - sy, q + sy};
        for (int k = 0; k < 4; ++k)
            if (from >> k & 1) {
                sum += a.f[near[k]];
                count += 1;
            }
        value = sum / count;
    }
    a.f[q] = value;
}
struct Cover {
    Level a;
    int layer;
    __device__ void operator()(int i) const {
        cover_cell(a, a.cover[layer][2 * i], a.cover[layer][2 * i + 1]);
    }
};

struct Beyond {
    Level a;
    __device__ void operator()(int i) const {
        const Edge& c = a.edge[i];
        a.f[c.to] = c.from < 0 ? c.value : a.f[c.from];
    }
};

struct Planes {
    Level a;
    __host__ int count() const { return (a.s.n[0] + 2) * (a.s.n[1] + 2) * (a.s.n[2] + 2); }
    __device__ void operator()(int i) const {
        const int nx = a.s.n[0] + 2, ny = a.s.n[1] + 2;
        const int q = a.s.at(i % nx - 1, i / nx % ny - 1, i / (nx * ny) - 1);
        const double part = a.f[q];
        double n[3] = {0, 0, 0};
        if (!(part <= pure || part >= 1.0 - pure)) {
            double near[27];
            for (int k = 0; k < 27; ++k)
                near[k] = a.f[q + k % 3 - 1 + (k / 3 % 3 - 1) * a.s.stride[1] +
                              (k / 9 - 1) * a.s.stride[2]];
            normal(near, n);
        }
        const double sum = fabs(n[0]) + fabs(n[1]) + fabs(n[2]);
        double at = part > 0.5 ? 1.0 : -1.0;
        if (sum > 0) {
            double size[3], mirrored = 0;
            for (int d = 0; d < 3; ++d) {
                n[d] /= sum;
                size[d] = fabs(n[d]);
                mirrored += fmin(n[d], 0.0);
            }
            at = offset(size, part) + mirrored;
        }
        for (int d = 0; d < 3; ++d) a.normal[d][q] = sum > 0 ? n[d] : 0.0;
        a.plane[q] = at;
    }
};

// Mass of the fluid of a face in parts of a cell of water. The pressure moves
// the same masses, or the two would not balance next to bodies.
__device__ double face_mass(const Level& a, const double* f, int d, int q) {
    const double whole = 0.5 * (density(a, f[q - a.s.stride[d]]) + density(a, f[q]));
    const double light = a.water_light[d][q];
    return light > 0 ? whole / light : whole;
}
// Mass along axis e through the low side of the fluid of a face of axis d.
__device__ double through(const Level& a, int d, int e, int q) {
    const int o = a.s.stride[d];
    const double wet = a.wet[e][q - o] + a.wet[e][q], all = a.old[e][q - o] + a.old[e][q];
    return 0.5 * (a.air * all + (1.0 - a.air) * wet);
}

struct CarryFlux {
    Level a;
    int d, e;
    double dt;
    __host__ int count() const {
        int all = 1;
        for (int k = 0; k < 3; ++k) all *= a.s.n[k] + (k == d) + (k == e);
        return all;
    }
    __device__ void operator()(int i) const {
        const int nx = a.s.n[0] + (d == 0) + (e == 0), ny = a.s.n[1] + (d == 1) + (e == 1);
        const int q = a.s.at(i % nx, i / nx % ny, i / (nx * ny)), t = a.s.stride[e];
        const double flow = through(a, d, e, q);
        const double* u = a.u[d] + q;
        const bool up = flow > 0;
        const double mass = face_mass(a, a.last, d, up ? q - t : q);
        const double part = fmin(fabs(flow) * dt / a.h / mass, 1.0), rest = 1.0 - part;
        const double far = up ? u[-2 * t] : u[t], own = up ? u[-t] : u[0];
        const double next = up ? u[0] : u[-t], back = own - far, ahead = next - own;
        const double b = fabs(back), c = fabs(ahead);
        double size = rest * ((2.0 - part) * c + (1.0 + part) * b) / 6.0;
        // Next to cells that a body cuts, this limit would be too steep.
        const double* light = a.water_light[d] + q;
        const bool cut = light[-t] != 1.0 || light[0] != 1.0;
        const double steep = rest / fmax(part, 1e-12);
        size = fmin(fmin(size, c), b * (cut ? fmin(steep, 2.0) : steep));
        const double sign = 0.5 * (copysign(1.0, back) + copysign(1.0, ahead));
        a.carried[q] = flow * (own + sign * size);
    }
};

struct Carry {
    Level a;
    int d, e;
    double dt;
    __device__ void operator()(int i) const {
        const int q = a.s.face(d, i), t = a.s.stride[e];
        const double u = a.u[d][q];
        if (!(a.give[d][q] > 0)) {
            a.next[d][q] = u;
            return;
        }
        const double low = through(a, d, e, q), high = through(a, d, e, q + t);
        const double gain = a.carried[q] - a.carried[q + t] - (low - high) * u;
        // More may pass a sliver than it holds. Less mass than what came in
        // would give speeds beyond those around the face.
        const double came = dt / a.h * (fmax(low, 0.0) - fmin(high, 0.0));
        a.next[d][q] = u + dt / a.h * gain / fmax(face_mass(a, a.f, d, q), came);
    }
};

// Densities at the faces, and the weight of the surface there.
struct Weigh {
    Level a;
    int d;
    __device__ void operator()(int i) const {
        const int q = a.s.face(d, i), t = a.s.stride[d];
        const double low = density(a, a.f[q - t]), high = density(a, a.f[q]);
        const double give = a.water_give[d][q];
        a.give[d][q] = 2.0 * give / (low + high);
        a.light[d][q] = 2.0 * a.water_light[d][q] / (low + high);
        double jump = 0;
        if (high != low && give > 0) {
            const int layer = q / a.s.stride[2] - pad;
            double sum = 0, count = 0, z;
            if (foot(a, q - t, z)) {
                sum += layer - (d == 2) + z;
                count += 1;
            }
            if (foot(a, q, z)) {
                sum += layer + z;
                count += 1;
            }
            const double at = count > 0 ? sum / count : layer + (d == 2 ? 0.0 : 0.5);
            jump = -(high - low) * a.gravity * (a.base + at * a.h);
        }
        a.jump[d][q] = jump;
    }
};

// Share of four faces in the flow towards a cell of the parent.
struct Rejoin {
    Level a;
    __device__ void operator()(int i) const {
        Joint& j = a.joint[i];
        double sum = 0;
        for (int k = 0; k < 4; ++k) {
            const int q = j.faces[k];
            j.share[k] = a.open[j.axis][q] * a.give[j.axis][q];
            sum += j.share[k];
        }
        j.ease = sum;
        for (double& v : j.share) v = sum > 0 ? v / sum : 0.25;
        const double *u = a.open[(j.axis + 1) % 3], *v = a.open[(j.axis + 2) % 3];
        j.apart = 1 - fmin(fmin(u[j.cells[1]], u[j.cells[3]]), fmin(v[j.cells[2]], v[j.cells[3]]));
    }
};

struct PushWater {
    Level a;
    int d;
    double dt;
    __device__ void operator()(int i) const {
        const int q = a.s.face(d, i);
        if (a.c[d][q] > 0)
            a.u[d][q] += dt / a.h * a.give[d][q] *
                         (a.p[q - a.s.stride[d]] - a.p[q] - a.jump[d][q]);
    }
};

struct PushWaterJoints {
    Level a, outer;
    double dt;
    __device__ void operator()(int i) const {
        const Joint& j = a.joint[i];
        double own[4];
        for (int k = 0; k < 4; ++k) own[k] = density(a, a.f[j.cells[k]]);
        const Seen heavy(j, own);
        const double outside = density(outer, outer.f[j.outer]);
        double weight = 0;
        if (heavy.v[0] != outside || heavy.v[1] != outside || heavy.v[2] != outside ||
            heavy.v[3] != outside) {
            double sum = 0, count = 0, z;
            for (int q : j.cells)
                if (foot(a, q, z)) {
                    sum += a.base + (q / a.s.stride[2] - pad + z) * a.h;
                    count += 1;
                }
            const int layer = j.outer / outer.s.stride[2] - pad;
            if (foot(outer, j.outer, z)) {
                sum += outer.base + (layer + z) * outer.h;
                count += 1;
            }
            const double height =
                count > 0 ? sum / count
                : j.axis == 2 ? a.base + (j.faces[0] / a.s.stride[2] - pad) * a.h
                              : outer.base + (layer + 0.5) * outer.h;
            weight = -a.gravity * height;
        }
        const Seen inside = seen(j, a.p);
        for (int k = 0; k < 4; ++k) {
            const int q = j.faces[k];
            const double pressure = outer.p[j.outer] - inside.v[k];
            const double pull = j.inward * (pressure + (outside - heavy.v[k]) * weight) / 1.5;
            a.u[j.axis][q] += dt / a.h * a.give[j.axis][q] * pull;
        }
    }
};

// Conductances for the present densities. Faces without one keep none.
struct Conduct {
    Level a;
    Stage k;
    int d;
    __device__ void operator()(int i) const {
        const int q = a.s.face(d, i);
        const double c = a.open[d][q] * a.give[d][q] * a.h;
        if (a.c[d][q] > 0) a.c[d][q] = c;
        k.c[d][q] = float(c);
    }
};
// Faces of a coarser grid from four faces each. Joints with the parent of a
// box belong to the parent.
struct Merge {
    Stage fine, coarse;
    int d, size[3], joined[2];
    __host__ int count() const { return size[0] * size[1] * size[2]; }
    __device__ void operator()(int i) const {
        const int c[3] = {i % size[0], i / size[0] % size[1], i / (size[0] * size[1])};
        if ((c[d] == 0 && joined[0]) || (c[d] == size[d] - 1 && joined[1])) return;
        const int a = (d + 1) % 3, b = (d + 2) % 3;
        float sum = 0;
        for (int t = 0; t < 4; ++t) {
            int q[3] = {2 * c[0], 2 * c[1], 2 * c[2]};
            q[a] += t % 2;
            q[b] += t / 2;
            if (q[a] >= fine.s.n[a] || q[b] >= fine.s.n[b]) continue;
            if (q[d] > fine.s.n[d]) q[d] = fine.s.n[d];
            sum += fine.c[d][fine.s.at(q[0], q[1], q[2])];
        }
        coarse.c[d][coarse.s.at(fine.low[0] + c[0], fine.low[1] + c[1], fine.low[2] + c[2])] =
            0.5f * sum;
    }
};
// Three quarters of a parent cell lie between the centers.
struct Stretch {
    Level a;
    Stage k;
    __device__ void operator()(int i) const {
        const Joint& j = a.joint[i];
        for (int q : j.faces) k.c[j.axis][q] *= 2.0f / 3.0f;
    }
};
struct Invert {
    Stage k;
    __device__ void operator()(int i) const {
        const int q = k.s.cell(i);
        float sum = 0;
        for (int d = 0; d < 3; ++d) sum += k.c[d][q] + k.c[d][q + k.s.stride[d]];
        k.inverse[q] = sum > 0 ? 1.0f / sum : 0.0f;
    }
};

struct TakeLast {
    Level a;
    double* out;
    __device__ void operator()(int) const {
        *out = a.p[a.s.at(a.s.n[0] - 1, a.s.n[1] - 1, a.s.n[2] - 1)];
    }
};
struct Lower {
    Level a;
    const double* by;
    __device__ void operator()(int i) const { a.p[a.s.cell(i)] -= *by; }
};
// Pressure with the weight of the water above, for the loads.
__device__ double whole_pressure(const Level& a, int q) {
    const double z = a.base + (q / a.s.stride[2] - pad + 0.5) * a.h;
    return a.p[q] - density(a, a.f[q]) * a.gravity * z;
}
struct PickWhole {
    Level a;
    __device__ void operator()(int i) const { a.pushed[i] = whole_pressure(a, a.push[i]); }
};
