// Vanilla 26.3 Perlin noise stacks, bit for bit with horizon-core's CPU code.
//
// The same source builds for HIP (hipcc --genco) and CUDA (nvcc --ptx). Both
// must be built with contraction off (-ffp-contract=off / -fmad=false): a fused
// multiply-add rounds once where the CPU rounds twice, and the result differs.
// Keep every expression in horizon-core's order; a rearrangement changes bits.
//
// Coordinates are f64, the interpolation is f32 (noise/mod.rs).

// HIP builds with -nogpuinc: no host or runtime headers, whose C++ library
// clashes with clang's HIP wrappers under newer MSVC. The few names the
// kernels need are defined here instead.
#if defined(__HIP__)
#define __device__ __attribute__((device))
#define __global__ __attribute__((global))
#define __constant__ __attribute__((constant))
#define THREAD_INDEX()                                                                     \
    ((int)(__builtin_amdgcn_workgroup_id_x() * __builtin_amdgcn_workgroup_size_x() +       \
           __builtin_amdgcn_workitem_id_x()))
#define floor(x) __builtin_floor(x)
#else
#define THREAD_INDEX() ((int)(blockIdx.x * blockDim.x + threadIdx.x))
#endif

typedef unsigned char u8;
typedef unsigned int u32;

// f64 immediately below 2^24: `wrap`'s fast-path bound.
#define WRAP_HALF 16777215.999999998
#define WRAP_PERIOD 33554432.0

__device__ static double wrap(double value) {
    if (value >= -WRAP_HALF && value < WRAP_HALF) {
        return value;
    }
    return value - floor(value / WRAP_PERIOD + 0.5) * WRAP_PERIOD;
}

// Rust's `value as i32`: truncate, saturate, NaN to 0.
__device__ static int rust_f64_as_i32(double value) {
    if (value != value) {
        return 0;
    }
    if (value >= 2147483648.0) {
        return 2147483647;
    }
    if (value <= -2147483649.0) {
        return (int)0x80000000u;
    }
    return (int)value;
}

// horizon-core geometry::floor_i32.
__device__ static int floor_i32(double value) {
    int truncated = rust_f64_as_i32(value);
    if (value < (double)truncated) {
        return truncated == (int)0x80000000u ? truncated : truncated - 1;
    }
    return truncated;
}

__device__ static float smoothstep(float v) {
    return v * v * v * (v * (v * 6.0f - 15.0f) + 10.0f);
}

__device__ static float lerp1(float delta, float start, float end) {
    return start + delta * (end - start);
}

__device__ static float lerp2(float a, float b, float v0, float v1, float v2, float v3) {
    return lerp1(b, lerp1(a, v0, v1), lerp1(a, v2, v3));
}

// noise::GRADIENTS, Perlin's sixteen directions.
__constant__ static const signed char GRADIENTS[16][3] = {
    {1, 1, 0}, {-1, 1, 0}, {1, -1, 0}, {-1, -1, 0},
    {1, 0, 1}, {-1, 0, 1}, {1, 0, -1}, {-1, 0, -1},
    {0, 1, 1}, {0, -1, 1}, {0, 1, -1}, {0, -1, -1},
    {1, 1, 0}, {0, -1, 1}, {-1, 1, 0}, {0, -1, -1},
};

// Wrapping i32 addition, as `i32::wrapping_add`.
__device__ static int wadd(int a, int b) {
    return (int)((u32)a + (u32)b);
}

__device__ static int permute(const u8* table, int index) {
    return (int)table[index & 255];
}

// PerlinNoise::get3 for one layer: `offsets` are the table's three offsets.
__device__ static float perlin_get3(const u8* table, const double* offsets, double x, double y, double z) {
    double sx = wrap(x) + offsets[0];
    double sy = wrap(y) + offsets[1];
    double sz = wrap(z) + offsets[2];
    int cx = floor_i32(sx);
    int cy = floor_i32(sy);
    int cz = floor_i32(sz);
    float px = (float)(sx - (double)cx);
    float py = (float)(sy - (double)cy);
    float pz = (float)(sz - (double)cz);

    int p = permute(table, cx);
    int q = permute(table, wadd(cx, 1));
    int lower = permute(table, wadd(p, cy));
    int upper = permute(table, wadd(wadd(p, cy), 1));
    int lower_x = permute(table, wadd(q, cy));
    int upper_x = permute(table, wadd(wadd(q, cy), 1));
    int rows[8] = {lower, lower_x, upper, upper_x, lower, lower_x, upper, upper_x};

    float values[8];
    for (int i = 0; i < 8; i++) {
        int index = permute(table, wadd(wadd(rows[i], cz), i / 4)) & 15;
        float gx = (float)GRADIENTS[index][0];
        float gy = (float)GRADIENTS[index][1];
        float gz = (float)GRADIENTS[index][2];
        float dx = px - (float)(i & 1);
        float dy = py - (float)((i >> 1) & 1);
        float dz = pz - (float)((i >> 2) & 1);
        values[i] = gx * dx + gy * dy + gz * dz;
    }
    float fx = smoothstep(px);
    float fy = smoothstep(py);
    float fz = smoothstep(pz);
    return lerp1(
        fz,
        lerp2(fx, fy, values[0], values[1], values[2], values[3]),
        lerp2(fx, fy, values[4], values[5], values[6], values[7]));
}

// NoiseStack::get3 over plain Perlin layers, one point per thread.
//   tables:      layer_count * 256 permutation bytes
//   layer_f64:   layer_count * 4 (offset x, y, z, frequency)
//   amplitudes:  layer_count
//   points:      count * 3 (x, y, z)
extern "C" __global__ void perlin_stack_get3(
    const u8* tables,
    const double* layer_f64,
    const float* amplitudes,
    int layer_count,
    const double* points,
    float* out,
    int count) {
    int i = THREAD_INDEX();
    if (i >= count) {
        return;
    }
    double x = points[i * 3];
    double y = points[i * 3 + 1];
    double z = points[i * 3 + 2];
    float value = 0.0f;
    for (int layer = 0; layer < layer_count; layer++) {
        const double* f = layer_f64 + layer * 4;
        double frequency = f[3];
        float sample = perlin_get3(tables + layer * 256, f, x * frequency, y * frequency, z * frequency);
        value += amplitudes[layer] * sample;
    }
    out[i] = value;
}
