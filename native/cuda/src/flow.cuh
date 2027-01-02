// One fluid around fixed bodies on nested boxes. Mirrors src/voxel_flow: the
// host finds the openings of the faces, the walls and the order of the
// boxes. All fields then stay on the device. Each operation is a functor that
// one generic kernel runs for a range of items.
#pragma once

namespace flow {
constexpr int pad = 2;
constexpr int batch = 16; // items of each thread in a sum

template <class F>
__global__ void run(F f, int count) {
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < count) f(i);
}

// Sums and maxima do not depend on the order in which blocks finish.
template <class F>
__global__ void gather(F f, int count, double* out) {
    __shared__ double part[block_size];
    const int t = threadIdx.x, first = blockIdx.x * block_size * batch + t;
    double own = 0;
    for (int k = 0; k < batch; ++k) {
        const int i = first + k * block_size;
        if (i < count) own = F::join(own, f(i));
    }
    part[t] = own;
    for (int step = block_size / 2; step > 0; step /= 2) {
        __syncthreads();
        if (t < step) part[t] = F::join(part[t], part[t + step]);
    }
    if (t == 0) out[blockIdx.x] = part[0];
}

struct Box {
    int n[3], m[3], stride[3];

    __host__ void set(const int* counts) {
        for (int d = 0; d < 3; ++d) {
            n[d] = counts[d];
            m[d] = counts[d] + 2 * pad + 1;
        }
        stride[0] = 1;
        stride[1] = m[0];
        stride[2] = m[0] * m[1];
    }
    __host__ __device__ int cells() const { return n[0] * n[1] * n[2]; }
    __host__ __device__ int faces(int d) const {
        return (n[0] + (d == 0)) * (n[1] + (d == 1)) * (n[2] + (d == 2));
    }
    __host__ size_t values() const { return size_t(m[0]) * m[1] * m[2]; }
    __host__ __device__ int at(int i, int j, int k) const {
        return i + pad + m[0] * (j + pad + m[1] * (k + pad));
    }
    // Position in the fields of the cell or the face with a number.
    __device__ int cell(int i) const {
        return at(i % n[0], i / n[0] % n[1], i / (n[0] * n[1]));
    }
    __device__ int face(int d, int i) const {
        const int x = n[0] + (d == 0), y = n[1] + (d == 1);
        return at(i % x, i / x % y, i / (x * y));
    }
};

// Side of a parent cell with the four cells behind it.
struct Joint {
    int outer, axis, cells[4], faces[4];
    double inward, ease, apart, share[4];
};

struct Wall {
    int face[2][3][8];
    double weight[2][3][8];
    double normal[3], area, reach, moves[2][3];
    int cell;
};

// A value beyond a wall of the tank: scale * speed[from] + add.
struct Copy {
    int axis, to, from;
    double scale, add;
};

// An eighth of a cell of the parent, with a bit for the high half of each axis.
struct Around {
    int to, from, part;
};
// A cell beyond a wall takes the value of a cell, or a fixed one.
struct Edge {
    int to, from;
    double value;
};

struct Level {
    Box s;
    int parent, low[3], high[3];
    double h, turn, arm[2];
    double *u[3], *old[3], *next[3], *open[3], *give[3], *light[3], *c[3];
    double *p, *nu, *phi, *r, *d, *q;
    int joints, joint_end[3], ghosts[3], copies, walls, hidden[3], slowed[3], pushes;
    Joint* joint;
    int* ghost[3];
    Copy* copy;
    Wall* wall;
    double* force;
    // Faces with the range of their entries, for the mean of open neighbors
    // and for the friction that a face takes up.
    int *hidden_face[3], *hidden_end[3], *hidden_from[3];
    int *slowed_face[3], *slowed_end[3], *slowed_wall[3];
    double* slowed_part[3];
    int* push;
    double* pushed;

    // Water and air, only with a surface. Densities are in parts of that of
    // water, and base is the height of the lowest cells above the level.
    bool surface, end[3][2]; // ends that touch the parent
    bool inlet;              // whether water enters here, only with waves
    double air, air_nu, gravity, base;
    double *f, *last, *full, *room, *plane, *carried;
    double *normal[3], *wet[3], *jump[3], *water_give[3], *water_light[3];
    int arounds, covers[3], edges;
    Around* around;
    int* cover[3];
    Edge* edge;

    // Only with moving bodies: openings and inverse masses without them, flow
    // through the covered parts, mean pressure of a step, faces beyond walls
    // with the ones they mirror, and the cells under finer boxes.
    bool moving, slip[3][2], shut[3][2];
    double origin[3];
    double *base_open[3], *base_light[3], *carry[3], *mean;
    int mirrors, unders, *mirror, *under;
    // The same with water: room without the bodies, and where closed cells take
    // their water from.
    double* volume;
    unsigned char* source;
    // Number of the moving body whose speed each side has, from one on, and
    // the boxes inside of this one.
    unsigned char* owner[3];
    const Level* kids;

    // Speed of the turning grid at the faces of an axis, for the places along
    // Y and Z in the fields.
    __device__ double solid(int d, int y, int z) const {
        if (d == 0 || turn == 0) return 0.0;
        return d == 1 ? -turn * (arm[1] + z * h) : turn * (arm[0] + y * h);
    }
    __device__ double solid(int d, int q) const {
        if (d == 0 || turn == 0) return 0.0;
        return solid(d, q / s.m[0] % s.m[1], q / s.stride[2]);
    }
};

__device__ double third(double flow, double l2, double l1, double r1, double r2) {
    const double up = (2.0 * r1 + 5.0 * l1 - l2) / 6.0;
    const double down = (2.0 * l1 + 5.0 * r1 - r2) / 6.0;
    return flow > 0 ? up : down;
}
__device__ double both(double a, double b) { return a * b > 0 ? 0.5 * (a + b) : 0.0; }
// What each of the four faces sees of the values behind them. The flow through
// all of them only depends on the mean.
struct Seen {
    double v[4];
    __device__ Seen(const Joint& j, const double (&own)[4]) {
        double mean = 0;
        for (int k = 0; k < 4; ++k) mean += j.share[k] * own[k];
        for (int k = 0; k < 4; ++k) v[k] = mean + j.apart * (own[k] - mean);
    }
};
__device__ Seen seen(const Joint& j, const double* v) {
    return Seen(j, {v[j.cells[0]], v[j.cells[1]], v[j.cells[2]], v[j.cells[3]]});
}

struct Viscosity {
    Level a;
    double nu, constant;
    __device__ void operator()(int i) const {
        const int q = a.s.cell(i);
        if (constant == 0) {
            a.nu[q] = nu;
            return;
        }
        double g[3][3], sq[3][3];
        for (int d = 0; d < 3; ++d)
            for (int e = 0; e < 3; ++e) {
                const double* v = a.u[d] + q;
                const int t = a.s.stride[d], o = a.s.stride[e];
                g[d][e] = e == d ? v[t] - v[0] : 0.25 * (v[o] + v[o + t] - v[-o] - v[t - o]);
            }
        for (int x = 0; x < 3; ++x)
            for (int y = 0; y < 3; ++y)
                sq[x][y] = g[x][0] * g[0][y] + g[x][1] * g[1][y] + g[x][2] * g[2][y];
        const double trace = (sq[0][0] + sq[1][1] + sq[2][2]) / 3.0;
        double ss = 0, dd = 0;
        for (int x = 0; x < 3; ++x)
            for (int y = 0; y < 3; ++y) {
                const double s = 0.5 * (g[x][y] + g[y][x]);
                const double t = 0.5 * (sq[x][y] + sq[y][x]) - (x == y ? trace : 0.0);
                ss += s * s;
                dd += t * t;
            }
        const double below = ss * ss * sqrt(ss) + dd * sqrt(sqrt(dd));
        const double eddies = below > 0 ? dd * sqrt(dd) / below : 0.0;
        a.nu[q] = nu + constant * constant * a.h * eddies;
    }
};

struct Rate {
    Level a;
    __device__ double operator()(int i) const {
        const int q = a.s.cell(i);
        double sum = 6.0 * a.nu[q] / a.h;
        for (int d = 0; d < 3; ++d) {
            const int t = a.s.stride[d];
            const double w = a.solid(d, q);
            sum += fmax(fabs((a.u[d][q] - w) * a.open[d][q]),
                        fabs((a.u[d][q + t] - w) * a.open[d][q + t]));
        }
        // A speed that is not a number must not get lost in the maximum.
        return isnan(sum) ? CUDART_INF : sum / a.h;
    }
    __device__ static double join(double x, double y) { return fmax(x, y); }
};

// Stress over density at a smooth wall, from Spalding's law.
__device__ double spalding(double speed, double distance, double nu) {
    const double k = 0.41, b = 5.2, product = speed * distance / nu;
    if (product < 1e-6) return speed * nu / distance;
    double up = fmin(sqrt(product), log(fmax(product, 1.0)) / k + b);
    const double small = exp(-k * b);
    for (int n = 0; n < 40; ++n) {
        const double x = k * up, rest = exp(x) - 1.0 - x - 0.5 * x * x;
        const double y = up + small * (rest - x * x * x / 6.0);
        const double step = (up * y - product) / (y + up * (1.0 + small * k * rest));
        up -= step;
        if (fabs(step) < 1e-12 * up) break;
    }
    return (speed / up) * (speed / up);
}
// Force on the fluid from its speeds along the wall at two distances.
__device__ void wall_force(const double slide[2][3], double nu, double reach, double area,
                           double* out) {
    const double* near = slide[0];
    const double speed = sqrt(near[0] * near[0] + near[1] * near[1] + near[2] * near[2]);
    double stress = 0, smooth = 0;
    if (speed > 0 && nu > 0) {
        stress = spalding(speed, reach, nu);
        const double units = reach * sqrt(stress) / nu / 10.0;
        smooth = exp(-units * units) * nu / reach;
        stress /= speed;
    }
    for (int d = 0; d < 3; ++d)
        out[d] = -area * (near[d] * stress + smooth * (near[d] - 0.5 * slide[1][d]));
}

