// Waves that fill a tank, and zones along its sides that keep them up. The
// math is that of `sea.rs` on the host.
struct SeaPart {
    double amplitude, along[2], number, rate, met, phase;
};
struct Sea {
    int count;
    const SeaPart* part;
    double depth, level, stream, ends[2][2], zones[2][2], pulls[2][2];
    double now; // time of the speeds around the tank

    // Cosine or sine of the angle of a wave.
    __device__ double turn(const SeaPart& p, bool sine, double x, double y, double time) const {
        const double angle = p.along[0] * x + p.along[1] * y - p.met * time + p.phase;
        return sine ? sin(angle) : cos(angle);
    }
    __device__ double size(const SeaPart& p, int d, double z) const {
        const double k = p.number, low = z < 0 ? z : 0.0;
        const double down = exp(k * low), up = exp(-k * (low + 2.0 * depth));
        const double all = p.amplitude * p.rate / (1.0 - exp(-2.0 * k * depth));
        return d == 2 ? all * (down - up) : all * (down + up) * p.along[d] / k;
    }
    __device__ double height(double x, double y, double time) const {
        double sum = 0;
        for (int i = 0; i < count; ++i)
            sum += part[i].amplitude * turn(part[i], false, x, y, time);
        return sum;
    }
    __device__ double waves(int d, const double* at, double time) const {
        double sum = 0;
        for (int i = 0; i < count; ++i)
            sum += size(part[i], d, at[2] - level) * turn(part[i], d == 2, at[0], at[1], time);
        return sum;
    }
    __device__ double pull(const double* at) const {
        double most = 0;
        for (int d = 0; d < 2; ++d)
            for (int k = 0; k < 2; ++k)
                if (zones[d][k] > 0) {
                    const double near = 1.0 - fabs(at[d] - ends[d][k]) / zones[d][k];
                    const double v = near < 0 ? 0.0 : near > 1 ? 1.0 : near;
                    most = fmax(most, pulls[d][k] * v * v);
                }
        return most;
    }
};

// Place of the middle of a cell, or of its low side along an axis.
__device__ void sea_place(const Level& a, int d, const int* c, double* at) {
    for (int e = 0; e < 3; ++e) at[e] = a.origin[e] + (c[e] + (e == d ? 0.0 : 0.5)) * a.h;
}
__device__ double unit(double v) { return v < 0 ? 0.0 : v > 1 ? 1.0 : v; }

// The water enters with the speeds of the waves.
struct Enter {
    Level a;
    Sea sea;
    int d;
    __host__ int count() const { return (pad + (d == 0)) * a.s.m[1] * a.s.m[2]; }
    __device__ void operator()(int i) const {
        const int wide = pad + (d == 0);
        const int c[3] = {i % wide - pad, i / wide % a.s.m[1] - pad, i / (wide * a.s.m[1]) - pad};
        double at[3];
        sea_place(a, d, c, at);
        const double above = sea.height(at[0], at[1], sea.now) - (at[2] - sea.level);
        a.u[d][a.s.at(c[0], c[1], c[2])] =
            unit(above / a.h + 0.5) * sea.waves(d, at, sea.now) + (d == 0 ? sea.stream : 0.0);
    }
};

// And at their height.
struct Raise {
    Level a;
    Sea sea;
    double time;
    __device__ void operator()(int i) const {
        Edge& e = a.edge[i];
        if (e.from >= 0) return;
        const int c[3] = {e.to % a.s.m[0] - pad, e.to / a.s.m[0] % a.s.m[1] - pad,
                          e.to / a.s.stride[2] - pad};
        double at[3];
        sea_place(a, 3, c, at);
        e.value = unit((sea.height(at[0], at[1], time) + sea.level - at[2]) / a.h + 0.5);
    }
};

// Pull the water of the zones towards the waves over a step.
struct Ease {
    Level a;
    Sea sea;
    int d;
    double dt;
    __device__ void operator()(int i) const {
        const int q = a.s.face(d, i), t = a.s.stride[d];
        const double wet = 0.5 * fmin(fmax(a.f[q] + a.f[q - t], 0.0), 2.0);
        if (wet == 0 || a.open[d][q] <= 0) return;
        const int c[3] = {q % a.s.m[0] - pad, q / a.s.m[0] % a.s.m[1] - pad,
                          q / a.s.stride[2] - pad};
        double at[3];
        sea_place(a, d, c, at);
        const double pull = sea.pull(at);
        if (pull == 0) return;
        const double part = dt * pull * wet;
        const double given = sea.waves(d, at, sea.now) + (d == 0 ? sea.stream : 0.0);
        a.u[d][q] = (a.u[d][q] + part * given) / (1.0 + part);
    }
};
