// Shared by the kernels: Rust's number semantics and vanilla 26.3's Perlin
// noise, bit for bit with horizon-core's CPU code.
//
// Every kernel builds with contraction off (-ffp-contract=off for HIP,
// -fmad=false for CUDA): a fused multiply-add rounds once where the CPU rounds
// twice. Keep every expression in horizon-core's order.
#pragma once

// HIP builds with -nogpuinc: no host or runtime headers, whose C++ library
// clashes with clang's HIP wrappers under newer MSVC. The few names the
// kernels need are defined here instead.
#if defined(__HIP__)
#define __device__ __attribute__((device))
#define __global__ __attribute__((global))
#define __constant__ __attribute__((constant))
#define __shared__ __attribute__((shared))
#define LOCAL_INDEX() ((int)__builtin_amdgcn_workitem_id_x())
#define THREAD_INDEX()                                                                     \
    ((long long)__builtin_amdgcn_workgroup_id_x() * __builtin_amdgcn_workgroup_size_x() + \
     __builtin_amdgcn_workitem_id_x())
#define floor(x) __builtin_floor(x)
#define sqrt_f64(x) __builtin_sqrt(x)
#else
#define THREAD_INDEX() ((long long)blockIdx.x * blockDim.x + threadIdx.x)
#define LOCAL_INDEX() ((int)threadIdx.x)
#define sqrt_f64(x) sqrt(x)
#endif

typedef unsigned char u8;
typedef unsigned int u32;

// f64 immediately below 2^24: `wrap`'s fast-path bound.
#define WRAP_HALF 16777215.999999998
#define WRAP_PERIOD 33554432.0
#define I32_MIN ((int)0x80000000u)
#define I32_MAX 2147483647

__device__ static inline double wrap(double value) {
    if (value >= -WRAP_HALF && value < WRAP_HALF) {
        return value;
    }
    return value - floor(value / WRAP_PERIOD + 0.5) * WRAP_PERIOD;
}

// Rust's `value as i32`: truncate, saturate, NaN to 0.
__device__ static inline int rust_f64_as_i32(double value) {
    if (value != value) {
        return 0;
    }
    if (value >= 2147483648.0) {
        return I32_MAX;
    }
    if (value <= -2147483649.0) {
        return I32_MIN;
    }
    return (int)value;
}

// horizon-core geometry::floor_i32.
__device__ static inline int floor_i32(double value) {
    int truncated = rust_f64_as_i32(value);
    if (value < (double)truncated) {
        return truncated == I32_MIN ? truncated : truncated - 1;
    }
    return truncated;
}

__device__ static inline float f32_bits(u32 bits) {
    return __builtin_bit_cast(float, bits);
}
__device__ static inline u32 bits_f32(float value) {
    return __builtin_bit_cast(u32, value);
}
__device__ static inline bool is_nan(float value) {
    return value != value;
}

// Wrapping i32 arithmetic, as `i32::wrapping_*`.
__device__ static inline int wadd(int a, int b) {
    return (int)((u32)a + (u32)b);
}
__device__ static inline int wsub(int a, int b) {
    return (int)((u32)a - (u32)b);
}
__device__ static inline int wmul(int a, int b) {
    return (int)((u32)a * (u32)b);
}

__device__ static inline float smoothstep(float v) {
    return v * v * v * (v * (v * 6.0f - 15.0f) + 10.0f);
}

__device__ static inline float lerp1(float delta, float start, float end) {
    return start + delta * (end - start);
}

__device__ static inline float lerp2(float a, float b, float v0, float v1, float v2, float v3) {
    return lerp1(b, lerp1(a, v0, v1), lerp1(a, v2, v3));
}

__device__ static inline float lerp3(float fx, float fy, float fz, const float* v) {
    return lerp1(fz, lerp2(fx, fy, v[0], v[1], v[2], v[3]), lerp2(fx, fy, v[4], v[5], v[6], v[7]));
}

// noise::GRADIENTS, Perlin's sixteen directions.
__constant__ static const signed char GRADIENTS[16][3] = {
    {1, 1, 0}, {-1, 1, 0}, {1, -1, 0}, {-1, -1, 0},
    {1, 0, 1}, {-1, 0, 1}, {1, 0, -1}, {-1, 0, -1},
    {0, 1, 1}, {0, -1, 1}, {0, 1, -1}, {0, -1, -1},
    {1, 1, 0}, {0, -1, 1}, {-1, 1, 0}, {0, -1, -1},
};

__device__ static inline int permute(const u8* table, int index) {
    return (int)table[index & 255];
}