struct Friction {
    Level a;
    double water;
    __device__ void operator()(int i) const {
        const Wall& w = a.wall[i];
        const bool air = a.surface && !(a.f[w.cell] > 0.5);
        const double nu = air ? a.air_nu : water, density = air ? a.air : 1.0;
        double slide[2][3];
        for (int k = 0; k < 2; ++k) {
            double through = 0;
            for (int d = 0; d < 3; ++d) {
                double sum = 0;
                for (int t = 0; t < 8; ++t)
                    if (w.weight[k][d][t] != 0) sum += w.weight[k][d][t] * a.u[d][w.face[k][d][t]];
                slide[k][d] = sum - w.moves[k][d];
                through += slide[k][d] * w.normal[d];
            }
            for (int d = 0; d < 3; ++d) slide[k][d] -= through * w.normal[d];
        }
        wall_force(slide, nu, w.reach, density * w.area, a.force + 3 * i);
    }
};

struct Advance {
    Level a;
    int d;
    double dt, start, moved;
    __device__ double flow(int e, int q, double w) const {
        return (a.u[e][q] - w) * a.open[e][q];
    }
    __device__ void operator()(int i) const {
        const int q = a.s.face(d, i), back = a.s.stride[d];
        const double* u = a.u[d] + q;
        const double give = a.give[d][q];
        if (!(give > 0)) {
            a.next[d][q] = u[0];
            return;
        }
        const double* open = a.open[d] + q;
        const int y = q / a.s.m[0] % a.s.m[1], z = q / a.s.stride[2];
        double gain = 0;
        for (int e = 0; e < 3; ++e) {
            const int t = a.s.stride[e];
            const double w0 = a.solid(e, y, z);
            double low, high, pull_low, pull_high;
            if (e == d) {
                const double middle = flow(d, q, w0);
                low = 0.5 * (flow(d, q - t, w0) + middle);
                high = 0.5 * (middle + flow(d, q + t, w0));
                pull_low = 2.0 * both(open[-t], open[0]) * a.nu[q - t] * (u[0] - u[-t]);
                pull_high = 2.0 * both(open[0], open[t]) * a.nu[q] * (u[t] - u[0]);
            } else {
                const double *w = a.u[e] + q, *side = a.open[e] + q, *nu = a.nu + q;
                const double w1 = a.solid(e, y - (d == 1), z - (d == 2));
                low = 0.5 * (flow(e, q - back, w1) + flow(e, q, w0));
                high = 0.5 * (flow(e, q - back + t, w1) + flow(e, q + t, w0));
                const double middle = nu[-back] + nu[0];
                const double nu_low = 0.25 * (nu[-back - t] + nu[-t] + middle);
                const double nu_high = 0.25 * (nu[t - back] + nu[t] + middle);
                const double open_low = both(open[-t], open[0]) * both(side[-back], side[0]);
                const double open_high = both(open[0], open[t]) * both(side[t - back], side[t]);
                pull_low = open_low * nu_low * (u[0] - u[-t] + w[0] - w[-back]);
                pull_high = open_high * nu_high * (u[t] - u[0] + w[t] - w[t - back]);
            }
            gain += low * (third(low, u[-2 * t], u[-t], u[0], u[t]) - u[0]);
            gain -= high * (third(high, u[-t], u[0], u[t], u[2 * t]) - u[0]);
            gain += (pull_high - pull_low) / a.h;
        }
        // Change of the directions of Y and Z in the turning grid, from the
        // other speed in the open faces around.
        double turned = 0;
        if (a.turn != 0 && d > 0) {
            const int e = 3 - d, t = a.s.stride[e];
            double sum = 0, all = 0;
            for (int p : {q - back, q, q - back + t, q + t}) {
                sum += a.u[e][p] * a.open[e][p];
                all += a.open[e][p];
            }
            if (all > 0) turned = (d == 1 ? a.turn : -a.turn) * a.h * sum / all;
        }
        const double push = give * (a.p[q - back] - a.p[q]);
        const double now = u[0] + dt / a.h * (a.light[d][q] * gain + turned + push);
        a.next[d][q] = start * a.old[d][q] + moved * now;
    }
};

struct JoinPressure {
    Level a, outer;
    double dt;
    __device__ void operator()(int i) const {
        const Joint& j = a.joint[i];
        const int t = a.s.stride[j.axis];
        const Seen inside = seen(j, a.p);
        for (int k = 0; k < 4; ++k) {
            const int q = j.faces[k];
            const double right = j.inward * (outer.p[j.outer] - inside.v[k]) / 1.5;
            const double wrong = a.p[q - t] - a.p[q];
            a.next[j.axis][q] += dt / a.h * a.give[j.axis][q] * (right - wrong);
        }
    }
};

// Runs after the speeds and the next ones changed places.
struct Slow {
    Level a;
    int d;
    double dt;
    __device__ void operator()(int i) const {
        double sum = 0;
        for (int k = a.slowed_end[d][i]; k < a.slowed_end[d][i + 1]; ++k)
            sum += a.slowed_part[d][k] * a.force[3 * a.slowed_wall[d][k] + d];
        const int q = a.slowed_face[d][i];
        // The parts hold for the density of water and without moving bodies.
        const double* whole = a.moving ? a.base_light[d] : a.surface ? a.water_light[d] : nullptr;
        if (whole) sum *= a.light[d][q] / whole[q];
        a.u[d][q] += dt * sum;
    }
};

// Mean speeds of the faces of the parent under a box.
struct Restrict {
    Level a, outer;
    int d;
    __device__ void operator()(int i) const {
        int size[3];
        for (int e = 0; e < 3; ++e) size[e] = a.high[e] - a.low[e] + (e == d);
        const int x = i % size[0], y = i / size[0] % size[1], z = i / (size[0] * size[1]);
        const int q = a.s.at(2 * x, 2 * y, 2 * z);
        const int s = a.s.stride[(d + 1) % 3], t = a.s.stride[(d + 2) % 3];
        const double *u = a.u[d] + q, *open = a.open[d] + q;
        double sum = 0;
        for (int p : {0, s, t, s + t}) sum += (u[p] - a.solid(d, q + p)) * open[p];
        const int to = outer.s.at(a.low[0] + x, a.low[1] + y, a.low[2] + z);
        const double whole = outer.open[d][to];
        outer.u[d][to] = whole > 0 ? outer.solid(d, to) + 0.25 * sum / whole : 0.0;
    }
    __host__ int count() const {
        int all = 1;
        for (int e = 0; e < 3; ++e) all *= a.high[e] - a.low[e] + (e == d);
        return all;
    }
};

struct RestrictPressure {
    Level a, outer;
    __device__ void operator()(int i) const {
        const int nx = a.high[0] - a.low[0], ny = a.high[1] - a.low[1];
        const int x = i % nx, y = i / nx % ny, z = i / (nx * ny);
        const double* p = a.p + a.s.at(2 * x, 2 * y, 2 * z);
        double sum = 0;
        for (int c = 0; c < 8; ++c)
            sum += p[(c & 1) + (c >> 1 & 1) * a.s.stride[1] + (c >> 2) * a.s.stride[2]];
        outer.p[outer.s.at(a.low[0] + x, a.low[1] + y, a.low[2] + z)] = 0.125 * sum;
    }
    __host__ int count() const {
        return (a.high[0] - a.low[0]) * (a.high[1] - a.low[1]) * (a.high[2] - a.low[2]);
    }
};

// Speeds around a box, from the open faces of its parent.
struct Surround {
    Level a, outer;
    int d;
    __device__ void operator()(int i) const {
        const int q = a.ghost[d][i];
        const int c[3] = {q % a.s.m[0] - pad, q / a.s.m[0] % a.s.m[1] - pad,
                          q / a.s.stride[2] - pad};
        int from[3][2];
        double weight[3][2];
        for (int e = 0; e < 3; ++e) {
            const int half = c[e] >= 0 ? c[e] / 2 : -((1 - c[e]) / 2);
            const bool odd = c[e] - 2 * half == 1;
            from[e][0] = a.low[e] + half;
            if (e == d) {
                from[e][1] = from[e][0] + odd;
                weight[e][0] = odd ? 0.5 : 1.0;
                weight[e][1] = odd ? 0.5 : 0.0;
            } else {
                from[e][1] = from[e][0] + (odd ? 1 : -1);
                weight[e][0] = 0.75;
                weight[e][1] = 0.25;
            }
        }
        double sum = 0, all = 0;
        for (int k = 0; k < 8; ++k) {
            const int x = k & 1, y = k >> 1 & 1, z = k >> 2;
            const double w = weight[0][x] * weight[1][y] * weight[2][z];
            if (w == 0) continue;
            const int p = outer.s.at(from[0][x], from[1][y], from[2][z]);
            if (!(outer.open[d][p] > 0)) continue;
            sum += w * outer.u[d][p];
            all += w;
        }
        a.u[d][q] = all > 0 ? sum / all : 0.0;
    }
};

