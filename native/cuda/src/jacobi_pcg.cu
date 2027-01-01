#include <algorithm>
#include <cublas_v2.h>
#include <cuda_runtime.h>
#include <math_constants.h>
#include <cmath>
#include <memory>
#include <new>
#include <vector>

// The current device is thread-local. Select the workspace's device and
// restore the caller's selection when leaving the boundary.
struct DeviceScope {
    int previous = 0;
    cudaError_t status;
    bool changed = false;
    explicit DeviceScope(int device) : status(cudaGetDevice(&previous)) {
        if (status == cudaSuccess && previous != device) {
            status = cudaSetDevice(device);
            changed = status == cudaSuccess;
        }
    }
    ~DeviceScope() { if (changed) cudaSetDevice(previous); }
};

constexpr int block_size = 128;
int blocks(int count) { return (count + block_size - 1) / block_size; }

__device__ inline void add_edge(double& value, const double* input, double center,
                                int neighbor, double weight) {
    if (weight != 0.0) value += weight * (center - input[neighbor]);
}

#include "multigrid.cuh"
#include "correction.cuh"

struct Pcg {
    Pcg(int device, int nx, int ny, int count)
        : device(device), nx(nx), ny(ny), count(count) {}
    ~Pcg() {
        if (blas) cublasDestroy(blas);
        if (stencil) cudaFree(stencil);
        if (vectors) cudaFree(vectors);
        if (stream) cudaStreamDestroy(stream);
    }
    int device;
    int nx;
    int ny;
    int count;
    cudaStream_t stream = nullptr;
    cublasHandle_t blas = nullptr;
    // Five contiguous fields in Rust upload order. Both cells of an edge
    // read the same weight from the cell on its positive side.
    double* stencil = nullptr;
    double* vectors = nullptr;
    double rz = 0.0;
    mg::Hierarchy hierarchy;
    int gauge = -1;
    lowrank::Correction correction;
    mg::Level finest() const {
        return {nx, ny, count / (nx * ny), count, stencil,
                residual(), preconditioned(), product()};
    }

    double* pressure() const { return vectors; }
    double* residual() const { return vectors + count; }
    double* direction() const { return vectors + size_t(2) * count; }
    double* product() const { return vectors + size_t(3) * count; }
    double* preconditioned() const { return vectors + size_t(4) * count; }
    size_t vector_size() const { return sizeof(double) * count; }
};

__global__ void jacobi(const double* diagonal, const double* residual, double* z, int n) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) z[i] = residual[i] / diagonal[i];
}

__global__ void update(double* pressure, double* residual, const double* direction,
                       const double* product, double alpha, int n) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) {
        pressure[i] += alpha * direction[i];
        residual[i] -= alpha * product[i];
    }
}

__global__ void next_direction(double* direction, const double* z, double beta, int n) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) direction[i] = z[i] + beta * direction[i];
}

// Whether a weight is unusable or a source is not finite. The diagonal must be
// positive, the other weights must not be negative.
__global__ void find_bad_input(const double* stencil, const double* rhs, int n, int* bad) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n) return;
    bool good = isfinite(rhs[i]) && stencil[i] > 0 && isfinite(stencil[i]);
    for (int field = 1; field < 5; ++field) {
        const double weight = stencil[size_t(field) * n + i];
        good = good && weight >= 0 && isfinite(weight);
    }
    if (!good) atomicOr(bad, 1);
}

int blas_code(cublasStatus_t status) {
    return status == CUBLAS_STATUS_SUCCESS ? 0 : 10000 + status;
}

// Drain the stream even after an enqueue failure, before borrowed host
// buffers expire. Host-mode cuBLAS reductions complete their scalar copy
// before returning.
int finish(Pcg& p, int status) {
    cudaError_t complete = cudaStreamSynchronize(p.stream);
    return status != 0 ? status : complete;
}

