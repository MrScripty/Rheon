// Bodies that move through the boxes. Mirrors src/voxel_flow/moving.rs: each
// step finds the openings, the walls and the loads from the distance to each
// body, without lists from the host.

struct Mover {
    int n[3];
    double low[3], h;
    const float* values;
    // Rotation by rows and place of the mesh, and speeds of its origin.
    double turn[9], place[3], velocity[3], spin[3];

    __device__ double distance(const double* x) const {
        double arm[3], part[3], beyond = 0;
        int base[3];
        for (int d = 0; d < 3; ++d) arm[d] = x[d] - place[d];
        for (int e = 0; e < 3; ++e) {
            const double own = turn[e] * arm[0] + turn[3 + e] * arm[1] + turn[6 + e] * arm[2];
            const double y = (own - low[e]) / h, inner = fmin(fmax(y, 0.0), double(n[e] - 1));
            beyond += (y - inner) * (y - inner);
            base[e] = min(int(inner), n[e] - 2);
            part[e] = inner - base[e];
        }
        const float* v = values + base[0] + size_t(n[0]) * (base[1] + size_t(n[1]) * base[2]);
        const size_t row = n[0], plane = size_t(n[0]) * n[1];
        double side[2];
        for (int k = 0; k < 2; ++k) {
            double line[2];
            for (int j = 0; j < 2; ++j) {
                const float* p = v + j * row + k * plane;
                line[j] = double(p[0]) + part[0] * (double(p[1]) - double(p[0]));
            }
            side[k] = line[0] + part[1] * (line[1] - line[0]);
        }
        return side[0] + part[2] * (side[1] - side[0]) + h * sqrt(beyond);
    }
    __device__ double speed(int d, const double* x) const {
        const int e = (d + 1) % 3, f = (d + 2) % 3;
        return velocity[d] + (spin[e] * (x[f] - place[f]) - spin[f] * (x[e] - place[e]));
    }
};

// Cells or faces of a part of a box, which may reach around it.
struct Range {
    int low[3], size[3];
    __host__ __device__ int count() const {
        for (int n : size)
            if (n <= 0) return 0;
        return size[0] * size[1] * size[2];
    }
    __device__ void place(int i, int* c) const {
        c[0] = low[0] + i % size[0];
        c[1] = low[1] + i / size[0] % size[1];
        c[2] = low[2] + i / (size[0] * size[1]);
    }
    __device__ int find(const int* c) const {
        for (int d = 0; d < 3; ++d)
            if (c[d] < low[d] || c[d] >= low[d] + size[d]) return -1;
        return c[0] - low[0] + size[0] * (c[1] - low[1] + size[1] * (c[2] - low[2]));
    }
    __host__ Range wider(int low_by, int high_by) const {
        Range r = *this;
        for (int d = 0; d < 3; ++d) {
            r.low[d] -= low_by;
            r.size[d] += low_by + high_by;
        }
        return r;
    }
    __host__ Range within(const int* from, const int* to) const {
        Range r;
        for (int d = 0; d < 3; ++d) {
            const int a = std::max(low[d], from[d]), b = std::min(low[d] + size[d], to[d]);
            r.low[d] = a;
            r.size[d] = std::max(b - a, 0);
        }
        return r;
    }
};

constexpr double slit = 1e-4;

// Positive part of a triangle and of a square for values at their corners.
__device__ double corner(double a, double b, double c) { return a * a / ((a - b) * (a - c)); }
__device__ double triangle(double a, double b, double c) {
    const int count = (a > 0) + (b > 0) + (c > 0);
    if (count == 0) return 0.0;
    if (count == 3) return 1.0;
    if (count == 1) return a > 0 ? corner(a, b, c) : b > 0 ? corner(b, c, a) : corner(c, a, b);
    if (a == 0 || b == 0 || c == 0) return 1.0;
    return 1.0 - (a < 0 ? corner(a, b, c) : b < 0 ? corner(b, c, a) : corner(c, a, b));
}
__device__ double square(const double* v) {
    int count = 0;
    for (int k = 0; k < 4; ++k) count += v[k] > 0;
    if (count == 4) return 1.0;
    if (count == 0) return 0.0;
    const double middle = 0.25 * (v[0] + v[1] + v[2] + v[3]);
    double sum = 0;
    for (int k = 0; k < 4; ++k) sum += triangle(v[k], v[(k + 1) % 4], middle);
    return 0.25 * sum;
}