struct Extend {
    Level a;
    int d;
    __device__ void operator()(int i) const {
        const int begin = a.hidden_end[d][i], end = a.hidden_end[d][i + 1];
        double sum = 0;
        for (int k = begin; k < end; ++k) sum += a.u[d][a.hidden_from[d][k]];
        a.u[d][a.hidden_face[d][i]] = sum / (end - begin);
    }
};

struct Outside {
    Level a;
    __device__ void operator()(int i) const {
        const Copy& c = a.copy[i];
        a.u[c.axis][c.to] = c.scale * a.u[c.axis][c.from] + c.add;
    }
};

struct NetFlow {
    Level a;
    __device__ void operator()(int i) const {
        const int q = a.s.cell(i);
        double sum = 0, carried = 0, open = 0;
        for (int d = 0; d < 3; ++d) {
            const int t = a.s.stride[d];
            const double w = a.solid(d, q);
            sum += (a.u[d][q] - w) * a.open[d][q] - (a.u[d][q + t] - w) * a.open[d][q + t];
            if (a.moving) {
                carried += a.carry[d][q] - a.carry[d][q + t];
                open += a.open[d][q] + a.open[d][q + t];
            }
        }
        // Bodies that overlap may leave a flow in a closed cell.
        if (a.moving) sum = open > 0 ? sum + carried : 0.0;
        a.r[q] = a.h * a.h * sum;
        a.phi[q] = 0;
    }
};
// Cells under a finer box take no part.
struct Exclude {
    Level a, outer;
    __device__ void operator()(int i) const {
        const int nx = a.high[0] - a.low[0], ny = a.high[1] - a.low[1];
        outer.r[outer.s.at(a.low[0] + i % nx, a.low[1] + i / nx % ny, a.low[2] + i / (nx * ny))] =
            0;
    }
};

struct Push {
    Level a;
    int d;
    __device__ void operator()(int i) const {
        const int q = a.s.face(d, i);
        // Sides towards the parent have no conductance here.
        if (a.c[d][q] > 0)
            a.u[d][q] += a.give[d][q] * (a.phi[q - a.s.stride[d]] - a.phi[q]) / a.h;
    }
};

struct PushJoints {
    Level a, outer;
    __device__ void operator()(int i) const {
        const Joint& j = a.joint[i];
        const Seen inside = seen(j, a.phi);
        for (int k = 0; k < 4; ++k) {
            const int q = j.faces[k];
            const double change = j.inward * (outer.phi[j.outer] - inside.v[k]) / (1.5 * a.h);
            a.u[j.axis][q] += change * a.give[j.axis][q];
        }
    }
};

struct AddPressure {
    Level a;
    double scale;
    __device__ void operator()(int i) const {
        const int q = a.s.cell(i);
        a.p[q] += scale * a.phi[q];
    }
};

struct Pick {
    Level a;
    __device__ void operator()(int i) const { a.pushed[i] = a.p[a.push[i]]; }
};

// Pressure iterations. The correction runs in single precision.
struct Stage {
    Box s;
    int low[3];
    float *c[3], *inverse, *x, *b, *t;

    __device__ float inflow(const float* v, int q) const {
        float sum = 0;
        for (int d = 0; d < 3; ++d) {
            const int o = s.stride[d];
            sum += c[d][q] * (v[q - o] - v[q]) + c[d][q + o] * (v[q + o] - v[q]);
        }
        return sum;
    }
};

struct Load {
    Level a;
    Stage k;
    __device__ void operator()(int i) const {
        const int q = a.s.cell(i);
        k.b[q] = float(a.r[q]);
    }
};
struct Start {
    Stage k;
    float step;
    __device__ void operator()(int i) const {
        const int q = k.s.cell(i);
        k.x[q] = step * k.inverse[q] * k.b[q];
    }
};
struct Smooth {
    Stage k;
    float step;
    __device__ void operator()(int i) const {
        const int q = k.s.cell(i);
        k.t[q] = k.x[q] + step * k.inverse[q] * (k.b[q] + k.inflow(k.x, q));
    }
};
struct Rest {
    Stage k;
    __device__ void operator()(int i) const {
        const int q = k.s.cell(i);
        k.t[q] = k.b[q] + k.inflow(k.x, q);
    }
};
// The rest of up to eight cells for the coarse cell around them.
struct Coarsen {
    Stage fine, coarse;
    __device__ void operator()(int i) const {
        const int nx = (fine.s.n[0] + 1) / 2, ny = (fine.s.n[1] + 1) / 2;
        const int x = i % nx, y = i / nx % ny, z = i / (nx * ny);
        float sum = 0;
        for (int k = 2 * z; k < 2 * z + 2 && k < fine.s.n[2]; ++k)
            for (int j = 2 * y; j < 2 * y + 2 && j < fine.s.n[1]; ++j)
                for (int l = 2 * x; l < 2 * x + 2 && l < fine.s.n[0]; ++l)
                    sum += fine.t[fine.s.at(l, j, k)];
        coarse.b[coarse.s.at(fine.low[0] + x, fine.low[1] + y, fine.low[2] + z)] = sum;
    }
    __host__ int count() const {
        return ((fine.s.n[0] + 1) / 2) * ((fine.s.n[1] + 1) / 2) * ((fine.s.n[2] + 1) / 2);
    }
};
// What the smoothing took from the parent's cells around a box.
struct CoarsenJoints {
    Level a;
    Stage fine, coarse;
    __device__ void operator()(int i) const {
        const Joint& j = a.joint[i];
        float sum = 0;
        for (int k = 0; k < 4; ++k) sum += fine.c[j.axis][j.faces[k]] * fine.x[j.cells[k]];
        coarse.b[j.outer] += sum;
    }
};
struct Refine {
    Stage fine, coarse;
    __device__ void operator()(int i) const {
        const int x = i % fine.s.n[0], y = i / fine.s.n[0] % fine.s.n[1];
        const int z = i / (fine.s.n[0] * fine.s.n[1]);
        fine.x[fine.s.at(x, y, z)] += coarse.x[coarse.s.at(
            fine.low[0] + x / 2, fine.low[1] + y / 2, fine.low[2] + z / 2)];
    }
};
// Correction of the parent around a box, or zero before there is one.
struct RefineJoints {
    Level a;
    Stage fine, coarse;
    bool zero;
    __device__ void operator()(int i) const {
        const Joint& j = a.joint[i];
        const int t = a.s.stride[j.axis];
        for (int q : j.cells) {
            const int to = j.inward > 0 ? q - t : q + t;
            fine.x[to] = fine.t[to] = zero ? 0.0f : coarse.x[j.outer];
        }
    }
};

struct Direction {
    Level a;
    Stage k;
    double beta;
    __device__ void operator()(int i) const {
        const int q = a.s.cell(i);
        a.d[q] = double(k.x[q]) + beta * a.d[q];
    }
};
struct Apply {
    Level a;
    __device__ void operator()(int i) const {
        const int q = a.s.cell(i);
        const double* v = a.d + q;
        double sum = 0;
        for (int d = 0; d < 3; ++d) {
            const int o = a.s.stride[d];
            sum += a.c[d][q] * (v[-o] - v[0]) + a.c[d][q + o] * (v[o] - v[0]);
        }
        a.q[q] = -sum;
    }
};
// The joints of one axis touch each cell only once.
struct ApplyJoints {
    Level a, outer;
    int first;
    __device__ void operator()(int i) const {
        const Joint& j = a.joint[first + i];
        const Seen inside = seen(j, a.d);
        for (int k = 0; k < 4; ++k) {
            const double flow = j.ease * a.h / 1.5 * j.share[k] * (outer.d[j.outer] - inside.v[k]);
            outer.q[j.outer] += flow;
            a.q[j.cells[k]] -= flow;
        }
    }
};
struct Correct {
    Level a;
    double alpha;
    __device__ void operator()(int i) const {
        const int q = a.s.cell(i);
        a.phi[q] += alpha * a.d[q];
        a.r[q] -= alpha * a.q[q];
    }
};
struct Sum {
    __device__ static double join(double x, double y) { return x + y; }
};
struct RestTimesCorrection : Sum {
    Level a;
    Stage k;
    __device__ double operator()(int i) const {
        const int q = a.s.cell(i);
        return a.r[q] * double(k.x[q]);
    }
};
struct DirectionTimesFlow : Sum {
    Level a;
    __device__ double operator()(int i) const {
        const int q = a.s.cell(i);
        return a.d[q] * a.q[q];
    }
};
struct RestSquared : Sum {
    Level a;
    __device__ double operator()(int i) const {
        const double r = a.r[a.s.cell(i)] / (a.h * a.h);
        return r * r;
    }
};
struct LargestRest {
    Level a;
    __device__ double operator()(int i) const {
        return fabs(a.r[a.s.cell(i)]) / (a.h * a.h * a.h);
    }
    __device__ static double join(double x, double y) { return fmax(x, y); }
};
struct Total : Sum {
    const double* v;
    __device__ double operator()(int i) const { return v[i]; }
};
struct Largest {
    const double* v;
    __device__ double operator()(int i) const { return v[i]; }
    __device__ static double join(double x, double y) { return fmax(x, y); }
};

#include "flow_surface.cuh"

#include "flow_moving.cuh"

#include "flow_floating.cuh"

#include "flow_sea.cuh"

constexpr float steps[2] = {0.5695f, 1.733f};
constexpr double stages[3][2] = {{0.0, 1.0}, {0.75, 0.25}, {1.0 / 3.0, 2.0 / 3.0}};
constexpr int most = 200;

