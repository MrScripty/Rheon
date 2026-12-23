#pragma once
#include "channel_common.cuh"
#include "channel_filter.cuh"
#include "channel_measure.cuh"
#include "channel_pressure.cuh"
#include "channel_viscosity.cuh"

namespace channel {

// One stream, immutable accepted slot throughout a trial. Only the Rust
// owner advances the slot index after inspecting the projected candidate.
struct Stream {
    cudaStream_t s = nullptr;
    ~Stream() { if (s) cudaStreamDestroy(s); }
};
struct Resident {
    Grid g;
    Stream stream;
    Pressure projection;
    double* storage = nullptr;
    double *velocity[2], *pressure[2], *advected, *flux, *rhs, *residual, *mu, *stats;
    Plane *planes;
    Driving *drive;
    int bins, chunks;

    explicit Resident(Grid g) : g(g) {}
    ~Resident() {
        if (stream.s) cudaStreamSynchronize(stream.s);
        if (storage) cudaFree(storage);
    }
    int drain(int code) {
        int sync = cudaStreamSynchronize(stream.s);
        return code ? code : sync;
    }
    int init(size_t limit, size_t* used) {
        bins = (g.nx*g.nz+127)/128;
        chunks = (g.n+1023)/1024;
        const size_t bytes = 25*size_t(g.n)*sizeof(double)
            + g.ny*(bins+1)*sizeof(Plane) + (chunks+1)*sizeof(Driving);
        if (bytes > limit) return -4;
        if (int e = cudaStreamCreateWithFlags(&stream.s,cudaStreamNonBlocking)) return e;
        if (int e = projection.init(g,stream.s,limit-bytes)) return e;
        *used = bytes + projection.bytes;
        if (int e = cudaMalloc(&storage,bytes)) return e;
        const size_t n = g.n;
        velocity[0] = storage;
        velocity[1] = storage + 3*n;
        advected = storage + 6*n;
        pressure[0] = storage + 9*n;
        pressure[1] = storage + 10*n;
        flux = storage + 11*n;
        rhs = storage + 12*n;
        residual = storage + 13*n;
        mu = storage + 14*n;
        stats = storage + 15*n;
        planes = reinterpret_cast<Plane*>(storage + 25*n);
        drive = reinterpret_cast<Driving*>(planes + g.ny*(bins+1));
        return cudaMemsetAsync(pressure[0],0,g.n*sizeof(double),stream.s);
    }
    template<bool initial>
    int measure(int slot, double* out) {
        Plane* rows = planes + bins*g.ny;
        summarize<initial,false><<<(g.ny*bins+3)/4,128,0,stream.s>>>(g,velocity[slot],
            advected,stats,flux,rhs,residual,pressure[slot],bins,planes,rows);
        if (int e = cudaGetLastError()) return e;
        summarize<initial,true><<<(g.ny+3)/4,128,0,stream.s>>>(g,velocity[slot],
            advected,stats,flux,rhs,residual,pressure[slot],bins,planes,rows);
        if (int e = cudaGetLastError()) return e;
        return cudaMemcpyAsync(out,rows,sizeof(Plane)*g.ny,cudaMemcpyDeviceToHost,stream.s);
    }
    int predict(int current, double dt, double nu, double cw, double* result) {
        const int count = (g.n+127)/128;
        double *u = velocity[current], *trial = velocity[1-current];
        advect<0><<<count,128,0,stream.s>>>(g,u,u,advected,dt,flux);
        if (int e = cudaGetLastError()) return e;
        advect<1><<<count,128,0,stream.s>>>(g,u,advected,trial,dt,flux);
        if (int e = cudaGetLastError()) return e;
        advect<2><<<count,128,0,stream.s>>>(g,u,trial,advected,dt,flux);
        if (int e = cudaGetLastError()) return e;
        if (int e = diffuse(g,stream.s,advected,trial,mu,stats,nu,cw,dt)) return e;
        drive_sum<false><<<chunks,256,0,stream.s>>>(g,trial,stats,drive,g.n,drive+chunks);
        if (int e = cudaGetLastError()) return e;
        drive_sum<true><<<1,256,0,stream.s>>>(g,trial,stats,drive,chunks,drive+chunks);
        if (int e = cudaGetLastError()) return e;
        return cudaMemcpyAsync(result,drive+chunks,sizeof(Driving),cudaMemcpyDeviceToHost,stream.s);
    }
    int project(int slot, double dt, double change, double remainder, double* out) {
        drive_velocity<<<(g.n+127)/128,128,0,stream.s>>>(g,velocity[slot],stats,change,remainder);
        if (int e = cudaGetLastError()) return e;
        if (int e = projection.project(velocity[slot],pressure[slot],rhs,residual,dt)) return e;
        return measure<false>(slot,out);
    }
};
static_assert(sizeof(Plane)==28*sizeof(double) && sizeof(Driving)==2*sizeof(double));
} // namespace channel