// Positive part of a tetrahedron and of a cube, with X as the fastest index.
__device__ double tetrahedron(double a, double b, double c, double d) {
    const auto order = [](double& x, double& y) {
        const double high = x < y ? y : x, low = x < y ? x : y;
        x = high;
        y = low;
    };
    order(a, b);
    order(c, d);
    order(a, c);
    order(b, d);
    order(b, c);
    if (d >= 0) return 1.0;
    if (c > 0) return 1.0 - cube(d) / ((d - a) * (d - b) * (d - c));
    if (b > 0) {
        const double top = a * a * b * b - (c + d) * a * b * (a + b) +
                           c * d * (a * a + a * b + b * b);
        return top / ((a - c) * (a - d) * (b - c) * (b - d));
    }
    return a > 0 ? cube(a) / ((a - b) * (a - c) * (a - d)) : 0.0;
}
__device__ double filled(const double* v) {
    int count = 0;
    double center = 0, sum = 0;
    for (int k = 0; k < 8; ++k) {
        count += v[k] > 0;
        center += 0.125 * v[k];
    }
    if (count == 8) return 1.0;
    if (count == 0) return 0.0;
    for (int side = 0; side < 6; ++side) {
        const int d = side / 2, e = d == 0 ? 1 : 0, f = d == 2 ? 1 : 2;
        const int low = side % 2 << d, across[4] = {0, 1 << e, 1 << e | 1 << f, 1 << f};
        double w[4], middle = 0;
        for (int k = 0; k < 4; ++k) {
            w[k] = v[low + across[k]];
            middle += 0.25 * w[k];
        }
        for (int k = 0; k < 4; ++k) sum += tetrahedron(w[k], w[(k + 1) % 4], middle, center);
    }
    return sum / 24.0;
}

// Part of the low side of a cell that a body covers.
__device__ double covered(const Level& a, const Mover& m, int d, const int* c) {
    const int e = (d + 1) % 3, f = (d + 2) % 3;
    double v[4];
    for (int k = 0; k < 4; ++k) {
        int at[3] = {c[0], c[1], c[2]};
        at[e] += k == 1 || k == 2;
        at[f] += k >= 2;
        double x[3];
        for (int b = 0; b < 3; ++b) x[b] = a.origin[b] + a.h * at[b];
        v[k] = m.distance(x);
    }
    return 1.0 - square(v);
}

struct Uncover {
    Level a;
    int d;
    Range r;
    __device__ void operator()(int i) const {
        int c[3];
        r.place(i, c);
        const int q = a.s.at(c[0], c[1], c[2]);
        a.open[d][q] = a.base_open[d][q];
        a.carry[d][q] = 0;
        a.owner[d][q] = 0;
    }
};

struct CoverFaces {
    Level a;
    Mover m;
    int id, d;
    Range r;
    __device__ void operator()(int i) const {
        int c[3];
        r.place(i, c);
        const int q = a.s.at(c[0], c[1], c[2]);
        const double part = covered(a, m, d, c), open = a.open[d][q];
        if (part > 0) {
            double x[3];
            for (int e = 0; e < 3; ++e) x[e] = a.origin[e] + a.h * (c[e] + (e == d ? 0.0 : 0.5));
            const double speed = m.speed(d, x);
            const bool tank = (a.slip[d][0] && c[d] <= 0) || (a.slip[d][1] && c[d] >= a.s.n[d]);
            const double rest = open - part;
            // The body that covers most of a side moves all of it.
            if (!tank && part > a.base_open[d][q] - open) a.owner[d][q] = (unsigned char)id;
            a.open[d][q] = rest < slit ? 0.0 : rest;
            if (rest < slit) a.u[d][q] = speed;
        }
    }
};