struct Owner {
    cudaStream_t stream = nullptr;
    std::vector<void*> memory;
    std::vector<Level> levels;
    std::vector<Stage> chain; // boxes in their order, then coarser tanks
    double* partial = nullptr;
    size_t partials = 0;
    int code = 0;
    bool odd = false, closed = false, waves = false;
    // Time over which the bodies still have to move, and water that their motion
    // has made and that is still to go.
    double moved = 0, excess = 0;
    Sea sea{};
    std::vector<Mover> movers;
    // For each box: the changed part, then the part and the friction of the
    // walls of each moving body.
    struct Place {
        Range dirty;
        std::vector<Range> parts;
        std::vector<double*> force;
        std::vector<size_t> room;
        bool known = false; // whether all closed cells have their sources
    };
    std::vector<Place> places;
    Twelve* loads = nullptr;
    size_t load_room = 0;
    std::vector<double> drag; // as the loads
    std::vector<Coupled> free;
    // Cells next to each free body in each box, with the room for them.
    struct Grips {
        Grip* grip = nullptr;
        size_t room = 0;
        int count = 0;
    };
    std::vector<std::vector<Grips>> grips;
    int *row_count = nullptr, *row_start = nullptr;
    size_t rows = 0;

    ~Owner() {
        for (void* p : memory) cudaFree(p);
        if (stream) cudaStreamDestroy(stream);
    }

    // After the first failure nothing else runs.
    template <class T>
    T* make(size_t count, const T* from = nullptr) {
        if (code || count == 0) return nullptr;
        void* p = nullptr;
        code = cudaMalloc(&p, count * sizeof(T));
        if (code) return nullptr;
        memory.push_back(p);
        code = from ? cudaMemcpyAsync(p, from, count * sizeof(T), cudaMemcpyHostToDevice, stream)
                    : cudaMemsetAsync(p, 0, count * sizeof(T), stream);
        return static_cast<T*>(p);
    }
    template <class F>
    void each(const F& f, int count) {
        if (code || count == 0) return;
        run<<<blocks(count), block_size, 0, stream>>>(f, count);
        code = cudaGetLastError();
    }
    // One value over the cells of all boxes.
    template <class Last, class Make>
    double over(Make make_part) {
        int used = 0;
        for (Level& a : levels) {
            const int count = a.s.cells();
            const int parts = (count + block_size * batch - 1) / (block_size * batch);
            if (!code) {
                gather<<<parts, block_size, 0, stream>>>(make_part(a), count, partial + used);
                code = cudaGetLastError();
            }
            used += parts;
        }
        double* from = partial;
        for (int count = used; count > 1;) {
            const int parts = (count + block_size * batch - 1) / (block_size * batch);
            Last last;
            last.v = from;
            if (!code) {
                gather<<<parts, block_size, 0, stream>>>(last, count, from + count);
                code = cudaGetLastError();
            }
            from += count;
            count = parts;
        }
        double value = NAN;
        if (!code) code = cudaMemcpyAsync(&value, from, sizeof value, cudaMemcpyDeviceToHost, stream);
        if (!code) code = cudaStreamSynchronize(stream);
        return code ? NAN : value;
    }
    size_t cells() const {
        size_t sum = 0;
        for (const Level& a : levels) sum += a.s.cells();
        return sum;
    }

    // Fractions of water of all boxes, and their planes.
    void exchange_water() {
        for (size_t l = levels.size(); l-- > 1;) {
            const RestrictWater f{levels[l], levels[levels[l].parent]};
            each(f, RestrictPressure{f.a, f.outer}.count());
        }
        for (Level& a : levels) {
            each(AroundBox{a, levels[a.parent]}, a.arounds);
            for (int k = 0; k < 3; ++k) each(Cover{a, k}, a.covers[k]);
            if (!places.empty()) {
                const Range r = inside(a, places[&a - levels.data()].dirty, 4);
                for (int k = 1; k <= 3; ++k) each(CoverNear{a, r, k}, r.count());
            }
            each(Beyond{a}, a.edges);
            const Planes f{a};
            each(f, f.count());
        }
    }

    // Let the densities of the present water act on the pressure.
    void load_water() {
        for (size_t l = 0; l < levels.size(); ++l) {
            Level& a = levels[l];
            for (int d = 0; d < 3; ++d) {
                each(Weigh{a, d}, a.s.faces(d));
                each(Conduct{a, chain[l], d}, a.s.faces(d));
            }
            each(Rejoin{a}, a.joints);
        }
        coarsen();
    }

    // Coefficients of the coarser grids from those of the boxes.
    void coarsen() {
        const auto merge = [&](const Stage& fine, const Stage& coarse, const Level* box) {
            for (int d = 0; d < 3; ++d) {
                Merge f{fine, coarse, d, {}, {}};
                for (int e = 0; e < 3; ++e) f.size[e] = (fine.s.n[e] + 1) / 2 + (e == d);
                for (int k = 0; k < 2; ++k) f.joined[k] = box && box->end[d][k];
                each(f, f.count());
            }
        };
        const size_t boxes = levels.size();
        for (size_t l = boxes; l-- > 1;) {
            merge(chain[l], chain[levels[l].parent], &levels[l]);
            each(Stretch{levels[l], chain[l]}, levels[l].joints);
        }
        for (size_t k = boxes; k < chain.size(); ++k)
            merge(chain[k == boxes ? 0 : k - 1], chain[k], nullptr);
        for (Stage& k : chain) each(Invert{k}, k.s.cells());
    }

    // Water next to the bodies, less what the sweeps of a time gave to it.
    double held_water(double time) {
        return over<Total>([&](const Level& a) {
            HeldWater f;
            f.a = a;
            f.r = inside(a, places[&a - levels.data()].dirty, 0);
            f.scale = time / a.h;
            return f;
        });
    }
    // Remove the water that the motion of bodies has made, as the host does.
    void even_out() {
        excess += held_water(0);
        const double loose = over<Total>([&](const Level& a) {
            LooseWater f;
            f.a = a;
            f.r = inside(a, places[&a - levels.data()].dirty, 0);
            return f;
        });
        if (!(loose > 0)) return;
        const double part = std::min(std::max(excess / loose, -0.5), 0.5);
        for (Level& a : levels) {
            const Range r = inside(a, places[&a - levels.data()].dirty, 0);
            each(EvenOut{a, r, part}, r.count());
        }
        excess -= part * loose;
    }

    // Put the moving bodies into the boxes.
    void place() {
        // Only the motion of a step may make water.
        const double time = moved;
        moved = 0;
        if (time > 0) excess -= held_water(time);
        for (size_t l = levels.size(); l-- > 0;) {
            Level& a = levels[l];
            const Place& at = places[l];
            if (at.dirty.count()) {
                const Range wide = at.dirty.wider(0, 1);
                for (int d = 0; d < 3; ++d) each(Uncover{a, d, wide}, wide.count());
                for (size_t b = 0; b < movers.size(); ++b) {
                    if (!at.parts[b].count()) continue;
                    const Range r = at.parts[b].wider(0, 1);
                    for (int d = 0; d < 3; ++d)
                        each(CoverFaces{a, movers[b], int(b) + 1, d, r}, r.count());
                }
                restrict_cover(l, wide, false);
                each(MirrorOpen{a}, a.mirrors);
                carry(l);
                for (int d = 0; d < 3; ++d) {
                    const Range r = near(a, at.dirty, d);
                    each(WeighFaces{whole(a), d, r}, r.count());
                }
                if (a.surface) make_room(l);
            }
            for (int d = 0; d < 3; ++d) each(Extend{a, d}, a.hidden[d]);
            extend(a, at);
        }
        for (size_t l = 0; l < levels.size(); ++l) {
            for (int d = 0; d < 3; ++d)
                each(Reconduct{whole(levels[l]), chain[l], d}, levels[l].s.faces(d));
            each(Rejoin{levels[l]}, levels[l].joints);
        }
        if (levels[0].surface) {
            if (time > 0) even_out();
            exchange_water();
            load_water();
        } else {
            coarsen();
        }
    }
    void restrict_cover(size_t l, const Range& wide, bool carried) {
        for (size_t k = l + 1; k < levels.size(); ++k) {
            const Level& f = levels[k];
            if (f.parent != int(l)) continue;
            for (int d = 0; d < 3; ++d) {
                int to[3];
                for (int e = 0; e < 3; ++e) to[e] = f.high[e] + (e == d);
                const Range r = wide.within(f.low, to);
                each(RestrictCover{f, levels[l], d, carried, r}, r.count());
            }
        }
    }
    // Flow that the bodies carry at their present speeds.
    void carry(size_t l) {
        const Place& at = places[l];
        for (size_t b = 0; b < movers.size(); ++b) {
            if (!at.parts[b].count()) continue;
            const Range r = at.parts[b].wider(0, 1);
            for (int d = 0; d < 3; ++d)
                each(CarryFaces{levels[l], movers[b], int(b) + 1, d, r}, r.count());
        }
        if (at.dirty.count()) restrict_cover(l, at.dirty.wider(0, 1), true);
    }