// PerlinNoise::gradient_indices_at.
__device__ static inline void gradient_indices(const u8* table, int cx, int cy, int cz, int* out) {
    int p = permute(table, cx);
    int q = permute(table, wadd(cx, 1));
    int lower = permute(table, wadd(p, cy));
    int upper = permute(table, wadd(wadd(p, cy), 1));
    int lower_x = permute(table, wadd(q, cy));
    int upper_x = permute(table, wadd(wadd(q, cy), 1));
    int rows[8] = {lower, lower_x, upper, upper_x, lower, lower_x, upper, upper_x};
    for (int i = 0; i < 8; i++) {
        out[i] = permute(table, wadd(wadd(rows[i], cz), i / 4)) & 15;
    }
}

// PerlinNoise::sample: corner dots `g . (p - corner)` in x, y, z order, then
// the fades (the Y fade from `fade_y_input`, unsmeared for smeared noise).
__device__ static inline float perlin_sample(
    const u8* table, int cx, int cy, int cz, float px, float py, float pz, float fade_y_input) {
    int index[8];
    gradient_indices(table, cx, cy, cz, index);
    float values[8];
    for (int i = 0; i < 8; i++) {
        float gx = (float)GRADIENTS[index[i]][0];
        float gy = (float)GRADIENTS[index[i]][1];
        float gz = (float)GRADIENTS[index[i]][2];
        values[i] = gx * (px - (float)(i & 1)) + gy * (py - (float)((i >> 1) & 1)) +
                    gz * (pz - (float)((i >> 2) & 1));
    }
    return lerp3(smoothstep(px), smoothstep(fade_y_input), smoothstep(pz), values);
}

// perlin::compute_fudge_y.
__device__ static inline double compute_fudge_y(double input_y, double relative_y, double scale) {
    double limited_y = (input_y >= 0.0 && input_y < relative_y) ? input_y : relative_y;
    // f64::from(1e-7_f32)
    return (double)floor_i32(limited_y / scale + (double)1e-7f) * scale;
}

// PerlinNoise::get3 (smear < 0: plain) or SmearedPerlinNoise::get3.
__device__ static inline float perlin_get3(
    const u8* table, const double* offsets, bool smeared, double smear, double x, double y, double z) {
    double sx = wrap(x) + offsets[0];
    double sy = wrap(y) + offsets[1];
    double sz = wrap(z) + offsets[2];
    int cx = floor_i32(sx);
    int cy = floor_i32(sy);
    int cz = floor_i32(sz);
    double rx = sx - (double)cx;
    double ry = sy - (double)cy;
    double rz = sz - (double)cz;
    float py = smeared ? (float)(ry - compute_fudge_y(y, ry, smear)) : (float)ry;
    return perlin_sample(table, cx, cy, cz, (float)rx, py, (float)rz, (float)ry);
}

// PerlinNoise::add_volume's value at one point (the bulk path): the XZ dot
// first, then the Y term, as `xz_dots[i] + y_gradients[i] * (dy - j)`.
__device__ static inline float perlin_bulk(
    const u8* table, const double* offsets, bool smeared, double smear,
    double input_x, double input_y, double input_z) {
    double shifted_y = wrap(input_y) + offsets[1];
    int cell_y = floor_i32(shifted_y);
    double dy = shifted_y - (double)cell_y;
    float fade_y = smoothstep((float)dy);
    float offset_y = smeared ? (float)(dy - compute_fudge_y(input_y, dy, smear)) : (float)dy;
    double shifted_z = wrap(input_z) + offsets[2];
    int cell_z = floor_i32(shifted_z);
    float dz = (float)(shifted_z - (double)cell_z);
    float fade_z = smoothstep(dz);
    double shifted_x = wrap(input_x) + offsets[0];
    int cell_x = floor_i32(shifted_x);
    float dx = (float)(shifted_x - (double)cell_x);
    float fade_x = smoothstep(dx);
    int index[8];
    gradient_indices(table, cell_x, cell_y, cell_z, index);
    float values[8];
    for (int i = 0; i < 8; i++) {
        float gx = (float)GRADIENTS[index[i]][0];
        float gy = (float)GRADIENTS[index[i]][1];
        float gz = (float)GRADIENTS[index[i]][2];
        float xz_dot = gx * (dx - (float)(i & 1)) + gz * (dz - (float)((i >> 2) & 1));
        values[i] = xz_dot + gy * (offset_y - (float)((i >> 1) & 1));
    }
    return lerp3(fade_x, fade_y, fade_z, values);
}
