// The noise aquifer (horizon-world worldgen/aquifer/noise_based.rs), chunk by
// chunk: the cells' random locations, their fluid statuses, then every block's
// substance. Each step repeats the CPU code's arithmetic in its order; see
// src/aquifer.rs, which runs the steps and the five noise programs between them.
#include "common.h"

typedef unsigned long long u64;
typedef long long i64;

#define WAY_BELOW_MIN_Y (-32512)
// 1 - 44/25, as the CPU computes it.
#define FLOWING_UPDATE_SIMILARITY (1.0 - 44.0 / 25.0)

// The cell grid of one chunk: 3 by `gsy` by 3 cells from (gx0, gy0, gz0), the
// first chunk's grid shifted by each chunk's origin.
struct Grid {
    int gsy;
    int gy0;
    // The surface table: TQX by TQZ quart columns from (qx0, qz0) of the chunk.
    int qx0_offset;
    int qz0_offset;
    int tqx;
    int tqz;
};

// The picker and the three states it hands out: default fluid, lava, air.
struct Fluids {
    int sea_level;
    int default_fluid;
    int lava;
    int air;
    int disabled;
    // Per state above: bit 0 air, bit 1 water, bit 2 lava.
    int classes[3];
};

#define CLASS_AIR 1
#define CLASS_WATER 2
#define CLASS_LAVA 4

__device__ static inline int classify(const Fluids* f, int state) {
    if (state == f->default_fluid) return f->classes[0];
    if (state == f->lava) return f->classes[1];
    if (state == f->air) return f->classes[2];
    return 0;
}

__device__ static inline int div_euclid(int a, int b) {
    int q = a / b;
    if (a % b < 0) q -= 1;
    return q;
}

// GlobalFluidPicker::compute: (level, state) by y alone.
__device__ static inline void pick(const Fluids* f, int y, int* level, int* state) {
    int lava_below = -54 < f->sea_level ? -54 : f->sea_level;
    if (f->disabled) {
        *level = -4064;
        *state = f->air;
    } else if (y < lava_below) {
        *level = -54;
        *state = f->lava;
    } else {
        *level = f->sea_level;
        *state = f->default_fluid;
    }
}

__device__ static inline int fluid_at(int level, int state, int y, int air) {
    return y < level ? state : air;
}

// Xoroshiro128++ from (lo, hi), as XoroshiroRandom::from_state.
struct Xoroshiro {
    u64 lo;
    u64 hi;
};

__device__ static inline u64 rotl64(u64 x, int k) {
    return (x << k) | (x >> (64 - k));
}

__device__ static inline Xoroshiro xoroshiro_from(u64 lo, u64 hi) {
    Xoroshiro r;
    if ((lo | hi) == 0) {
        r.lo = 0x9e3779b97f4a7c15ull;
        r.hi = 0x6a09e667f3bcc909ull;
    } else {
        r.lo = lo;
        r.hi = hi;
    }
    return r;
}

__device__ static inline u64 xoroshiro_next(Xoroshiro* r) {
    u64 lo = r->lo;
    u64 hi = r->hi ^ lo;
    u64 result = rotl64(lo + r->hi, 17) + lo;
    r->lo = rotl64(lo, 49) ^ hi ^ (hi << 21);
    r->hi = rotl64(hi, 28);
    return result;
}

// next_int_bound for a positive bound.
__device__ static inline int xoroshiro_bound(Xoroshiro* r, int bound) {
    u32 b = (u32)bound;
    u32 threshold = (0u - b) % b;
    for (;;) {
        u64 product = (u64)(u32)(int)xoroshiro_next(r) * (u64)b;
        if ((u32)product >= threshold) {
            return (int)(product >> 32);
        }
    }
}

// Mth.getSeed (position_seed).
__device__ static inline i64 position_seed(int x, int y, int z) {
    i64 mixed = (i64)wmul(x, 3129871) ^ ((i64)z * 116129781ll) ^ (i64)y;
    return (i64)((u64)mixed * (u64)mixed * 42317861ull + (u64)mixed * 11ull) >> 16;
}