int precondition(Pcg& p, bool restart) {
    int code;
    if (p.hierarchy.storage) {
        code = p.hierarchy.cycle(p.stream, p.gauge);
    } else {
        jacobi<<<blocks(p.count), block_size, 0, p.stream>>>(
            p.stencil, p.residual(), p.preconditioned(), p.count);
        code = cudaGetLastError();
    }
    if (code) return finish(p, code);
    double next = 0.0;
    code = blas_code(cublasDdot(p.blas, p.count, p.residual(), 1, p.preconditioned(), 1, &next));
    if (code) return finish(p, code);
    if (!std::isfinite(next) || next <= 0.0) return -1;
    if (restart) {
        code = cudaMemcpyAsync(p.direction(), p.preconditioned(), p.vector_size(),
                               cudaMemcpyDeviceToDevice, p.stream);
    } else {
        double beta = next / p.rz;
        if (!std::isfinite(beta)) return -1;
        next_direction<<<blocks(p.count), block_size, 0, p.stream>>>(
            p.direction(), p.preconditioned(), beta, p.count);
        code = cudaGetLastError();
    }
    p.rz = next;
    return finish(p, code);
}

extern "C" int rheon_cuda_pcg_create(int nx, int ny, int count, Pcg** output) {
    *output = nullptr;
    int available = 0;
    cudaError_t code = cudaGetDeviceCount(&available);
    if (code == cudaErrorNoDevice || (code == cudaSuccess && available == 0)) return -3;
    if (code) return code;
    constexpr int device = 0; // First CUDA-visible device.
    DeviceScope scope(device);
    if (scope.status) return scope.status;
    cudaDeviceProp properties{};
    code = cudaGetDeviceProperties(&properties, device);
    if (code) return code;
    if (properties.major * 10 + properties.minor < 75) return -2;
    std::unique_ptr<Pcg> p(new (std::nothrow) Pcg(device, nx, ny, count));
    if (!p) return cudaErrorMemoryAllocation;
    int status = cudaStreamCreateWithFlags(&p->stream, cudaStreamNonBlocking);
    if (!status) status = blas_code(cublasCreate(&p->blas));
    if (!status) status = blas_code(cublasSetStream(p->blas, p->stream));
    if (!status) status = blas_code(cublasSetPointerMode(p->blas, CUBLAS_POINTER_MODE_HOST));
    if (!status) status = cudaMalloc(&p->stencil, p->vector_size() * 5);
    if (!status) status = cudaMalloc(&p->vectors, p->vector_size() * 5);
    if (!status) *output = p.release();
    return status;
}

// Turns the solver into multigrid, or replaces its levels.
extern "C" int rheon_cuda_pcg_levels(Pcg* p, int levels, const int* counts, const int* first,
                                     size_t length) {
    DeviceScope scope(p->device);
    if (scope.status) return scope.status;
    int code = p->hierarchy.allocate(p->finest(), levels, counts, first, length);
    return finish(*p, code);
}

extern "C" void rheon_cuda_pcg_destroy(Pcg* p) {
    DeviceScope scope(p->device);
    delete p;
}