// Flow that a body carries through the sides of a box. Closed sides move with
// it as a whole. Then its motion also suits closed pockets.
struct CarryFaces {
    Level a;
    Mover m;
    int id, d;
    Range r;
    __device__ void operator()(int i) const {
        int c[3];
        r.place(i, c);
        const int q = a.s.at(c[0], c[1], c[2]);
        if (a.owner[d][q] != id) return;
        double x[3];
        for (int e = 0; e < 3; ++e) x[e] = a.origin[e] + a.h * (c[e] + (e == d ? 0.0 : 0.5));
        a.carry[d][q] = (a.base_open[d][q] - a.open[d][q]) * m.speed(d, x);
    }
};

// Openings or carried flow of a box for its parent, in a part of the parent.
struct RestrictCover {
    Level a, outer;
    int d;
    bool carried;
    Range r;
    __device__ void operator()(int i) const {
        int c[3];
        r.place(i, c);
        const int to = outer.s.at(c[0], c[1], c[2]);
        const int q = a.s.at(2 * (c[0] - a.low[0]), 2 * (c[1] - a.low[1]), 2 * (c[2] - a.low[2]));
        const int s = a.s.stride[(d + 1) % 3], t = a.s.stride[(d + 2) % 3];
        const double* from = (carried ? a.carry : a.open)[d] + q;
        (carried ? outer.carry : outer.open)[d][to] =
            0.25 * (from[0] + from[s] + from[t] + from[s + t]);
    }
};

// Four faces towards the parent share one pressure difference. A cell with
// hardly any other opening would force its flow on the other three, so its
// face moves with the body.
struct CloseJoints {
    Level a;
    __device__ void operator()(int i) const {
        const Joint& j = a.joint[i];
        const int d = j.axis;
        for (int k = 0; k < 4; ++k) {
            const int q = j.faces[k], cell = j.cells[k];
            const double open = a.open[d][q], base = a.base_open[d][q];
            if (open == 0 || open == base) continue;
            const int c[3] = {cell % a.s.m[0] - pad, cell / a.s.m[0] % a.s.m[1] - pad,
                              cell / a.s.stride[2] - pad};
            double others = 0;
            for (int e = 0; e < 3; ++e) {
                if (!(a.end[e][0] && c[e] == 0)) others += a.open[e][cell];
                if (!(a.end[e][1] && c[e] == a.s.n[e] - 1))
                    others += a.open[e][cell + a.s.stride[e]];
            }
            if (others < open) {
                a.open[d][q] = 0;
            }
        }
    }
};

struct MirrorOpen {
    Level a;
    __device__ void operator()(int i) const {
        const int* c = a.mirror + 3 * i;
        a.open[c[0]][c[1]] = a.open[c[0]][c[2]];
    }
};

