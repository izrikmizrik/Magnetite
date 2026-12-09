// Vanilla 26.3 Perlin noise stacks, bit for bit with horizon-core's CPU code.
//
// The same source builds for HIP (hipcc --genco) and CUDA (nvcc --ptx); see
// common.h for the floating-point rules.
#include "common.h"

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
    long long i = THREAD_INDEX();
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
        float sample = perlin_get3(tables + layer * 256, f, false, 0.0, x * frequency, y * frequency, z * frequency);
        value += amplitudes[layer] * sample;
    }
    out[i] = value;
}