extern "C" int rheon_channel_create(int nx, int ny, int nz, const double* h,
                                    const double* seed, size_t limit, size_t* used,
                                    double* out, channel::Resident** owner) {
    if (nx<4 || ny<4 || nz<4 || nx>1000 || ny>1000 || nz>1000) return -4;
    // Kernels address all three velocity components with one int. The padded
    // transform is never longer than those components.
    if (3 * int64_t(nx) * ny * nz + 1024 > INT32_MAX) return -4;
    DeviceScope scope(0);
    if (scope.status) return scope.status;
    channel::Grid grid{nx,ny,nz,nx*ny*nz,h[0],h[1],h[2]};
    std::unique_ptr<channel::Resident> dev(new(std::nothrow) channel::Resident(grid));
    if (!dev) return cudaErrorMemoryAllocation;
    if (int e = dev->init(limit,used)) return e;
    int code = cudaMemcpyAsync(dev->velocity[0],seed,3*grid.n*sizeof(double),
                               cudaMemcpyHostToDevice,dev->stream.s);
    if (!code) code = dev->measure<true>(0,out);
    if (int e = dev->drain(code)) return e;
    *owner = dev.release();
    return 0;
}
extern "C" int rheon_channel_predict(channel::Resident* dev, int slot, double dt,
                                     double nu, double cw, double* result) {
    DeviceScope scope(0);
    if (scope.status) return scope.status;
    return dev->drain(dev->predict(slot,dt,nu,cw,result));
}
extern "C" int rheon_channel_project(channel::Resident* dev, int slot, double dt,
                                     double change, double remainder, double* out) {
    DeviceScope scope(0);
    if (scope.status) return scope.status;
    return dev->drain(dev->project(slot,dt,change,remainder,out));
}
extern "C" int rheon_channel_filtered_moments(channel::Resident* dev, int slot,
                                              int fx, int fy, int fz, size_t rows, double* out) {
    if (!dev || !out || slot < 0 || slot > 1 || fx <= 0 || fy <= 0 || fz <= 0) return -4;
    const auto g = dev->g;
    if (g.nx % fx || g.ny % fy || g.nz % fz || rows != size_t(g.ny / fy)) return -4;
    DeviceScope scope(0);
    if (scope.status) return scope.status;
    return dev->drain(channel::filter::measure(g, dev->stream.s, dev->velocity[slot],
                                               fx, fy, fz, dev->planes, dev->bins, out));
}
extern "C" int rheon_channel_read(channel::Resident* dev, int slot, double* u, double* p) {
    DeviceScope scope(0);
    if (scope.status) return scope.status;
    size_t bytes = dev->g.n*sizeof(double);
    int code = cudaMemcpyAsync(u,dev->velocity[slot],3*bytes,cudaMemcpyDeviceToHost,dev->stream.s);
    if (!code) code = cudaMemcpyAsync(p,dev->pressure[slot],bytes,cudaMemcpyDeviceToHost,dev->stream.s);
    return dev->drain(code);
}
extern "C" void rheon_channel_destroy(channel::Resident* dev) {
    DeviceScope scope(0);
    delete dev;
}