// Room for the water in the cells of a part of a box: first the volume
// without the bodies, then less by each of them.
// Keep the volume of the water or of the air, whichever fills less of a cell,
// while its room changes. The other one makes up for the change.
struct PackWater {
    Level a;
    Range r;
    __device__ void operator()(int i) const {
        int c[3];
        r.place(i, c);
        const int q = a.s.at(c[0], c[1], c[2]);
        if (a.source[q] == 0) a.f[q] = (a.f[q] - a.full[q]) * a.room[q];
    }
};
struct UnpackWater {
    Level a;
    Range r;
    __device__ void operator()(int i) const {
        int c[3];
        r.place(i, c);
        const int q = a.s.at(c[0], c[1], c[2]);
        if (a.source[q] != 0) return;
        const double change = a.room[q] > 0 ? a.f[q] / a.room[q] : 0.0;
        a.f[q] = a.full[q] + fmin(fmax(change, -1.0), 1.0);
    }
};
struct TakeVolume {
    Level a;
    Range r;
    __device__ void operator()(int i) const {
        int c[3];
        r.place(i, c);
        const int q = a.s.at(c[0], c[1], c[2]);
        a.room[q] = a.volume[q];
    }
};
struct FillVolume {
    Level a;
    Mover m;
    Range r;
    __device__ void operator()(int i) const {
        int c[3];
        r.place(i, c);
        double v[8];
        for (int k = 0; k < 8; ++k) {
            const int high[3] = {k & 1, k >> 1 & 1, k >> 2};
            double x[3];
            for (int d = 0; d < 3; ++d) x[d] = a.origin[d] + a.h * (c[d] + high[d]);
            v[k] = m.distance(x);
        }
        const int q = a.s.at(c[0], c[1], c[2]);
        a.room[q] = fmax(a.room[q] - (1.0 - filled(v)), 0.0);
    }
};
// The open volume, and a little more in slivers only.
struct FindRoom {
    Level a;
    Range r;
    __device__ void operator()(int i) const {
        int c[3];
        r.place(i, c);
        const int q = a.s.at(c[0], c[1], c[2]);
        double sides = 0;
        for (int d = 0; d < 3; ++d) sides += a.open[d][q] + a.open[d][q + a.s.stride[d]];
        a.room[q] = fmax(a.room[q], sides / 24.0);
    }
};
struct RestrictRoom {
    Level a, outer;
    Range r;
    __device__ void operator()(int i) const {
        int c[3];
        r.place(i, c);
        const int q = a.s.at(2 * (c[0] - a.low[0]), 2 * (c[1] - a.low[1]), 2 * (c[2] - a.low[2]));
        double sum = 0;
        for (int k = 0; k < 8; ++k)
            sum += a.room[q + (k & 1) + (k >> 1 & 1) * a.s.stride[1] + (k >> 2) * a.s.stride[2]];
        outer.room[outer.s.at(c[0], c[1], c[2])] = 0.125 * sum;
    }
};
// Give cells that a body has left the water of the open cells that they now
// touch. What they held inside of a thin wall may come from its other side.
struct Inherit {
    Level a;
    Range r;
    __device__ double side(int q, int d, bool high, double* open) const {
        const int t = a.s.stride[d], near = high ? q + t : q - t;
        *open = a.source[near] == 0 ? a.open[d][high ? near : q] : 0.0;
        return a.f[near];
    }
    __device__ void operator()(int i) const {
        int c[3];
        r.place(i, c);
        const int q = a.s.at(c[0], c[1], c[2]);
        if (a.source[q] == 0 || a.room[q] <= 0) return;
        double sum = 0, all = 0, open;
        for (int k = 0; k < 4; ++k) {
            const double f = side(q, k / 2, k % 2, &open);
            sum += open * f;
            all += open;
        }
        if (all > 0) {
            a.f[q] = sum / all;
            return;
        }
        const double above = side(q, 2, true, &open);
        if (open > 0) {
            a.f[q] = above > pure ? 1.0 : 0.0;
            return;
        }
        const double below = side(q, 2, false, &open);
        if (open > 0) a.f[q] = below >= 1.0 - pure ? 1.0 : 0.0;
    }
};

__device__ bool own(const Level& a, const int* c) {
    for (int e = 0; e < 3; ++e)
        if (c[e] < 0 || c[e] >= a.s.n[e]) return false;
    for (int b = 0; b < a.unders; ++b) {
        const int* under = a.under + 6 * b;
        bool inside = true;
        for (int e = 0; e < 3; ++e) inside = inside && c[e] >= under[e] && c[e] < under[3 + e];
        if (inside) return false;
    }
    return true;
}

// Sums over the cells next to the bodies, without those under finer boxes.
// Water in the cells, less what the last sweeps gave to full ones because a
// body pushes into them. `scale` is the time over the size of a cell.
struct HeldWater : Sum {
    Level a;
    Range r;
    double scale;
    __device__ double operator()(int i) const {
        if (i >= r.count()) return 0.0;
        int c[3];
        r.place(i, c);
        if (!own(a, c)) return 0.0;
        const int q = a.s.at(c[0], c[1], c[2]);
        double given = 0;
        if (scale > 0)
            for (int d = 0; d < 3; ++d) given += a.old[d][q + a.s.stride[d]] - a.old[d][q];
        return (a.room[q] * a.f[q] - scale * a.full[q] * given) * (a.h * a.h * a.h);
    }
};
// Measure of the water and air that can trade places in a cell.
__device__ double loose(double f) { return fmax(f * (1.0 - f), 0.0); }
struct LooseWater : Sum {
    Level a;
    Range r;
    __device__ double operator()(int i) const {
        if (i >= r.count()) return 0.0;
        int c[3];
        r.place(i, c);
        const int q = a.s.at(c[0], c[1], c[2]);
        return own(a, c) ? a.room[q] * loose(a.f[q]) * (a.h * a.h * a.h) : 0.0;
    }
};
// Take a part of the water out of partly filled cells.
struct EvenOut {
    Level a;
    Range r;
    double part;
    __device__ void operator()(int i) const {
        int c[3];
        r.place(i, c);
        const int q = a.s.at(c[0], c[1], c[2]);
        a.f[q] -= part * loose(a.f[q]);
    }
};

