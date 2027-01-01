// Bodies that the water moves. Mirrors src/voxel_flow/floating.rs: their
// speeds belong to the equation of the pressure.

// Net flow into a cell for each unit of the six speeds of a body.
struct Grip {
    int cell;
    double flow[6];
};

// A body with its center, the speeds of that center, and the change of the
// speeds for a force of the pressure over the density. Each box has a list of
// the cells next to the body.
struct Coupled {
    int body;
    double center[3], speed[6], gain[36];
    void slow(const double* push, double time) {
        for (int a = 0; a < 6; ++a)
            for (int b = 0; b < 6; ++b) speed[a] -= time * gain[6 * a + b] * push[b];
    }
};

struct FindGrips {
    Level a;
    int id; // as in owner
    double center[3];
    Range r; // one item for each row along X
    int* counts;
    const int* starts; // or none to count
    Grip* out;

    __device__ static void add(const Level& a, int id, const double* center, int d, const int* c,
                               double scale, double* flow) {
        const int q = a.s.at(c[0], c[1], c[2]);
        if (a.owner[d][q] != id) return;
        const int e = (d + 1) % 3, f = (d + 2) % 3;
        const double part = scale * (a.base_open[d][q] - a.open[d][q]);
        double arm[3];
        for (int k = 0; k < 3; ++k)
            arm[k] = a.origin[k] + a.h * (c[k] + (k == d ? 0.0 : 0.5)) - center[k];
        flow[d] += part;
        flow[3 + e] += part * arm[f];
        flow[3 + f] -= part * arm[e];
    }
    __device__ void side(int d, const int* c, double scale, double* flow) const {
        // A finer box decides about the sides that it touches.
        for (int k = 0; k < a.unders; ++k) {
            const Level& b = a.kids[k];
            bool within = true;
            for (int e = 0; e < 3; ++e)
                within = within && c[e] >= b.low[e] && c[e] < b.high[e] + (e == d);
            if (!within) continue;
            for (int t = 0; t < 4; ++t) {
                int next[3];
                for (int e = 0; e < 3; ++e) next[e] = 2 * (c[e] - b.low[e]);
                next[(d + 1) % 3] += t % 2;
                next[(d + 2) % 3] += t / 2;
                add(b, id, center, d, next, 0.25 * scale, flow);
            }
            return;
        }
        add(a, id, center, d, c, scale, flow);
    }
    __device__ bool find(const int* c, double* flow) const {
        const int q = a.s.at(c[0], c[1], c[2]);
        double open = 0, closed = 0;
        for (int d = 0; d < 3; ++d)
            for (int p : {q, q + a.s.stride[d]}) {
                open += a.open[d][p];
                closed += a.base_open[d][p] - a.open[d][p];
            }
        if (open <= 0 || closed <= 0 || !own(a, c)) return false;
        for (int k = 0; k < 6; ++k) flow[k] = 0;
        for (int d = 0; d < 3; ++d) {
            int next[3] = {c[0], c[1], c[2]};
            side(d, next, a.h * a.h, flow);
            ++next[d];
            side(d, next, -a.h * a.h, flow);
        }
        bool any = false;
        for (int k = 0; k < 6; ++k) any = any || flow[k] != 0;
        return any;
    }
    __device__ void operator()(int i) const {
        int c[3] = {0, r.low[1] + i % r.size[1], r.low[2] + i / r.size[1]};
        int count = 0;
        for (int x = 0; x < r.size[0]; ++x) {
            Grip g;
            c[0] = r.low[0] + x;
            if (!find(c, g.flow)) continue;
            if (starts) {
                g.cell = a.s.at(c[0], c[1], c[2]);
                out[starts[i] + count] = g;
            }
            ++count;
        }
        if (!starts) counts[i] = count;
    }
};

// Sums of a field times the flow of each speed.
struct GatherGrips {
    const Grip* grips;
    const double* v;
    __device__ void operator()(int i, double* sum) const {
        const Grip& g = grips[i];
        for (int k = 0; k < 6; ++k) sum[k] += g.flow[k] * v[g.cell];
    }
};
// The same for the pressure with the weight of the water.
struct GatherWhole {
    Level a;
    const Grip* grips;
    __device__ void operator()(int i, double* sum) const {
        const Grip& g = grips[i];
        const double p = whole_pressure(a, g.cell);
        for (int k = 0; k < 6; ++k) sum[k] += g.flow[k] * p;
    }
};
struct AddGrips {
    const Grip* grips;
    double* v;
    double speed[6];
    __device__ void operator()(int i) const {
        const Grip& g = grips[i];
        double sum = 0;
        for (int k = 0; k < 6; ++k) sum += g.flow[k] * speed[k];
        v[g.cell] += sum;
    }
};
