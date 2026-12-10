// Traced light: each thread one ray, its shares added to every cell it passes through, bit for bit with
// `horizon_gpu::light::trace` (the CPU reference). Whole numbers only, and adds of whole numbers come out
// the same in any order, so atomic adds from many threads give the CPU's sums.
//
// Ray layout (src/light.rs, `HipLight::trace`): 11 ints: from x y z, dir x y z, energy, steps, r g b.
#include "common.h"

#define UNIT 4096
#define STEP (UNIT / 4)
#define RAY_INTS 11

// Rust's div_euclid by UNIT: the cell a fixed-point coordinate is in.
__device__ static inline int cell_of(int v) {
    int q = v / UNIT;
    return (v % UNIT < 0) ? q - 1 : q;
}

__device__ static inline void add(unsigned int* p, unsigned int v) {
    __atomic_fetch_add(p, v, __ATOMIC_RELAXED);
}

extern "C" __global__ void light_trace(const int* rays, int count, const unsigned char* solid,
                                       const unsigned char* albedo, int sx, int sy, int sz,
                                       unsigned int* energy_out, unsigned int* rgb_out) {
    long long t = THREAD_INDEX();
    if (t >= count) {
        return;
    }
    const int* r = rays + t * RAY_INTS;
    int pos[3] = {r[0], r[1], r[2]};
    int dir[3] = {r[3], r[4], r[5]};
    unsigned int energy = (unsigned int)r[6];
    unsigned int steps = (unsigned int)r[7];
    unsigned int color[3] = {(unsigned int)r[8], (unsigned int)r[9], (unsigned int)r[10]};
    int bounced = 0;
    int entered = 0;
    int cell[3] = {cell_of(pos[0]), cell_of(pos[1]), cell_of(pos[2])};
    unsigned int total = steps > 0 ? steps : 1;
    for (unsigned int step = 0; step < steps; step++) {
        int next[3] = {pos[0] + dir[0] / (UNIT / STEP), pos[1] + dir[1] / (UNIT / STEP),
                       pos[2] + dir[2] / (UNIT / STEP)};
        int to[3] = {cell_of(next[0]), cell_of(next[1]), cell_of(next[2])};
        if (to[0] != cell[0] || to[1] != cell[1] || to[2] != cell[2]) {
            int inside = to[0] >= 0 && to[0] < sx && to[1] >= 0 && to[1] < sy && to[2] >= 0 && to[2] < sz;
            if (!inside) {
                if (entered) {
                    return;
                }
                pos[0] = next[0];
                pos[1] = next[1];
                pos[2] = next[2];
                cell[0] = to[0];
                cell[1] = to[1];
                cell[2] = to[2];
                continue;
            }
            entered = 1;
            long long i = to[0] + (long long)sx * (to[2] + (long long)sz * to[1]);
            if (solid[i] != 0) {
                if (bounced) {
                    return;
                }
                bounced = 1;
                unsigned int a[3] = {albedo[i * 3], albedo[i * 3 + 1], albedo[i * 3 + 2]};
                unsigned int back = (a[0] + a[1] + a[2]) / 3;
                unsigned int top = a[0] > a[1] ? a[0] : a[1];
                top = top > a[2] ? top : a[2];
                top = top > 1 ? top : 1;
                energy = energy / 2 * back / 255;
                for (int k = 0; k < 3; k++) {
                    color[k] = (color[k] * a[k]) / top;
                    if (to[k] != cell[k]) {
                        dir[k] = -dir[k];
                    }
                }
                // As the CPU's `continue`: position and cell stay where they were.
                continue;
            }
            unsigned long long left = (unsigned long long)(total - step);
            unsigned int share = (unsigned int)((unsigned long long)energy * left / (unsigned long long)total);
            if (share > 0) {
                add(energy_out + i, share);
                for (int k = 0; k < 3; k++) {
                    add(rgb_out + i * 3 + k, share / 255 * color[k]);
                }
            }
            cell[0] = to[0];
            cell[1] = to[1];
            cell[2] = to[2];
        }
        pos[0] = next[0];
        pos[1] = next[1];
        pos[2] = next[2];
    }
}
