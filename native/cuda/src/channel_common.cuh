#pragma once

namespace channel {
// A single copy of each lower MAC face in X-fastest order. The Y-normal
// wall planes both use the identically zero entry at y=0.
struct Grid {
    int nx, ny, nz, n;
    double dx, dy, dz;
};

// Signed offsets from the current cell to adjacent packed samples. Check
// bottom and top before interpreting a wrapped Y sample as a free value.
struct Neighbours {
    int low[3], high[3];
    bool bottom, top;

    __device__ Neighbours(Grid g, int i) {
        int x = i % g.nx, y = (i / g.nx) % g.ny, z = i / (g.nx * g.ny);
        int plane = g.nx * g.ny;
        bottom = y == 0;
        top = y + 1 == g.ny;
        low[0] = x == 0 ? g.nx - 1 : -1;
        high[0] = x + 1 == g.nx ? 1 - g.nx : 1;
        low[1] = bottom ? plane - g.nx : -g.nx;
        high[1] = top ? g.nx - plane : g.nx;
        low[2] = z == 0 ? g.n - plane : -plane;
        high[2] = z + 1 == g.nz ? plane - g.n : plane;
    }
};
} // namespace channel
