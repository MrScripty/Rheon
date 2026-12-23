// Sparse symmetric correction of the voxel operator, a signed sum of c cᵀ.
// See correction.rs for the layout and its checks.
#pragma once

namespace lowrank {
struct View {
    int columns, segments, entries, rows, row_entries;
    const int *cells, *segment, *column, *row, *row_start, *row_column;
    const double *weight, *sign, *row_weight;
    double *partial, *value;
};

__global__ void add_segments(View a, const double* x) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= a.segments) return;
    double sum = 0.0;
    for (int e = a.segment[i]; e < a.segment[i + 1]; ++e) {
        const int below = a.cells[2 * e + 1];
        sum += a.weight[e] * (x[a.cells[2 * e]] - (below < 0 ? 0.0 : x[below]));
    }
    a.partial[i] = sum;
}

__global__ void add_columns(View a) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= a.columns) return;
    double sum = 0.0;
    for (int s = a.column[i]; s < a.column[i + 1]; ++s) sum += a.partial[s];
    a.value[i] = a.sign[i] * sum;
}

__global__ void add_rows(View a, double* y, int gauge) {
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= a.rows || a.row[i] == gauge) return;
    double sum = 0.0;
    for (int e = a.row_start[i]; e < a.row_start[i + 1]; ++e) {
        sum += a.row_weight[e] * a.value[a.row_column[e]];
    }
    y[a.row[i]] += sum;
}

struct Correction {
    View view{};
    // Kept between solves. It only grows.
    char* storage = nullptr;
    size_t capacity = 0;

    ~Correction() { if (storage) cudaFree(storage); }

    int upload(cudaStream_t stream, const int* counts, const int* const* integers,
               const double* const* reals) {
        view = {};
        if (counts[0] == 0) return 0;
        View v{};
        v.columns = counts[0];
        v.segments = counts[1];
        v.entries = counts[2];
        v.rows = counts[3];
        v.row_entries = counts[4];
        const size_t real[] = {size_t(v.entries), size_t(v.columns), size_t(v.row_entries)};
        const size_t whole[] = {size_t(2) * v.entries, size_t(v.segments) + 1,
                                size_t(v.columns) + 1, size_t(v.rows),
                                size_t(v.rows) + 1, size_t(v.row_entries)};
        size_t bytes = (size_t(v.segments) + v.columns) * sizeof(double);
        for (size_t n : real) bytes += n * sizeof(double);
        for (size_t n : whole) bytes += n * sizeof(int);
        if (bytes > capacity) {
            if (storage) cudaFree(storage);
            storage = nullptr;
            capacity = 0;
            if (int code = cudaMalloc(&storage, bytes + bytes / 4)) return code;
            capacity = bytes + bytes / 4;
        }
        // Doubles come first, so that every array is aligned.
        char* next = storage;
        v.partial = reinterpret_cast<double*>(next);
        next += v.segments * sizeof(double);
        v.value = reinterpret_cast<double*>(next);
        next += v.columns * sizeof(double);
        const double** real_out[] = {&v.weight, &v.sign, &v.row_weight};
        for (int i = 0; i < 3; ++i) {
            *real_out[i] = reinterpret_cast<double*>(next);
            if (int code = cudaMemcpyAsync(next, reals[i], real[i] * sizeof(double),
                                           cudaMemcpyHostToDevice, stream)) return code;
            next += real[i] * sizeof(double);
        }
        const int** whole_out[] = {&v.cells, &v.segment, &v.column,
                                   &v.row, &v.row_start, &v.row_column};
        for (int i = 0; i < 6; ++i) {
            *whole_out[i] = reinterpret_cast<int*>(next);
            if (int code = cudaMemcpyAsync(next, integers[i], whole[i] * sizeof(int),
                                           cudaMemcpyHostToDevice, stream)) return code;
            next += whole[i] * sizeof(int);
        }
        view = v;
        return 0;
    }

    int add(cudaStream_t stream, const double* x, double* y, int gauge) const {
        if (view.columns == 0) return 0;
        add_segments<<<blocks(view.segments), block_size, 0, stream>>>(view, x);
        if (int code = cudaGetLastError()) return code;
        add_columns<<<blocks(view.columns), block_size, 0, stream>>>(view);
        if (int code = cudaGetLastError()) return code;
        add_rows<<<blocks(view.rows), block_size, 0, stream>>>(view, y, gauge);
        return cudaGetLastError();
    }
};
} // namespace lowrank