    // Find the cells next to the free bodies. The host adds up the counts of
    // the rows, so that the lists always have the same order.
    void find_grips() {
        grips.resize(free.size());
        std::vector<int> host;
        for (size_t k = 0; k < free.size(); ++k) {
            const Coupled& body = free[k];
            grips[k].resize(levels.size());
            for (size_t l = 0; l < levels.size(); ++l) {
                const Level& a = levels[l];
                Grips& list = grips[k][l];
                list.count = 0;
                const Range r = inside(a, places[l].parts[body.body], 0);
                if (!r.count()) continue;
                const int count = r.size[1] * r.size[2];
                if (size_t(count) > rows) {
                    rows = size_t(count) * 3 / 2;
                    row_count = make<int>(rows);
                    row_start = make<int>(rows);
                }
                FindGrips f{a, body.body + 1, {}, r, row_count, nullptr, nullptr};
                std::copy(body.center, body.center + 3, f.center);
                each(f, count);
                host.resize(count);
                if (!code)
                    code = cudaMemcpyAsync(host.data(), row_count, count * sizeof(int),
                                           cudaMemcpyDeviceToHost, stream);
                if (!code) code = cudaStreamSynchronize(stream);
                if (code) return;
                int sum = 0;
                for (int& v : host) {
                    const int own = v;
                    v = sum;
                    sum += own;
                }
                if (sum == 0) continue;
                if (size_t(sum) > list.room) {
                    list.room = size_t(sum) * 3 / 2;
                    list.grip = make<Grip>(list.room);
                }
                if (!code)
                    code = cudaMemcpyAsync(row_start, host.data(), count * sizeof(int),
                                           cudaMemcpyHostToDevice, stream);
                // The host memory must stay as it is until the copy is done.
                if (!code) code = cudaStreamSynchronize(stream);
                f.starts = row_start;
                f.out = list.grip;
                each(f, count);
                list.count = sum;
            }
        }
    }
    // Six sums over the cells next to a free body.
    template <class Make>
    void gather_grips(size_t k, Make make_part, double* out) {
        std::fill(out, out + 6, 0.0);
        std::vector<Twelve> host;
        for (size_t l = 0; l < levels.size() && !code; ++l) {
            const Grips& list = grips[k][l];
            if (!list.count) continue;
            const int parts = (list.count + block_size * batch - 1) / (block_size * batch);
            if (size_t(parts) > load_room) {
                load_room = parts * 3 / 2;
                loads = make<Twelve>(load_room);
            }
            if (code) return;
            gather_loads<<<parts, block_size, 0, stream>>>(make_part(levels[l], list.grip),
                                                           list.count, loads);
            code = cudaGetLastError();
            host.resize(parts);
            if (!code)
                code = cudaMemcpyAsync(host.data(), loads, parts * sizeof(Twelve),
                                       cudaMemcpyDeviceToHost, stream);
            if (!code) code = cudaStreamSynchronize(stream);
            for (const Twelve& part : host)
                for (int n = 0; n < 6; ++n) out[n] += part.v[n];
        }
    }
    // What the directions of the pressure do through the free bodies.
    void apply_grips() {
        for (size_t k = 0; k < free.size(); ++k) {
            double push[6], speed[6];
            const auto part = [](const Level& a, const Grip* g) { return GatherGrips{g, a.d}; };
            gather_grips(k, part, push);
            for (int a = 0; a < 6; ++a) {
                speed[a] = 0;
                for (int b = 0; b < 6; ++b) speed[a] += free[k].gain[6 * a + b] * push[b];
            }
            for (size_t l = 0; l < levels.size(); ++l) {
                AddGrips f{grips[k][l].grip, levels[l].q, {}};
                std::copy(speed, speed + 6, f.speed);
                each(f, grips[k][l].count);
            }
        }
    }
    // Let the bodies take their new speeds.
    void follow() {
        if (free.empty()) return;
        for (const Coupled& k : free) {
            Mover& m = movers[k.body];
            for (int d = 0; d < 3; ++d) {
                const int e = (d + 1) % 3, f = (d + 2) % 3;
                m.spin[d] = k.speed[3 + d];
                m.velocity[d] = k.speed[d] + k.speed[3 + e] * (m.place[f] - k.center[f]) -
                                k.speed[3 + f] * (m.place[e] - k.center[e]);
            }
        }
        for (size_t l = levels.size(); l-- > 0;) carry(l);
    }

    // A box with the factors for a fluid of the density of water.
    static Level whole(Level a) {
        for (int d = 0; a.surface && d < 3; ++d) {
            a.give[d] = a.water_give[d];
            a.light[d] = a.water_light[d];
        }
        return a;
    }
    // A part of a box and some cells around it, without those outside.
    static Range inside(const Level& a, const Range& part, int more) {
        const int from[3] = {0, 0, 0};
        if (!part.count()) return Range{};
        return part.wider(more, more).within(from, a.s.n);
    }
    // Room for the water next to the bodies, and the sources of closed cells.
    void make_room(size_t l) {
        Level& a = levels[l];
        Place& at = places[l];
        const Range r = inside(a, at.dirty, 1);
        if (at.known) each(PackWater{a, r}, r.count());
        each(TakeVolume{a, r}, r.count());
        for (size_t b = 0; b < movers.size(); ++b) {
            const Range part = inside(a, at.parts[b], 0);
            each(FillVolume{a, movers[b], part}, part.count());
        }
        each(FindRoom{a, r}, r.count());
        for (size_t k = l + 1; k < levels.size(); ++k) {
            const Level& f = levels[k];
            if (f.parent != int(l)) continue;
            const Range under = r.within(f.low, f.high);
            each(RestrictRoom{f, a, under}, under.count());
        }
        if (at.known) {
            each(UnpackWater{a, r}, r.count());
            each(Inherit{a, r}, r.count());
        }
        const int first[3] = {0, 0, 0};
        Range near = inside(a, at.dirty, 4);
        if (!at.known)
            for (int d = 0; d < 3; ++d) {
                near.low[d] = first[d];
                near.size[d] = a.s.n[d];
            }
        at.known = true;
        for (int k = 0; k <= 3; ++k) each(FindHidden{a, near, k}, near.count());
    }
    // Faces whose mass or speed the bodies change.
    static Range near(const Level& a, const Range& dirty, int d) {
        const int from[3] = {0, 0, 0};
        int to[3];
        for (int e = 0; e < 3; ++e) to[e] = a.s.n[e] + (e == d);
        return dirty.wider(1, 2).within(from, to);
    }
    void extend(const Level& a, const Place& at) {
        if (!at.dirty.count()) return;
        for (int d = 0; d < 3; ++d) {
            const Range r = near(a, at.dirty, d);
            each(ExtendNear{a, d, r}, r.count());
        }
    }
    void skin_friction(double nu) {
        for (size_t l = 0; l < places.size(); ++l)
            for (size_t b = 0; b < movers.size(); ++b) {
                const Range& r = places[l].parts[b];
                each(SkinFriction{levels[l], movers[b], r, nu, places[l].force[b]}, r.count());
            }
    }
    void skin_slow(size_t l, double dt) {
        if (places.empty()) return;
        Level& a = levels[l];
        for (size_t b = 0; b < movers.size(); ++b) {
            const Range& cells = places[l].parts[b];
            for (int d = 0; d < 3; ++d) {
                const int from[3] = {0, 0, 0};
                int to[3];
                for (int e = 0; e < 3; ++e) to[e] = a.s.n[e] + (e == d);
                const Range r = cells.wider(0, 1).within(from, to);
                each(SkinSlow{a, d, cells, r, dt, places[l].force[b]}, r.count());
            }
        }
    }
    // Twelve values for each moving body. Water adds the friction of the start.
    int skin_loads(double* out) {
        const bool water = levels[0].surface;
        gather_skin(out, !water, true);
        if (water)
            for (size_t k = 0; k < drag.size(); ++k) out[k] += drag[k];
        return code;
    }
    void gather_skin(double* out, bool rubbed, bool pressed) {
        std::vector<Twelve> host;
        for (size_t b = 0; b < movers.size(); ++b) {
            std::fill(out + 12 * b, out + 12 * (b + 1), 0.0);
            for (size_t l = 0; l < levels.size() && !code; ++l) {
                const Range& r = places[l].parts[b];
                const int count = r.count();
                if (!count) continue;
                const int parts = (count + block_size * batch - 1) / (block_size * batch);
                gather_loads<<<parts, block_size, 0, stream>>>(
                    SkinLoad{levels[l], movers[b], r, rubbed ? places[l].force[b] : nullptr,
                             pressed},
                    count, loads);
                code = cudaGetLastError();
                host.resize(parts);
                if (!code)
                    code = cudaMemcpyAsync(host.data(), loads, parts * sizeof(Twelve),
                                           cudaMemcpyDeviceToHost, stream);
                if (!code) code = cudaStreamSynchronize(stream);
                for (const Twelve& part : host)
                    for (int k = 0; k < 12; ++k) out[12 * b + k] += part.v[k];
            }
        }
    }

    void exchange() {
        for (size_t l = levels.size(); l-- > 1;)
            for (int d = 0; d < 3; ++d) {
                const Restrict f{levels[l], levels[levels[l].parent], d};
                each(f, f.count());
            }
        for (Level& a : levels) {
            for (int d = 0; d < 3; ++d) {
                each(Surround{a, levels[a.parent], d}, a.ghosts[d]);
                each(Extend{a, d}, a.hidden[d]);
            }
            if (!places.empty()) extend(a, places[&a - levels.data()]);
            each(Outside{a}, a.copies);
            if (waves && sea.count && a.inlet)
                for (int d = 0; d < 3; ++d) {
                    const Enter f{a, sea, d};
                    each(f, f.count());
                }
        }
    }