extern "C" int rheon_cuda_pcg_start(Pcg* p, const double* const* fields, const double* rhs, int gauge) {
    DeviceScope scope(p->device);
    if (scope.status) return scope.status;
    if (gauge < -1 || gauge >= p->count || (gauge >= 0 && !p->hierarchy.storage)) return -4;
    p->gauge = gauge;
    int code = 0;
    for (int field = 0; field < 5 && !code; ++field) {
        code = cudaMemcpyAsync(p->stencil + size_t(field) * p->count, fields[field], p->vector_size(),
                               cudaMemcpyHostToDevice, p->stream);
    }
    if (!code) code = cudaMemcpyAsync(p->residual(), rhs, p->vector_size(),
                                     cudaMemcpyHostToDevice, p->stream);
    if (!code) code = cudaMemsetAsync(p->pressure(), 0, p->vector_size(), p->stream);
    // Checking the copies is much faster than checking on the host. The first
    // direction gets written later, so its memory is free.
    int bad = 0;
    int* found = reinterpret_cast<int*>(p->direction());
    if (!code) code = cudaMemsetAsync(found, 0, sizeof(int), p->stream);
    if (!code) {
        find_bad_input<<<blocks(p->count), block_size, 0, p->stream>>>(
            p->stencil, p->residual(), p->count, found);
        code = cudaGetLastError();
    }
    if (!code) code = cudaMemcpyAsync(&bad, found, sizeof(int), cudaMemcpyDeviceToHost, p->stream);
    code = finish(*p, code);
    if (!code && bad) return -4;
    if (!code && p->hierarchy.storage) code = p->hierarchy.prepare(p->stream);
    if (code) return finish(*p, code);
    return precondition(*p, true);
}

// Replaces the zero pressure of a started solve.
extern "C" int rheon_cuda_pcg_seed(Pcg* p, const double* pressure) {
    DeviceScope scope(p->device);
    if (scope.status) return scope.status;
    int code = cudaMemcpyAsync(p->pressure(), pressure, p->vector_size(),
                               cudaMemcpyHostToDevice, p->stream);
    return finish(*p, code);
}

// Without columns only the first count is read.
extern "C" int rheon_cuda_pcg_correct(Pcg* p, const int* counts, const int* const* integers,
                                      const double* const* reals) {
    DeviceScope scope(p->device);
    if (scope.status) return scope.status;
    return finish(*p, p->correction.upload(p->stream, counts, integers, reals));
}

extern "C" int rheon_cuda_pcg_advance(Pcg* p, double* norm) {
    DeviceScope scope(p->device);
    if (scope.status) return scope.status;
    mg::apply<<<blocks(p->count), block_size, 0, p->stream>>>(
        p->finest(), p->direction(), p->product(), p->gauge);
    int code = cudaGetLastError();
    if (!code) code = p->correction.add(p->stream, p->direction(), p->product(), p->gauge);
    if (code) return finish(*p, code);
    double curvature = 0.0;
    code = blas_code(cublasDdot(p->blas, p->count, p->direction(), 1, p->product(), 1, &curvature));
    if (code) return finish(*p, code);
    if (!std::isfinite(curvature) || curvature <= 0.0) return -1;
    double alpha = p->rz / curvature;
    if (!std::isfinite(alpha)) return -1;
    update<<<blocks(p->count), block_size, 0, p->stream>>>(
        p->pressure(), p->residual(), p->direction(), p->product(), alpha, p->count);
    code = cudaGetLastError();
    if (!code) code = blas_code(cublasDnrm2(p->blas, p->count, p->residual(), 1, norm));
    if (!code && !std::isfinite(*norm)) code = -1;
    return finish(*p, code);
}

extern "C" int rheon_cuda_pcg_continue(Pcg* p, const double* replacement) {
    DeviceScope scope(p->device);
    if (scope.status) return scope.status;
    if (replacement) {
        int code = cudaMemcpyAsync(p->residual(), replacement, p->vector_size(),
                                   cudaMemcpyHostToDevice, p->stream);
        if (code) return finish(*p, code);
    }
    return precondition(*p, replacement != nullptr);
}

extern "C" int rheon_cuda_pcg_read(Pcg* p, double* pressure) {
    DeviceScope scope(p->device);
    if (scope.status) return scope.status;
    int code = cudaMemcpyAsync(pressure, p->pressure(), p->vector_size(),
                               cudaMemcpyDeviceToHost, p->stream);
    return finish(*p, code);
}

#include "cut_strain.cuh"
#include "cut_momentum.cuh"
#include "sweep.cuh"
#include "flow.cuh"
#include "cut_phase.cuh"
#include "cut_projection.cuh"
#include "channel.cuh"