// BlockPos::pack then unpack.
__device__ static inline void block_round_trip(int* x, int* y, int* z) {
    u64 packed = (((u64)(u32)*x & 0x3ffffffull) << 38) | (((u64)(u32)*z & 0x3ffffffull) << 12) |
                 ((u64)(u32)*y & 0xfffull);
    i64 v = (i64)packed;
    *x = (int)(v >> 38);
    *y = (int)((i64)((u64)v << 52) >> 52);
    *z = (int)((i64)((u64)v << 26) >> 38);
}

// One cell's location and the points its noises are sampled at: the location
// (floodedness, exclusion), the spread point and the lava point.
extern "C" __global__ void aquifer_cells(int chunks, const int* origins, Grid grid, u64 random_lo, u64 random_hi,
                                         int* points, int* spread_points, int* lava_points) {
    long long index = THREAD_INDEX();
    int per_chunk = 9 * grid.gsy;
    if (index >= (long long)chunks * per_chunk) return;
    int chunk = (int)(index / per_chunk);
    int local = (int)(index - (long long)chunk * per_chunk);
    int ix = local % 3, iz = (local / 3) % 3, iy = local / 9;
    int cx = wadd(wsub(origins[chunk * 3], 5) >> 4, ix);
    int cy = wadd(grid.gy0, iy);
    int cz = wadd(wsub(origins[chunk * 3 + 2], 5) >> 4, iz);
    Xoroshiro r = xoroshiro_from((u64)position_seed(cx, cy, cz) ^ random_lo, random_hi);
    int px = wadd(cx << 4, xoroshiro_bound(&r, 10));
    int py = wadd(wmul(cy, 12), xoroshiro_bound(&r, 9));
    int pz = wadd(cz << 4, xoroshiro_bound(&r, 10));
    block_round_trip(&px, &py, &pz);
    points[index * 3] = px;
    points[index * 3 + 1] = py;
    points[index * 3 + 2] = pz;
    spread_points[index * 3] = div_euclid(px, 16);
    spread_points[index * 3 + 1] = div_euclid(py, 40);
    spread_points[index * 3 + 2] = div_euclid(pz, 16);
    lava_points[index * 3] = div_euclid(px, 64);
    lava_points[index * 3 + 1] = div_euclid(py, 40);
    lava_points[index * 3 + 2] = div_euclid(pz, 64);
}

__constant__ static const int SURFACE_OFFSETS[13][2] = {
    {0, 0}, {-2, -1}, {-1, -1}, {0, -1}, {1, -1}, {-3, 0}, {-2, 0}, {-1, 0}, {1, 0}, {-2, 1}, {-1, 1}, {0, 1}, {1, 1},
};

// The surface level at block column (x, z) from the chunk's table.
__device__ static inline int surface_at(const int* table, const Grid* grid, int origin_x, int origin_z, int x, int z) {
    int qx = (x >> 2) - ((origin_x >> 2) + grid->qx0_offset);
    int qz = (z >> 2) - ((origin_z >> 2) + grid->qz0_offset);
    return table[qz * grid->tqx + qx];
}