    void smooth(Stage& k, float step) {
        each(Smooth{k, step}, k.s.cells());
        std::swap(k.x, k.t);
    }
    void descend(Stage& k, const Stage& next, const Level* box) {
        if (box) each(RefineJoints{*box, k, next, true}, box->joints);
        each(Start{k, steps[0]}, k.s.cells());
        smooth(k, steps[1]);
        each(Rest{k}, k.s.cells());
        const Coarsen f{k, next};
        each(f, f.count());
        if (box) each(CoarsenJoints{*box, k, next}, box->joints);
    }
    void ascend(Stage& k, const Stage& next, const Level* box) {
        each(Refine{k, next}, k.s.cells());
        if (box) each(RefineJoints{*box, k, next, false}, box->joints);
        smooth(k, steps[1]);
        smooth(k, steps[0]);
    }
    void cycle() {
        const int boxes = int(levels.size()), count = int(chain.size());
        for (int l = 0; l < boxes; ++l) each(Load{levels[l], chain[l]}, levels[l].s.cells());
        for (int l = boxes - 1; l > 0; --l)
            descend(chain[l], chain[levels[l].parent], &levels[l]);
        std::vector<int> tank{0};
        for (int k = boxes; k < count; ++k) tank.push_back(k);
        const int last = int(tank.size()) - 1;
        for (int k = 0; k < last; ++k) descend(chain[tank[k]], chain[tank[k + 1]], nullptr);
        Stage& end = chain[tank[last]];
        each(Start{end, steps[0]}, end.s.cells());
        for (int k = 0; k < 8; ++k) {
            smooth(end, steps[1]);
            smooth(end, steps[0]);
        }
        smooth(end, steps[1]);
        for (int k = last - 1; k >= 0; --k) ascend(chain[tank[k]], chain[tank[k + 1]], nullptr);
        for (int l = 1; l < boxes; ++l) ascend(chain[l], chain[levels[l].parent], &levels[l]);
    }

    double norm() {
        const double sum = over<Total>([](const Level& a) {
            RestSquared f;
            f.a = a;
            return f;
        });
        return sqrt(sum / double(cells()));
    }

    // Number of iterations, or -1 without an answer.
    int project(double tolerance, double speed, double& rest) {
        for (Level& a : levels) each(NetFlow{a}, a.s.cells());
        for (size_t l = 1; l < levels.size(); ++l) {
            const Exclude f{levels[l], levels[levels[l].parent]};
            each(f, RestrictPressure{f.a, f.outer}.count());
        }
        const double target = tolerance * speed;
        double rz = 0;
        int iterations = 0;
        rest = norm();
        for (; !code && !(rest <= target); ++iterations) {
            if (iterations == most || !std::isfinite(rest)) return -1;
            cycle();
            size_t l = 0;
            const double now = over<Total>([&](const Level& a) {
                RestTimesCorrection f;
                f.a = a;
                f.k = chain[l++];
                return f;
            });
            const double beta = iterations == 0 ? 0.0 : now / rz;
            rz = now;
            for (size_t k = 0; k < levels.size(); ++k)
                each(Direction{levels[k], chain[k], beta}, levels[k].s.cells());
            for (Level& a : levels) each(Apply{a}, a.s.cells());
            for (Level& a : levels)
                for (int d = 0; d < 3; ++d) {
                    const int first = d ? a.joint_end[d - 1] : 0;
                    each(ApplyJoints{a, levels[a.parent], first}, a.joint_end[d] - first);
                }
            apply_grips();
            const double alpha = rz / over<Total>([](const Level& a) {
                DirectionTimesFlow f;
                f.a = a;
                return f;
            });
            for (Level& a : levels) each(Correct{a, alpha}, a.s.cells());
            rest = norm();
        }
        rest /= target;
        for (Level& a : levels)
            for (int d = 0; d < 3; ++d) each(Push{a, d}, a.s.faces(d));
        for (Level& a : levels) each(PushJoints{a, levels[a.parent]}, a.joints);
        exchange();
        return iterations;
    }

    // One step with water and air. Takes the same settings. Bodies move
    // between its two parts.
    int start_water(const double* set, double* report) {
        const double nu = set[1];
        for (Level& a : levels) each(KeepFlow{a}, int(a.s.values()));
        for (Level& a : levels) each(Widen{a, levels[a.parent]}, a.joints);
        for (Level& a : levels) {
            each(Viscosity{a, 0.0, set[2]}, a.s.cells());
            each(MixViscosity{a, nu}, int(a.s.values()));
        }
        const double fastest = over<Largest>([](const Level& a) { return WaterRate{a}; });
        // The same as `split` on the host.
        const double limit = std::min(0.5 * set[3] / fastest, set[8]), behind = set[7];
        const double dt = std::min({set[5], limit, std::max(2.0 * (limit - behind), 0.5 * limit)});
        report[0] = dt;
        report[6] = moved = std::min(behind + 0.5 * dt, limit);
        if (code || !(dt > 0)) return code ? code : -1;
        if (waves && sea.count)
            for (Level& a : levels) each(Raise{a, sea, set[6] + 0.5 * dt}, a.edges);
        for (Level& a : levels) each(Friction{a, nu}, a.walls);
        skin_friction(nu);
        if (!movers.empty()) {
            drag.resize(12 * movers.size());
            gather_skin(drag.data(), true, false);
        }
        for (Level& a : levels) {
            for (int d = 0; d < 3; ++d) each(Rub{a, d, dt}, a.s.faces(d));
            for (int d = 0; d < 3; ++d) {
                std::swap(a.u[d], a.next[d]);
                each(Slow{a, d, dt}, a.slowed[d]);
            }
            skin_slow(&a - levels.data(), dt);
        }
        exchange();
        odd = !odd;
        for (int k = 0; k < 3; ++k) {
            const int e = k == 0 ? 2 : (k == 1) == odd ? 0 : 1;
            for (Level& a : levels) {
                const Wet f{a, e, moved};
                each(f, f.count());
            }
            for (size_t l = levels.size(); l-- > 1;) {
                const Level &a = levels[l], &outer = levels[a.parent];
                each(RestrictWet{a, outer, e}, Restrict{a, outer, e}.count());
            }
            for (Level& a : levels) {
                std::swap(a.f, a.last);
                each(Sweep{a, e, moved}, a.s.cells());
            }
            exchange_water();
            for (Level& a : levels) each(Widen{a, levels[a.parent]}, a.joints);
            for (Level& a : levels)
                for (int d = 0; d < 3; ++d) {
                    const CarryFlux f{a, d, e, moved};
                    each(f, f.count());
                    each(Carry{a, d, e, moved}, a.s.faces(d));
                }
            for (Level& a : levels)
                for (int d = 0; d < 3; ++d) std::swap(a.u[d], a.next[d]);
            exchange();
        }
        return code;
    }
    int finish_water(const double* set, double* report) {
        const double speed = set[0], dt = report[0];
        // Moving bodies have done this at their new places.
        if (movers.empty()) load_water();
        sea.now = set[6] + dt;
        find_grips();
        for (size_t k = 0; k < free.size(); ++k) {
            double push[6];
            const auto part = [](const Level& a, const Grip* g) { return GatherWhole{a, g}; };
            gather_grips(k, part, push);
            free[k].slow(push, dt);
        }
        follow();
        if (waves)
            for (Level& a : levels)
                for (int d = 0; d < 3; ++d) each(Ease{a, sea, d, dt}, a.s.faces(d));
        for (Level& a : levels) {
            for (int d = 0; d < 3; ++d) each(PushWater{a, d, dt}, a.s.faces(d));
            each(PushWaterJoints{a, levels[a.parent], dt}, a.joints);
        }
        exchange();
        const int iterations = project(set[4], speed, report[5]);
        if (iterations < 0 && !code) return -1;
        report[1] = iterations;
        for (size_t k = 0; k < free.size(); ++k) {
            double push[6];
            const auto part = [](const Level& a, const Grip* g) { return GatherGrips{g, a.phi}; };
            gather_grips(k, part, push);
            free[k].slow(push, 1.0);
        }
        follow();
        for (Level& a : levels) each(AddPressure{a, 1.0 / dt}, a.s.cells());
        if (closed) {
            // Only differences count, so keep the last corner at zero.
            each(TakeLast{levels[0], partial}, 1);
            for (Level& a : levels) each(Lower{a, partial}, a.s.cells());
        }
        for (size_t l = levels.size(); l-- > 1;) {
            const RestrictPressure f{levels[l], levels[levels[l].parent]};
            each(f, f.count());
        }
        report[4] = over<Largest>([](const Level& a) { return LargestRest{a}; });
        return code;
    }