// Where closed cells take their water from, for three layers. The low six
// bits have the meaning of Cover, and the next ones number the layer. Zero is
// an open cell, and 255 one farther inside.
struct FindHidden {
    Level a;
    Range r;
    int layer; // 0 to begin
    __device__ bool known(int q) const { return a.source[q] >> 6 < layer && a.source[q] != 255; }
    __device__ void operator()(int i) const {
        int c[3];
        r.place(i, c);
        const int q = a.s.at(c[0], c[1], c[2]), sy = a.s.stride[1], sz = a.s.stride[2];
        if (layer == 0) {
            a.source[q] = a.room[q] > 0 ? 0 : 255;
            return;
        }
        if (a.source[q] != 255) return;
        const int near[4] = {q - 1, q + 1, q - sy, q + sy};
        int from = 0;
        for (int k = 0; k < 4; ++k) from |= known(near[k]) << k;
        if (!from) from = known(q + sz) ? 16 : known(q - sz) ? 32 : 0;
        // The layers are 1 to 3, and the code of the third stays below 255.
        if (from) a.source[q] = (unsigned char)(from | layer << 6);
    }
};
struct CoverNear {
    Level a;
    Range r;
    int layer;
    __device__ void operator()(int i) const {
        int c[3];
        r.place(i, c);
        const int q = a.s.at(c[0], c[1], c[2]), code = a.source[q];
        if (code != 255 && code >> 6 == layer && layer > 0) cover_cell(a, q, code & 63);
    }
};

// Mass that moves with each face, as the inverse of its part of a cell.
struct WeighFaces {
    Level a;
    int d;
    Range r;
    __device__ void operator()(int i) const {
        int c[3];
        r.place(i, c);
        const int q = a.s.at(c[0], c[1], c[2]);
        const double open = a.open[d][q];
        double light = 0;
        if (open > 0) {
            bool whole = open == 1.0;
            for (int t : a.s.stride)
                whole = whole && a.open[d][q - t] == 1.0 && a.open[d][q + t] == 1.0;
            double mass = 1;
            if (!whole) {
                double around = 0;
                for (int e = 0; e < 3; ++e) {
                    const double* o = a.open[e] + q;
                    const int t = a.s.stride[e], back = a.s.stride[d];
                    around += e == d ? 0.5 * (o[-t] + o[t]) + open
                                     : 0.5 * (o[0] + o[-back] + o[t] + o[t - back]);
                }
                mass = fmin(fmax(open, around / 6.0), 1.0);
            }
            light = 1.0 / mass;
        }
        a.light[d][q] = light;
        const bool given = (a.shut[d][0] && c[d] == 0) || (a.shut[d][1] && c[d] == a.s.n[d]);
        a.give[d][q] = given ? 0.0 : open * light;
    }
};

// Covered faces take the mean speed of the open ones around them.
struct ExtendNear {
    Level a;
    int d;
    Range r;
    __device__ void operator()(int i) const {
        int c[3];
        r.place(i, c);
        const int q = a.s.at(c[0], c[1], c[2]);
        if (a.open[d][q] > 0) return;
        double sum = 0;
        int count = 0;
        for (int t : a.s.stride)
            for (int p : {q - t, q + t})
                if (a.open[d][p] > 0) {
                    sum += a.u[d][p];
                    ++count;
                }
        if (count) a.u[d][q] = sum / count;
    }
};

