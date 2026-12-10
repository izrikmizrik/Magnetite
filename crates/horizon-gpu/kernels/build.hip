// A build's plan as a dense grid: each thread one block of the plan's frame, each answer the palette index
// of what goes there (0: nothing), bit for bit with `horizon_gpu::build::cell` (the CPU reference). The ops
// are walked in order and the last that places a block wins, as the CPU's map insertions do.
//
// Op layout (src/build.rs, `Op::encode`): 16 ints then 4 doubles.
//   ints:  kind, palette, a0..a5 (box: lo/hi; shapes: center, then size fields), flags, extra...
//   kinds: 0 box, 1 cylinder, 2 sphere, 3 cone, 4 column fill (flatten / smooth)
#include "common.h"

#define OP_INTS 16
#define OP_DOUBLES 4

__device__ static inline double square(double v) { return v * v; }

__device__ static inline int ceil_i(double v) { return (int)__builtin_ceil(v); }

__device__ static inline int abs_i(int v) { return v < 0 ? -v : v; }

// The palette index op `o` puts at (x, y, z), or 0.
__device__ static int op_cell(const int* ints, const double* reals, const int* goals, const int* grounds,
                              int x, int y, int z) {
    int kind = ints[0];
    int palette = ints[1];
    if (kind == 0) {
        // Box: lo (2..4), hi (5..7), mode (8): 0 solid, 1 hollow, 2 walls, 3 outline, 4 floor.
        if (x < ints[2] || y < ints[3] || z < ints[4] || x > ints[5] || y > ints[6] || z > ints[7]) {
            return 0;
        }
        int on_x = x == ints[2] || x == ints[5];
        int on_y = y == ints[3] || y == ints[6];
        int on_z = z == ints[4] || z == ints[7];
        int mode = ints[8];
        int keep = mode == 0   ? 1
                   : mode == 1 ? (on_x || on_y || on_z)
                   : mode == 2 ? (on_x || on_z)
                   : mode == 3 ? (on_x + on_y + on_z) >= 2
                               : y == ints[3];
        return keep ? palette : 0;
    }
    if (kind == 1 || kind == 2) {
        // Cylinder (1): center 2..4, height 5, r_ceil 6, hollow 7; outer, inner in reals 0, 1.
        // Sphere (2): center 2..4, y_start 5, r_ceil 6, hollow 7; outer, inner in reals 0, 1.
        int dx = x - ints[2], dy = y - ints[3], dz = z - ints[4];
        int r_ceil = ints[6];
        if (abs_i(dx) > r_ceil || abs_i(dz) > r_ceil) {
            return 0;
        }
        double d2;
        if (kind == 1) {
            if (dy < 0 || dy >= ints[5]) {
                return 0;
            }
            d2 = (double)(dx * dx + dz * dz);
        } else {
            if (dy < ints[5] || dy > r_ceil) {
                return 0;
            }
            d2 = (double)(dx * dx + dy * dy + dz * dz);
        }
        return d2 <= reals[0] && (!ints[7] || d2 >= reals[1]) ? palette : 0;
    }
    if (kind == 3) {
        // Cone: center 2..4, height 5, hollow 7; radius in reals 0.
        int dx = x - ints[2], dy = y - ints[3], dz = z - ints[4];
        int height = ints[5];
        if (dy < 0 || dy >= height) {
            return 0;
        }
        double frac = height == 1 ? 0.0 : 1.0 - (double)dy / (double)height;
        double r = reals[0] * frac;
        int r_ceil = ceil_i(r);
        if (abs_i(dx) > r_ceil || abs_i(dz) > r_ceil) {
            return 0;
        }
        double outer = square(r + 0.35);
        double inner = square(r - 0.85 > 0.0 ? r - 0.85 : 0.0);
        double d2 = (double)(dx * dx + dz * dz);
        return d2 <= outer && (!ints[7] || d2 >= inner || dy == height - 1) ? palette : 0;
    }
    if (kind == 4) {
        // Column fill: columns x0 (2), z0 (3), width (4), depth (5); goals and grounds start at offset 6;
        // palettes: top (1), dirt (7), air (8). A column without ground (I32_MIN) is left alone.
        int cx = x - ints[2], cz = z - ints[3];
        if (cx < 0 || cz < 0 || cx >= ints[4] || cz >= ints[5]) {
            return 0;
        }
        long long column = (long long)ints[6] + (long long)cz * ints[4] + cx;
        int cur = grounds[column];
        int goal = goals[column];
        if (cur == I32_MIN) {
            return 0;
        }
        if (cur < goal) {
            if (y <= cur || y > goal) {
                return 0;
            }
            return y == goal ? palette : ints[7];
        }
        if (cur > goal) {
            if (y < goal || y > cur) {
                return 0;
            }
            return y == goal ? palette : ints[8];
        }
        return 0;
    }
    return 0;
}

// One thread a block of the frame `origin + [0, size)`, x fastest, then z, then y.
extern "C" __global__ void build_plan(const int* ints, const double* reals, int ops, const int* goals,
                                      const int* grounds, int ox, int oy, int oz, int sx, int sy, int sz,
                                      unsigned short* out) {
    long long i = THREAD_INDEX();
    long long cells = (long long)sx * sy * sz;
    if (i >= cells) {
        return;
    }
    int x = ox + (int)(i % sx);
    int z = oz + (int)((i / sx) % sz);
    int y = oy + (int)(i / ((long long)sx * sz));
    int answer = 0;
    for (int o = 0; o < ops; o++) {
        int hit = op_cell(ints + (long long)o * OP_INTS, reals + (long long)o * OP_DOUBLES, goals, grounds, x,
                          y, z);
        if (hit) {
            answer = hit;
        }
    }
    out[i] = (unsigned short)answer;
}