// compute_fluid: a cell's (level, state).
extern "C" __global__ void aquifer_status(int chunks, const int* origins, Grid grid, Fluids fluids,
                                          const int* surfaces, const int* points, const float* floodedness,
                                          const float* exclusion, const float* spread, const float* lava,
                                          int* levels, int* states) {
    long long index = THREAD_INDEX();
    int per_chunk = 9 * grid.gsy;
    if (index >= (long long)chunks * per_chunk) return;
    int chunk = (int)(index / per_chunk);
    const int* table = surfaces + (long long)chunk * grid.tqx * grid.tqz;
    int ox = origins[chunk * 3], oz = origins[chunk * 3 + 2];
    int x = points[index * 3], y = points[index * 3 + 1], z = points[index * 3 + 2];
    const Fluids* f = &fluids;
    int global_level, global_state;
    pick(f, y, &global_level, &global_state);
    int upper = wadd(y, 12);
    int lower = wsub(y, 12);
    int minimum = I32_MAX;
    bool center_fluid = false;
    for (int i = 0; i < 13; i++) {
        int dx = SURFACE_OFFSETS[i][0], dz = SURFACE_OFFSETS[i][1];
        int sx = wadd(x, wmul(dx, 16));
        int sz = wadd(z, wmul(dz, 16));
        int surface = surface_at(table, &grid, ox, oz, (sx >> 2) << 2, (sz >> 2) << 2);
        int adjusted = wadd(surface, 8);
        bool center = dx == 0 && dz == 0;
        if (center && lower > adjusted) {
            levels[index] = global_level;
            states[index] = global_state;
            return;
        }
        bool above = upper > adjusted;
        if (above || center) {
            int level, state;
            pick(f, adjusted, &level, &state);
            if (!(classify(f, fluid_at(level, state, adjusted, f->air)) & CLASS_AIR)) {
                if (center) center_fluid = true;
                if (above) {
                    levels[index] = level;
                    states[index] = state;
                    return;
                }
            }
        }
        minimum = minimum < surface ? minimum : surface;
    }
    // compute_surface_level.
    int level;
    double dry, flooded;
    if ((double)exclusion[index] > 0.0) {
        dry = -1.0;
        flooded = -1.0;
    } else {
        int distance = wsub(wadd(minimum, 8), y);
        double factor;
        if (center_fluid) {
            double alpha = ((double)distance - 0.0) / (64.0 - 0.0);
            if (alpha < 0.0) {
                factor = 1.0;
            } else if (alpha > 1.0) {
                factor = 0.0;
            } else {
                factor = 1.0 + alpha * (0.0 - 1.0);
            }
        } else {
            factor = 0.0;
        }
        double value = (double)floodedness[index];
        value = value < -1.0 ? -1.0 : (value > 1.0 ? 1.0 : value);
        double alpha = (factor - 1.0) / (0.0 - 1.0);
        double threshold_flooded = -0.3 + alpha * (0.8 - -0.3);
        double threshold_dry = -0.8 + alpha * (0.4 - -0.8);
        dry = value - threshold_dry;
        flooded = value - threshold_flooded;
    }
    if (flooded > 0.0) {
        level = global_level;
    } else if (dry > 0.0) {
        float s = spread[index] * 10.0f;
        int offset = wmul(rust_f64_as_i32(floor((double)s / 3.0)), 3);
        int band = wadd(wadd(wmul(div_euclid(y, 40), 40), 20), offset);
        level = minimum < band ? minimum : band;
    } else {
        level = WAY_BELOW_MIN_Y;
    }
    int state = global_state;
    if (level <= -10 && level != WAY_BELOW_MIN_Y && state != f->lava && __builtin_fabs((double)lava[index]) > 0.3) {
        state = f->lava;
    }
    levels[index] = level;
    states[index] = state;
}

__device__ static inline double similarity(int a, int b) {
    return 1.0 - (double)wsub(b, a) / 25.0;
}

// The pressure between statuses a and b at the block (CPU `pressure`), with
// the block's barrier value.
__device__ static inline double pressure(const Fluids* f, int y, float barrier_value, int a_level, int a_state,
                                         int b_level, int b_state) {
    int sa = classify(f, fluid_at(a_level, a_state, y, f->air));
    int sb = classify(f, fluid_at(b_level, b_state, y, f->air));
    if (((sa & CLASS_LAVA) && (sb & CLASS_WATER)) || ((sa & CLASS_WATER) && (sb & CLASS_LAVA))) {
        return 2.0;
    }
    int diff = wsub(a_level, b_level);
    int gap = diff == I32_MIN ? I32_MIN : (diff < 0 ? -diff : diff);
    if (gap == 0) return 0.0;
    double midpoint = 0.5 * (double)wadd(a_level, b_level);
    double dy = (double)y + 0.5 - midpoint;
    double edge = (double)gap / 2.0 - __builtin_fabs(dy);
    double q;
    if (dy > 0.0) {
        double n = 0.0 + edge;
        q = n > 0.0 ? n / 1.5 : n / 2.5;
    } else {
        double n = 3.0 + edge;
        q = n > 0.0 ? n / 3.0 : n / 10.0;
    }
    double barrier = (q < -2.0 || q > 2.0) ? 0.0 : (double)barrier_value;
    return 2.0 * (barrier + q);
}