// Conductances of all faces. Those under finer boxes or towards the parent
// belong to other grids.
struct Reconduct {
    Level a;
    Stage k;
    int d;
    __device__ void operator()(int i) const {
        const int q = a.s.face(d, i);
        const double c = a.open[d][q] * a.give[d][q] * a.h;
        k.c[d][q] = float(c);
        int p[3] = {q % a.s.m[0] - pad, q / a.s.m[0] % a.s.m[1] - pad, q / a.s.stride[2] - pad};
        bool used = !(a.end[d][0] && p[d] == 0) && !(a.end[d][1] && p[d] == a.s.n[d]);
        for (int b = 0; used && b < a.unders; ++b) {
            const int* under = a.under + 6 * b;
            bool inside = true;
            for (int e = 0; e < 3; ++e)
                inside = inside && p[e] >= under[e] && p[e] < under[3 + e] + (e == d);
            used = !inside;
        }
        a.c[d][q] = used ? c : 0.0;
    }
};

// Wall of a moving body in one cell.
struct Skin {
    double part[3], normal[3], center[3], size;
    // Whether the body covers the sides of the cell unequally.
    __device__ bool find(const Level& a, const Mover& m, const int* c) {
        double middle[3];
        for (int e = 0; e < 3; ++e) middle[e] = a.origin[e] + a.h * (c[e] + 0.5);
        const double depth = m.distance(middle);
        // All corners lie on the same side.
        if (fabs(depth) > 1.8 * a.h) return false;
        double sum = 0;
        for (int d = 0; d < 3; ++d) {
            int next[3] = {c[0], c[1], c[2]};
            ++next[d];
            part[d] = covered(a, m, d, next) - covered(a, m, d, c);
            sum += part[d] * part[d];
        }
        size = sqrt(sum);
        if (size < slit || !own(a, c)) return false;
        for (int d = 0; d < 3; ++d) {
            normal[d] = -part[d] / size;
            center[d] = middle[d] - depth * normal[d];
        }
        return true;
    }
};

// Force over density of each wall on the fluid.
struct SkinFriction {
    Level a;
    Mover m;
    Range r;
    double nu;
    double* force;
    __device__ double near(int d, const double* x) const {
        int base[3];
        double part[3];
        for (int e = 0; e < 3; ++e) {
            const double y = e == d ? x[e] : x[e] - 0.5;
            const double in = fmin(fmax(y, -1.0), a.s.n[e] + (e == d ? 1.0 : 0.0));
            base[e] = int(floor(in));
            part[e] = in - base[e];
        }
        double sum = 0, all = 0;
        for (int t = 0; t < 8; ++t) {
            const int high[3] = {t & 1, t >> 1 & 1, t >> 2};
            double w = 1;
            for (int e = 0; e < 3; ++e) w *= high[e] ? part[e] : 1.0 - part[e];
            const int q = a.s.at(base[0] + high[0], base[1] + high[1], base[2] + high[2]);
            if (w > 0 && a.open[d][q] > 0) {
                sum += w * a.u[d][q];
                all += w;
            }
        }
        return all > 0 ? sum / all : 0.0;
    }
    __device__ void operator()(int i) const {
        double* out = force + 3 * size_t(i);
        out[0] = out[1] = out[2] = 0;
        int c[3];
        r.place(i, c);
        Skin w;
        if (!own(a, c) || !w.find(a, m, c)) return;
        const int q = a.s.at(c[0], c[1], c[2]);
        double open = 0;
        for (int d = 0; d < 3; ++d) open += a.open[d][q] + a.open[d][q + a.s.stride[d]];
        if (!(open > 0)) return;
        const bool air = a.surface && !(a.f[q] > 0.5);
        const double own = air ? a.air_nu : nu, thick = air ? a.air : 1.0;
        const double reach = 1.5;
        double slide[2][3];
        for (int k = 0; k < 2; ++k) {
            double x[3], through = 0;
            for (int e = 0; e < 3; ++e)
                x[e] = (w.center[e] - a.origin[e]) / a.h + (k + 1) * reach * w.normal[e];
            for (int d = 0; d < 3; ++d) {
                slide[k][d] = near(d, x) - m.speed(d, w.center);
                through += slide[k][d] * w.normal[d];
            }
            for (int d = 0; d < 3; ++d) slide[k][d] -= through * w.normal[d];
        }
        wall_force(slide, own, reach * a.h, thick * (w.size * a.h * a.h), out);
    }
};