    // Settings are speed, viscosity, eddy constant, Courant number, tolerance,
    // the longest step and the time before it. The report holds the step, the
    // iterations, the largest net flow and the rest of a pressure that did not
    // converge.
    int step(const double* set, double* report) {
        if (int failed = start(set, report)) return failed;
        return finish(set, report);
    }
    // Find the length of a step.
    int start(const double* set, double* report) {
        if (levels[0].surface) return start_water(set, report);
        const double nu = set[1];
        for (Level& a : levels) {
            for (int d = 0; d < 3; ++d)
                if (!code)
                    code = cudaMemcpyAsync(a.old[d], a.u[d], a.s.values() * sizeof(double),
                                           cudaMemcpyDeviceToDevice, stream);
            each(Viscosity{a, nu, set[2]}, a.s.cells());
        }
        const double fastest = over<Largest>([](const Level& a) { return Rate{a}; });
        const double dt = std::min(set[5], set[3] / fastest);
        report[0] = report[6] = dt;
        return code || dt > 0 ? code : -1;
    }
    int finish(const double* set, double* report) {
        if (levels[0].surface) return finish_water(set, report);
        const double speed = set[0], nu = set[1], dt = report[0];
        for (int stage = 0; stage < 3; ++stage) {
            const double start = stages[stage][0], moved = stages[stage][1];
            for (Level& a : levels) each(Friction{a, nu}, a.walls);
            skin_friction(nu);
            for (Level& a : levels) {
                for (int d = 0; d < 3; ++d) each(Advance{a, d, dt, start, moved}, a.s.faces(d));
                each(JoinPressure{a, levels[a.parent], moved * dt}, a.joints);
            }
            for (Level& a : levels) {
                for (int d = 0; d < 3; ++d) {
                    std::swap(a.u[d], a.next[d]);
                    each(Slow{a, d, moved * dt}, a.slowed[d]);
                }
                skin_slow(&a - levels.data(), moved * dt);
            }
            exchange();
            const int iterations =
                project(stage == 2 ? set[4] : 10.0 * set[4], speed, report[5]);
            if (iterations < 0 && !code) return -1;
            report[1 + stage] = iterations;
            if (!movers.empty()) {
                const double part[3] = {1.0 / 6.0, 2.0 / 3.0, 1.0};
                for (Level& a : levels) {
                    each(AddStage{a, part[stage] / dt, stage == 0}, a.s.cells());
                    if (stage == 2) each(TakeMean{a}, a.s.cells());
                }
            } else if (stage == 2) {
                for (Level& a : levels) each(AddPressure{a, 1.0 / (moved * dt)}, a.s.cells());
            }
        }
        for (size_t l = levels.size(); l-- > 1;) {
            const RestrictPressure f{levels[l], levels[levels[l].parent]};
            each(f, f.count());
        }
        report[4] = over<Largest>([](const Level& a) { return LargestRest{a}; });
        return code;
    }
};
} // namespace flow

using FlowOwner = flow::Owner;

// Report the first failure once, and leave the owner usable.
static int flow_done(FlowOwner* owner) {
    const int done = cudaStreamSynchronize(owner->stream);
    const int code = owner->code ? owner->code : done;
    return code;
}

extern "C" int rheon_flow_create(int levels, FlowOwner** out) {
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
    std::unique_ptr<FlowOwner> owner(new (std::nothrow) FlowOwner);
    if (!owner) return cudaErrorMemoryAllocation;
    if (int code = cudaStreamCreateWithFlags(&owner->stream, cudaStreamNonBlocking)) return code;
    owner->levels.reserve(levels);
    *out = owner.release();
    return 0;
}

// Integers are the cells, the parent, and the low and high ends in it. Fields
// are openings, give, light, speeds and conductances by axis, then pressure.
extern "C" int rheon_flow_level(FlowOwner* owner, const int* integers, double h,
                                const double* turn, const double* const* fields) {
    DeviceScope scope(0);
    if (scope.status) return scope.status;
    flow::Level a{};
    a.s.set(integers);
    a.parent = integers[3];
    a.h = h;
    a.turn = turn[0];
    a.arm[0] = turn[1];
    a.arm[1] = turn[2];
    const size_t size = a.s.values();
    for (int d = 0; d < 3; ++d) {
        a.low[d] = integers[4 + d];
        a.high[d] = integers[7 + d];
        a.open[d] = owner->make(size, fields[d]);
        a.give[d] = owner->make(size, fields[3 + d]);
        a.light[d] = owner->make(size, fields[6 + d]);
        a.u[d] = owner->make(size, fields[9 + d]);
        a.c[d] = owner->make(size, fields[12 + d]);
        a.old[d] = owner->make<double>(size);
        a.next[d] = owner->make<double>(size);
    }
    a.p = owner->make(size, fields[15]);
    for (double** v : {&a.nu, &a.phi, &a.r, &a.d, &a.q}) *v = owner->make<double>(size);
    if (!owner->code) {
        // Cells around the box keep the viscosity of the fluid.
        owner->code = cudaMemcpyAsync(a.nu, fields[16], size * sizeof(double),
                                      cudaMemcpyHostToDevice, owner->stream);
    }
    owner->levels.push_back(a);
    return flow_done(owner);
}

// Sparse parts of the last box. Counts are joints and their ends by axis,
// then walls and cells for the load, copies, and by axis ghosts, hidden
// faces with their sources, and slowed faces with their entries.
extern "C" int rheon_flow_lists(FlowOwner* owner, const int* counts, const flow::Joint* joints,
                                const flow::Wall* walls, const int* push,
                                const flow::Copy* copies, const int* const* integers,
                                const double* const* parts) {
    DeviceScope scope(0);
    if (scope.status) return scope.status;
    flow::Level& a = owner->levels.back();
    a.joints = counts[0];
    a.walls = counts[4];
    a.pushes = counts[5];
    a.copies = counts[6];
    a.joint = owner->make(a.joints, joints);
    a.wall = owner->make(a.walls, walls);
    a.force = owner->make<double>(3 * size_t(a.walls));
    a.push = owner->make(a.pushes, push);
    a.pushed = owner->make<double>(a.pushes);
    a.copy = owner->make(a.copies, copies);
    for (int d = 0; d < 3; ++d) {
        a.joint_end[d] = counts[1 + d];
        const int* n = counts + 7 + 5 * d;
        const int* const* v = integers + 7 * d;
        a.ghosts[d] = n[0];
        a.hidden[d] = n[1];
        a.slowed[d] = n[3];
        a.ghost[d] = owner->make(n[0], v[0]);
        a.hidden_face[d] = owner->make(n[1], v[1]);
        a.hidden_end[d] = owner->make(size_t(n[1]) + 1, v[2]);
        a.hidden_from[d] = owner->make(n[2], v[3]);
        a.slowed_face[d] = owner->make(n[3], v[4]);
        a.slowed_end[d] = owner->make(size_t(n[3]) + 1, v[5]);
        a.slowed_wall[d] = owner->make(n[4], v[6]);
        a.slowed_part[d] = owner->make(n[4], parts[d]);
    }
    return flow_done(owner);
}

// Water and air of the last box. Numbers are the density and the viscosity of
// the air, gravity, and the height of the lowest cells. Counts are cells
// around the box, three layers of closed cells, and cells beyond walls, then
// whether each end touches the parent and whether the tank is closed. Fields
// are the fractions, the room, and give and light by axis for water.
extern "C" int rheon_flow_water(FlowOwner* owner, const double* numbers, const int* counts,
                                const double* const* fields, const flow::Around* around,
                                const int* const* covers, const flow::Edge* edges) {
    DeviceScope scope(0);
    if (scope.status) return scope.status;
    flow::Level& a = owner->levels.back();
    a.surface = true;
    a.air = numbers[0];
    a.air_nu = numbers[1];
    a.gravity = numbers[2];
    a.base = numbers[3];
    const size_t size = a.s.values();
    a.f = owner->make(size, fields[0]);
    a.last = owner->make(size, fields[0]);
    a.room = owner->make(size, fields[1]);
    for (double** v : {&a.full, &a.plane, &a.carried}) *v = owner->make<double>(size);
    for (int d = 0; d < 3; ++d) {
        a.water_give[d] = owner->make(size, fields[2 + d]);
        a.water_light[d] = owner->make(size, fields[5 + d]);
        for (double** v : {&a.normal[d], &a.wet[d], &a.jump[d]}) *v = owner->make<double>(size);
        a.covers[d] = counts[1 + d];
        a.cover[d] = owner->make(2 * size_t(counts[1 + d]), covers[d]);
        for (int k = 0; k < 2; ++k) a.end[d][k] = counts[5 + 2 * d + k] != 0;
    }
    a.arounds = counts[0];
    a.edges = counts[4];
    a.around = owner->make(a.arounds, around);
    a.edge = owner->make(a.edges, edges);
    owner->closed = counts[11] != 0;
    return flow_done(owner);
}

// Waves and zones of the tank. Integers are the number of waves and, for each
// box, whether the water enters it at the low end of X. Numbers are depth,
// level, stream, ends, zones and pulls by axis, then the origin of each box.
extern "C" int rheon_flow_sea(FlowOwner* owner, const int* integers, const double* numbers,
                              const flow::SeaPart* parts) {
    DeviceScope scope(0);
    if (scope.status) return scope.status;
    flow::Sea& sea = owner->sea;
    sea.count = integers[0];
    sea.part = owner->make(sea.count, parts);
    sea.depth = numbers[0];
    sea.level = numbers[1];
    sea.stream = numbers[2];
    for (int k = 0; k < 4; ++k) {
        sea.ends[k / 2][k % 2] = numbers[3 + k];
        sea.zones[k / 2][k % 2] = numbers[7 + k];
        sea.pulls[k / 2][k % 2] = numbers[11 + k];
    }
    for (size_t l = 0; l < owner->levels.size(); ++l) {
        owner->levels[l].inlet = integers[1 + l] != 0;
        std::copy(numbers + 15 + 3 * l, numbers + 18 + 3 * l, owner->levels[l].origin);
    }
    owner->waves = true;
    return flow_done(owner);
}