// A block's answer as a byte: bits 0-1 the state (0 none, the default block;
// 1 the default fluid; 2 lava; 3 air), bit 2 when it schedules a fluid update,
// bits 3-4 the density's sign (0 positive, 1 not, 2 NaN), all the fill needs.
#define ANSWER_NONE 0u
#define ANSWER_SCHEDULE 4u

__device__ static inline u32 answer_state(const Fluids* f, int state) {
    if (state == f->default_fluid) return 1u;
    if (state == f->lava) return 2u;
    return 3u;
}

// The answer's state and schedule bits for one block (the CPU's compute_substance).
__device__ static u32 answer_of(const Fluids* f, long long index, double value, int x, int y, int z,
                                const int* origins, int chunk, Grid grid, const int* skip_above,
                                const float* barrier, const int* points, const int* levels, const int* states) {
    if (value > 0.0) {
        return ANSWER_NONE;
    }
    int global_level, global_state;
    pick(f, y, &global_level, &global_state);
    int global_block = fluid_at(global_level, global_state, y, f->air);
    if (y > skip_above[chunk]) {
        return answer_state(f, global_block);
    }
    if (classify(f, global_block) & CLASS_LAVA) {
        return answer_state(f, f->lava);
    }
    // closest: the 12 cells around the block in the CPU's slot order.
    int gx = wsub(x, 5) >> 4, gy = div_euclid(wadd(y, 1), 12), gz = wsub(z, 5) >> 4;
    int gx0 = wsub(origins[chunk * 3], 5) >> 4, gz0 = wsub(origins[chunk * 3 + 2], 5) >> 4;
    const int* chunk_points = points + (long long)chunk * 9 * grid.gsy * 3;
    const int* chunk_levels = levels + (long long)chunk * 9 * grid.gsy;
    const int* chunk_states = states + (long long)chunk * 9 * grid.gsy;
    int distances[4] = {I32_MAX, I32_MAX, I32_MAX, I32_MAX};
    int indices[4] = {0, 0, 0, 0};
    for (int dx = 0; dx <= 1; dx++) {
        for (int dy = -1; dy <= 1; dy++) {
            for (int dz = 0; dz <= 1; dz++) {
                int cell = ((wadd(gy, dy) - grid.gy0) * 3 + (wadd(gz, dz) - gz0)) * 3 + (wadd(gx, dx) - gx0);
                int px = chunk_points[cell * 3], py = chunk_points[cell * 3 + 1], pz = chunk_points[cell * 3 + 2];
                int ax = wsub(px, x), az = wsub(pz, z), ay = wsub(py, y);
                int distance = wadd(wadd(wmul(ax, ax), wmul(az, az)), wmul(ay, ay));
                if (distance <= distances[0]) {
                    distances[3] = distances[2];
                    distances[2] = distances[1];
                    distances[1] = distances[0];
                    distances[0] = distance;
                    indices[3] = indices[2];
                    indices[2] = indices[1];
                    indices[1] = indices[0];
                    indices[0] = cell;
                } else if (distance <= distances[1]) {
                    distances[3] = distances[2];
                    distances[2] = distances[1];
                    distances[1] = distance;
                    indices[3] = indices[2];
                    indices[2] = indices[1];
                    indices[1] = cell;
                } else if (distance <= distances[2]) {
                    distances[3] = distances[2];
                    distances[2] = distance;
                    indices[3] = indices[2];
                    indices[2] = cell;
                } else if (distance <= distances[3]) {
                    distances[3] = distance;
                    indices[3] = cell;
                }
            }
        }
    }
    // resolve.
    int a_level = chunk_levels[indices[0]], a_state = chunk_states[indices[0]];
    double s01 = similarity(distances[0], distances[1]);
    int candidate = fluid_at(a_level, a_state, y, f->air);
    u32 result = answer_state(f, candidate);
    if (s01 <= 0.0) {
        bool schedule = false;
        if (s01 >= FLOWING_UPDATE_SIMILARITY) {
            schedule = a_level != chunk_levels[indices[1]] || a_state != chunk_states[indices[1]];
        }
        return result | (schedule ? ANSWER_SCHEDULE : 0u);
    }
    if (classify(f, candidate) & CLASS_WATER) {
        int below_level, below_state;
        pick(f, wsub(y, 1), &below_level, &below_state);
        if (classify(f, fluid_at(below_level, below_state, wsub(y, 1), f->air)) & CLASS_LAVA) {
            return result | ANSWER_SCHEDULE;
        }
    }
    float barrier_value = barrier[index];
    int b_level = chunk_levels[indices[1]], b_state = chunk_states[indices[1]];
    if (value + s01 * pressure(f, y, barrier_value, a_level, a_state, b_level, b_state) > 0.0) {
        return ANSWER_NONE;
    }
    int c_level = chunk_levels[indices[2]], c_state = chunk_states[indices[2]];
    double s02 = similarity(distances[0], distances[2]);
    if (s02 > 0.0 && value + s01 * s02 * pressure(f, y, barrier_value, a_level, a_state, c_level, c_state) > 0.0) {
        return ANSWER_NONE;
    }
    double s12 = similarity(distances[1], distances[2]);
    if (s12 > 0.0 && value + s01 * s12 * pressure(f, y, barrier_value, b_level, b_state, c_level, c_state) > 0.0) {
        return ANSWER_NONE;
    }
    bool ab = a_level != b_level || a_state != b_state;
    bool bc = b_level != c_level || b_state != c_state;
    bool ac = a_level != c_level || a_state != c_state;
    bool schedule = ab || (s12 >= FLOWING_UPDATE_SIMILARITY && bc) || (s02 >= FLOWING_UPDATE_SIMILARITY && ac);
    if (!schedule && s02 >= FLOWING_UPDATE_SIMILARITY &&
        similarity(distances[0], distances[3]) >= FLOWING_UPDATE_SIMILARITY) {
        int d_level = chunk_levels[indices[3]], d_state = chunk_states[indices[3]];
        schedule = a_level != d_level || a_state != d_state;
    }
    return result | (schedule ? ANSWER_SCHEDULE : 0u);
}

// Every block's substance (CPU `compute_substance`) as an answer byte.
// Blocks in each chunk's order, (x + z * 16) * height + y.
extern "C" __global__ void aquifer_blocks(int chunks, const int* origins, int height, Grid grid, Fluids fluids,
                                          const int* skip_above, const float* density, const float* barrier,
                                          const int* points, const int* levels, const int* states, u8* out) {
    long long index = THREAD_INDEX();
    long long per_chunk = 256ll * height;
    if (index >= (long long)chunks * per_chunk) return;
    int chunk = (int)(index / per_chunk);
    int local = (int)(index - (long long)chunk * per_chunk);
    int ly = local % height, column = local / height;
    int x = wadd(origins[chunk * 3], column % 16);
    int y = wadd(origins[chunk * 3 + 1], ly);
    int z = wadd(origins[chunk * 3 + 2], column / 16);
    const Fluids* f = &fluids;
    float raw = density[index];
    double value = (double)raw;
    u32 sign = raw > 0.0f ? 0u : (is_nan(raw) ? 2u : 1u);
    u32 result = answer_of(f, index, value, x, y, z, origins, chunk, grid, skip_above, barrier, points, levels, states);
    out[index] = (u8)(result | (sign << 3));
}