// Friction that a face takes from the walls in the cells on both sides.
struct SkinSlow {
    Level a;
    int d;
    Range cells, r;
    double dt;
    const double* force;
    __device__ void operator()(int i) const {
        int c[3];
        r.place(i, c);
        const int q = a.s.at(c[0], c[1], c[2]), t = a.s.stride[d];
        if (!(a.give[d][q] > 0)) return;
        const double* open = a.open[d] + q;
        double sum = 0;
        for (int side = 0; side < 2; ++side) {
            // The cell with the wall lies behind the face first.
            int at[3] = {c[0], c[1], c[2]}, next[3] = {c[0], c[1], c[2]};
            (side ? next : at)[d] -= 1;
            const int from = cells.find(at);
            if (from < 0 || force[3 * size_t(from) + d] == 0) continue;
            // A finer box moves the faces that it touches.
            const auto takes = [&](const int* beyond) {
                return beyond[d] < 0 || beyond[d] >= a.s.n[d] || own(a, beyond);
            };
            int other[3] = {at[0], at[1], at[2]};
            other[d] += side ? 1 : -1;
            if (!takes(next)) continue;
            const double far = takes(other) ? (side ? open[t] : open[-t]) : 0.0;
            sum += force[3 * size_t(from) + d] * open[0] / (open[0] + far);
        }
        a.u[d][q] += dt / (a.h * a.h * a.h) * a.light[d][q] * sum;
    }
};

// Pressure force and moment on a body, then those of friction, over density.
// With water the friction acts before the bodies move, and the pressure after.
struct Twelve {
    double v[12];
};
struct SkinLoad {
    Level a;
    Mover m;
    Range r;
    const double* force; // or none
    bool pressed;
    __device__ bool operator()(int i, double* sum) const {
        int c[3];
        r.place(i, c);
        Skin w;
        if (!own(a, c) || !w.find(a, m, c)) return false;
        const int q = a.s.at(c[0], c[1], c[2]);
        double p = a.surface ? whole_pressure(a, q) : a.p[q];
        p = pressed ? p * a.h * a.h : 0.0;
        double push[3], drag[3], middle[3];
        for (int d = 0; d < 3; ++d) {
            push[d] = w.part[d] * p;
            drag[d] = force ? -force[3 * size_t(i) + d] : 0.0;
            middle[d] = a.origin[d] + a.h * (c[d] + 0.5);
        }
        for (int d = 0; d < 3; ++d) {
            const int e = (d + 1) % 3, f = (d + 2) % 3;
            sum[d] += push[d];
            sum[3 + d] += middle[e] * push[f] - middle[f] * push[e];
            sum[6 + d] += drag[d];
            sum[9 + d] += w.center[e] * drag[f] - w.center[f] * drag[e];
        }
        return true;
    }
};
template <class F>
__global__ void gather_loads(F f, int count, Twelve* out) {
    __shared__ Twelve part[block_size];
    const int t = threadIdx.x, first = blockIdx.x * block_size * batch + t;
    Twelve own{};
    for (int k = 0; k < batch; ++k) {
        const int i = first + k * block_size;
        if (i < count) f(i, own.v);
    }
    part[t] = own;
    for (int step = block_size / 2; step > 0; step /= 2) {
        __syncthreads();
        if (t < step)
            for (int k = 0; k < 12; ++k) part[t].v[k] += part[t + step].v[k];
    }
    if (t == 0) out[blockIdx.x] = part[0];
}

// The stages of a step share what a moving wall pushes. Only their mean gives
// the momentum that the body loses.
struct AddStage {
    Level a;
    double scale;
    bool first;
    __device__ void operator()(int i) const {
        const int q = a.s.cell(i);
        a.mean[q] = scale * a.phi[q] + (first ? 0.0 : a.mean[q]);
    }
};
struct TakeMean {
    Level a;
    __device__ void operator()(int i) const {
        const int q = a.s.cell(i);
        a.p[q] += a.mean[q];
    }
};