extern "C" int rheon_flow_stage(FlowOwner* owner, const int* integers, const float* const* fields) {
    DeviceScope scope(0);
    if (scope.status) return scope.status;
    flow::Stage k{};
    k.s.set(integers);
    const size_t size = k.s.values();
    for (int d = 0; d < 3; ++d) {
        k.low[d] = integers[3 + d];
        k.c[d] = owner->make(size, fields[d]);
    }
    k.inverse = owner->make(size, fields[3]);
    for (float** v : {&k.x, &k.b, &k.t}) *v = owner->make<float>(size);
    owner->chain.push_back(k);
    return flow_done(owner);
}

// Room for the sums, after all boxes.
extern "C" int rheon_flow_ready(FlowOwner* owner) {
    DeviceScope scope(0);
    if (scope.status) return scope.status;
    const size_t each = block_size * flow::batch;
    size_t size = 64;
    for (const flow::Level& a : owner->levels) size += 2 * (a.s.cells() / each + 1);
    owner->partial = owner->make<double>(size);
    if (!owner->code && owner->levels[0].surface) owner->exchange_water();
    return flow_done(owner);
}

// Let bodies move through the boxes. Integers of each box are, for both ends
// of each axis, whether it is a wall that lets the fluid slip, has given
// speeds or touches the parent, then the numbers of its mirrored faces and of
// the boxes inside of it. Each body has room for its walls in each box.
extern "C" int rheon_flow_movers(FlowOwner* owner, int count, const int* sizes,
                                 const double* frames, const float* const* values,
                                 const double* origins, const int* integers,
                                 const int* const* lists, const int* rooms,
                                 const double* const* volumes) {
    DeviceScope scope(0);
    if (scope.status) return scope.status;
    size_t most = 0;
    for (size_t l = 0; l < owner->levels.size(); ++l) {
        flow::Level& a = owner->levels[l];
        const int* n = integers + 20 * l;
        const size_t size = a.s.values();
        a.moving = true;
        for (int d = 0; d < 3; ++d) {
            a.origin[d] = origins[3 * l + d];
            for (int k = 0; k < 2; ++k) {
                a.slip[d][k] = n[6 * d + 3 * k] != 0;
                a.shut[d][k] = n[6 * d + 3 * k + 1] != 0;
                a.end[d][k] = n[6 * d + 3 * k + 2] != 0;
            }
            a.carry[d] = owner->make<double>(size);
            a.owner[d] = owner->make<unsigned char>(size);
            a.base_open[d] = owner->make<double>(size);
            a.base_light[d] = owner->make<double>(size);
            const auto copy = [&](double* to, const double* from) {
                if (!owner->code)
                    owner->code = cudaMemcpyAsync(to, from, size * sizeof(double),
                                                  cudaMemcpyDeviceToDevice, owner->stream);
            };
            copy(a.base_open[d], a.open[d]);
            copy(a.base_light[d], a.surface ? a.water_light[d] : a.light[d]);
        }
        if (a.surface) {
            a.volume = owner->make(size, volumes[l]);
            a.source = owner->make<unsigned char>(size);
        }
        a.mean = owner->make<double>(size);
        a.mirrors = n[18];
        a.unders = n[19];
        a.mirror = owner->make(3 * size_t(a.mirrors), lists[2 * l]);
        a.under = owner->make(6 * size_t(a.unders), lists[2 * l + 1]);
        FlowOwner::Place at{};
        for (int b = 0; b < count; ++b) {
            const size_t room = rooms[l * count + b];
            at.parts.push_back({});
            at.room.push_back(room);
            at.force.push_back(owner->make<double>(3 * room));
            most = std::max(most, room);
        }
        owner->places.push_back(at);
    }
    for (size_t l = 0; l < owner->levels.size(); ++l) {
        // Only the kids themselves are of use there, without their own ones.
        std::vector<flow::Level> kids;
        for (const flow::Level& a : owner->levels)
            if (&a != &owner->levels[0] && a.parent == int(l)) kids.push_back(a);
        owner->levels[l].kids = owner->make(kids.size(), kids.data());
        if (!owner->code) owner->code = cudaStreamSynchronize(owner->stream);
    }
    for (int b = 0; b < count; ++b) {
        flow::Mover m{};
        for (int d = 0; d < 3; ++d) {
            m.n[d] = sizes[3 * b + d];
            m.low[d] = frames[4 * b + d];
        }
        m.h = frames[4 * b + 3];
        m.values = owner->make(size_t(m.n[0]) * m.n[1] * m.n[2], values[b]);
        owner->movers.push_back(m);
    }
    owner->load_room = most / (block_size * flow::batch) + 1;
    owner->loads = owner->make<flow::Twelve>(owner->load_room);
    return flow_done(owner);
}

// Put the bodies at new places. Each body has its rotation, place, velocity
// and spin. Each box has the first cells and the sizes of the changed part
// and of the part of each body.
extern "C" int rheon_flow_place(FlowOwner* owner, const double* poses, const int* ranges) {
    DeviceScope scope(0);
    if (scope.status) return scope.status;
    for (flow::Mover& m : owner->movers) {
        std::copy(poses, poses + 9, m.turn);
        for (int d = 0; d < 3; ++d) {
            m.place[d] = poses[9 + d];
            m.velocity[d] = poses[12 + d];
            m.spin[d] = poses[15 + d];
        }
        poses += 18;
    }
    const auto next = [&] {
        flow::Range r;
        for (int d = 0; d < 3; ++d) {
            r.low[d] = ranges[d];
            r.size[d] = ranges[3 + d];
        }
        ranges += 6;
        return r;
    };
    for (FlowOwner::Place& at : owner->places) {
        at.dirty = next();
        for (size_t b = 0; b < at.parts.size(); ++b) {
            at.parts[b] = next();
            if (size_t(at.parts[b].count()) > at.room[b]) return -4;
        }
    }
    owner->place();
    return flow_done(owner);
}

// The first part of a step finds its length, so that the host can move the
// bodies before the second part.
// With water the friction has then acted. Its loads are as those of a step.
extern "C" int rheon_flow_start(FlowOwner* owner, const double* settings, double* report,
                                double* drag) {
    DeviceScope scope(0);
    if (scope.status) return scope.status;
    const int code = owner->start(settings, report), done = flow_done(owner);
    std::copy(owner->drag.begin(), owner->drag.end(), drag);
    return code ? code : done;
}

// Forces hold three values for each wall, box by box, and pressures one for
// each cell of the load. Loads hold twelve values for each moving body.
// The water moves some of these bodies. Each of them has 45 values: its center,
// its six speeds without the force of the pressure, and their change for this
// force. The speeds at the end of the step replace the first ones.
extern "C" int rheon_flow_step(FlowOwner* owner, const double* settings, double* report,
                               double* forces, double* pressures, double* loads, int count,
                               const int* bodies, double* values) {
    DeviceScope scope(0);
    if (scope.status) return scope.status;
    owner->free.clear();
    for (int k = 0; k < count; ++k) {
        flow::Coupled body{};
        body.body = bodies[k];
        const double* v = values + 45 * k;
        std::copy(v, v + 3, body.center);
        std::copy(v + 3, v + 9, body.speed);
        std::copy(v + 9, v + 45, body.gain);
        owner->free.push_back(body);
    }
    // With moving bodies the report already holds the length of the step.
    const bool moving = !owner->movers.empty();
    int code = moving ? owner->finish(settings, report) : owner->step(settings, report);
    if (moving && !code) code = owner->skin_loads(loads);
    for (int k = 0; k < count; ++k)
        std::copy(owner->free[k].speed, owner->free[k].speed + 6, values + 45 * k + 3);
    for (const flow::Level& a : owner->levels) {
        if (code) break;
        if (a.surface)
            owner->each(flow::PickWhole{a}, a.pushes);
        else
            owner->each(flow::Pick{a}, a.pushes);
        code = owner->code;
        if (!code && a.walls)
            code = cudaMemcpyAsync(forces, a.force, 3 * size_t(a.walls) * sizeof(double),
                                   cudaMemcpyDeviceToHost, owner->stream);
        if (!code && a.pushes)
            code = cudaMemcpyAsync(pressures, a.pushed, a.pushes * sizeof(double),
                                   cudaMemcpyDeviceToHost, owner->stream);
        forces += 3 * size_t(a.walls);
        pressures += a.pushes;
    }
    const int done = flow_done(owner);
    return code ? code : done;
}

extern "C" int rheon_flow_read(FlowOwner* owner, int level, double* const* speeds,
                               double* pressure) {
    DeviceScope scope(0);
    if (scope.status) return scope.status;
    const flow::Level& a = owner->levels[level];
    const size_t bytes = a.s.values() * sizeof(double);
    int code = owner->code;
    for (int d = 0; d < 3 && !code; ++d)
        code = cudaMemcpyAsync(speeds[d], a.u[d], bytes, cudaMemcpyDeviceToHost, owner->stream);
    if (!code)
        code = cudaMemcpyAsync(pressure, a.p, bytes, cudaMemcpyDeviceToHost, owner->stream);
    const int done = flow_done(owner);
    return code ? code : done;
}

extern "C" int rheon_flow_read_water(FlowOwner* owner, int level, double* fractions) {
    DeviceScope scope(0);
    if (scope.status) return scope.status;
    const flow::Level& a = owner->levels[level];
    int code = owner->code;
    if (!code)
        code = cudaMemcpyAsync(fractions, a.f, a.s.values() * sizeof(double),
                               cudaMemcpyDeviceToHost, owner->stream);
    const int done = flow_done(owner);
    return code ? code : done;
}

extern "C" void rheon_flow_destroy(FlowOwner* owner) {
    DeviceScope scope(0);
    delete owner;
}
