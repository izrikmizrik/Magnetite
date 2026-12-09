// A compiled density graph (horizon-core's samplers, exported) evaluated per
// point, with the CPU's bulk (`sample_volume`) arithmetic: see src/density.rs,
// which compiles the graph into the instruction streams run here.
#include "common.h"

#define MAX_REGS 128
#define MAX_POSITIONS 8

// Instruction kinds; src/density.rs has the same numbers.
#define OP_CONST 0
#define OP_GRADIENT 1
#define OP_UNARY 2
#define OP_BINARY 3
#define OP_LERP 4
#define OP_RANGE 5
#define OP_ISELECT 6
#define OP_NOISE 7
#define OP_SHIFTB 8
#define OP_SHIFTED 9
#define OP_SPLINE 10
#define OP_INTERP 11

// UnaryOp kinds.
#define U_ABS 0
#define U_NEGATE 1
#define U_SQUARE 2
#define U_CUBE 3
#define U_RECIPROCAL 4
#define U_SIGN 5
#define U_SQUEEZE 6
#define U_LEAKY_RELU 7
#define U_ADD 8
#define U_SUBTRACT_FROM 9
#define U_MULTIPLY 10
#define U_DIVIDE_INTO 11
#define U_MINIMUM 12
#define U_MAXIMUM 13
#define U_RANGE_CHOICE 14
#define U_CLAMP 15

struct Instr {
    int op;
    int pos;
    int out;
    int a;
    int b;
    int c;
    int d;
    int e;
    float f[4];
    double g[2];
};

struct Position {
    int mask;  // bit 0 X, bit 1 Y, bit 2 Z fixed
    int x;
    int y;
    int z;
};

struct Layer {
    double offsets[3];
    double frequency;
    double smear;
    float amplitude;
    int smeared;
    int perm;
    int pad;
};

#define F32_NAN f32_bits(0x7fc00000u)

__device__ static inline float java_min(float a, float b) {
    if (is_nan(a) || is_nan(b)) return F32_NAN;
    if (a == 0.0f && b == 0.0f) return f32_bits(bits_f32(a) | bits_f32(b));
    return a <= b ? a : b;
}
__device__ static inline float java_max(float a, float b) {
    if (is_nan(a) || is_nan(b)) return F32_NAN;
    if (a == 0.0f && b == 0.0f) return f32_bits(bits_f32(a) & bits_f32(b));
    return a >= b ? a : b;
}
__device__ static inline float clamp_java(float value, float min, float max) {
    return value < min ? min : java_min(value, max);
}

__device__ static float unary(int kind, float v, const float* f) {
    switch (kind) {
        case U_ABS: return __builtin_fabsf(v);
        case U_NEGATE: return -v;
        case U_SQUARE: return v * v;
        case U_CUBE: return v * v * v;
        case U_RECIPROCAL: return 1.0f / v;
        case U_SIGN:
            if (v == 0.0f || is_nan(v)) return v;
            return v > 0.0f ? 1.0f : -1.0f;
        case U_SQUEEZE: {
            float c = clamp_java(v, -1.0f, 1.0f);
            return c / 2.0f - c * c * c / 24.0f;
        }
        case U_LEAKY_RELU: return v > 0.0f ? v : v * f[0];
        case U_ADD: return v + f[0];
        case U_SUBTRACT_FROM: return f[0] - v;
        case U_MULTIPLY: return v * f[0];
        case U_DIVIDE_INTO: return f[0] / v;
        // The bulk forms (UnaryOp::apply with bulk set).
        case U_MINIMUM: return f[0] < v ? f[0] : v;
        case U_MAXIMUM: return f[0] > v ? f[0] : v;
        case U_RANGE_CHOICE: return (v >= f[0] && v < f[1]) ? f[2] : f[3];
        case U_CLAMP: return clamp_java(v, f[0], f[1]);
    }
    return F32_NAN;
}

__device__ static float binary(int kind, float left, float right) {
    switch (kind) {
        case 0: return left + right;
        case 1: return left - right;
        case 2: return left * right;
        case 3: return left / right;
        case 4: return right < left ? right : left;
        case 5: return right > left ? right : left;
    }
    return F32_NAN;
}

// GradientSampler::compute.
__device__ static float gradient(const Instr* in, int coordinate) {
    int from = in->c, to = in->d, period = in->e;
    int distance;
    if (in->b == 0) {
        int low = from < to ? from : to;
        int high = from < to ? to : from;
        int clamped = coordinate < low ? low : (coordinate > high ? high : coordinate);
        distance = wsub(clamped, from);
    } else {
        int delta = wsub(coordinate, from);
        int cycle, remainder;
        if (period == -1) {  // Java's MIN / -1 wraps; any remainder by -1 is 0.
            cycle = delta == I32_MIN ? I32_MIN : -delta;
            remainder = 0;
        } else {
            cycle = delta / period;
            remainder = delta % period;
        }
        if (remainder != 0 && (delta ^ period) < 0) {
            cycle = wsub(cycle, 1);
            remainder = wadd(remainder, period);
        }
        distance = (in->b == 2 && (cycle & 1) != 0) ? wsub(period, remainder) : remainder;
    }
    return in->f[0] + (float)distance * in->f[1];
}

// NoiseStack::get3 (or a bare noise's get3 when `bare`).
__device__ static float stack_get3(
    const Layer* layers, const u8* perms, int count, bool bare, double x, double y, double z) {
    if (bare) {
        const Layer* l = layers;
        return perlin_get3(perms + l->perm, l->offsets, l->smeared != 0, l->smear, x, y, z);
    }
    float value = 0.0f;
    for (int i = 0; i < count; i++) {
        const Layer* l = layers + i;
        double f = l->frequency;
        value += l->amplitude *
                 perlin_get3(perms + l->perm, l->offsets, l->smeared != 0, l->smear, x * f, y * f, z * f);
    }
    return value;
}

// A noise's bulk volume value at one point: zero, then each layer's
// `amplitude * lerp3` added (NoiseStack::add_layers over PerlinNoise::add_volume).
__device__ static float stack_bulk(
    const Layer* layers, const u8* perms, int count, bool bare, double xz_scale, double y_scale,
    float amplitude, double ix, double iy, double iz) {
    float value = 0.0f;
    for (int i = 0; i < count; i++) {
        const Layer* l = layers + i;
        double xz = bare ? xz_scale : xz_scale * l->frequency;
        double ys = bare ? y_scale : y_scale * l->frequency;
        float amp = bare ? amplitude : amplitude * l->amplitude;
        value += amp * perlin_bulk(perms + l->perm, l->offsets, l->smeared != 0, l->smear, ix * xz, iy * ys, iz * xz);
    }
    return value;
}

// CubicSpline::sample. A node at data[node]: coordinate index, point count,
// then per point location, derivative, kind (0 constant, 1 spline) and value
// (the constant's bits or the child node's offset).
__device__ static float spline(const u32* data, int node, const float* coordinates) {
    float input = coordinates[data[node]];
    int count = (int)data[node + 1];
    const u32* points = data + node + 2;
    int first = 0, remaining = count;
    while (remaining != 0) {
        int half = remaining / 2;
        int middle = first + half;
        if (input < f32_bits(points[middle * 4])) {
            remaining = half;
        } else {
            first = middle + 1;
            remaining -= half + 1;
        }
    }
#define POINT_VALUE(p) \
    (points[(p) * 4 + 2] == 0 ? f32_bits(points[(p) * 4 + 3]) : spline(data, (int)points[(p) * 4 + 3], coordinates))
    if (first == 0 || first == count) {
        int p = first == 0 ? 0 : first - 1;
        float value = POINT_VALUE(p);
        float derivative = f32_bits(points[p * 4 + 1]);
        return derivative == 0.0f ? value : value + derivative * (input - f32_bits(points[p * 4]));
    }
    float left_location = f32_bits(points[(first - 1) * 4]);
    float right_location = f32_bits(points[first * 4]);
    float left_derivative = f32_bits(points[(first - 1) * 4 + 1]);
    float right_derivative = f32_bits(points[first * 4 + 1]);
    float width = right_location - left_location;
    float alpha = (input - left_location) / width;
    float left_value = POINT_VALUE(first - 1);
    float right_value = POINT_VALUE(first);
#undef POINT_VALUE
    float left_correction = left_derivative * width - (right_value - left_value);
    float right_correction = -right_derivative * width + (right_value - left_value);
    float linear = left_value + alpha * (right_value - left_value);
    float correction = left_correction + alpha * (right_correction - left_correction);
    return linear + (alpha * (1.0f - alpha)) * correction;
}

// Runs one instruction stream per point. The points are `per_volume` per
// volume, volume v at origins[v], index order (x + z * sx) * sy + y with
// position origin + [x, y, z] * steps. `interp` holds the interpolated
// samplers' per-point values, slot-major. Writes register `root`.
extern "C" __global__ void density_eval(
    const Instr* code,
    int code_len,
    const Position* positions,
    int position_count,
    const u32* data,
    const Layer* layers,
    const u8* perms,
    const int* origins,
    int sx,
    int sy,
    int sz,
    int step_x,
    int step_y,
    int step_z,
    long long total,
    const float* interp,
    int root,
    float* out) {
    long long index = THREAD_INDEX();
    if (index >= total) {
        return;
    }
    long long per_volume = (long long)sx * sy * sz;
    int volume = (int)(index / per_volume);
    int local = (int)(index - (long long)volume * per_volume);
    int y = local % sy;
    int column = local / sy;
    int x = column % sx;
    int z = column / sx;
    int base[3] = {
        wadd(origins[volume * 3], wmul(x, step_x)),
        wadd(origins[volume * 3 + 1], wmul(y, step_y)),
        wadd(origins[volume * 3 + 2], wmul(z, step_z)),
    };
    int pos[MAX_POSITIONS][3];
    for (int p = 0; p < position_count; p++) {
        const Position* q = positions + p;
        pos[p][0] = (q->mask & 1) ? q->x : base[0];
        pos[p][1] = (q->mask & 2) ? q->y : base[1];
        pos[p][2] = (q->mask & 4) ? q->z : base[2];
    }
    float regs[MAX_REGS];
    float coordinates[32];
    for (int pc = 0; pc < code_len; pc++) {
        const Instr* in = code + pc;
        const int* p = pos[in->pos];
        float value;
        switch (in->op) {
            case OP_CONST:
                value = in->f[0];
                break;
            case OP_GRADIENT:
                value = gradient(in, p[in->a]);
                break;
            case OP_UNARY:
                value = unary(in->b, regs[in->a], in->f);
                break;
            case OP_BINARY:
                value = binary(in->c, regs[in->a], regs[in->b]);
                break;
            case OP_LERP: {
                float alpha = regs[in->a];
                float first = in->b >= 0 ? regs[in->b] : in->f[0];
                float second = in->c >= 0 ? regs[in->c] : in->f[1];
                value = alpha == 0.0f ? first : (alpha == 1.0f ? second : first + alpha * (second - first));
                break;
            }
            case OP_RANGE: {
                float input = regs[in->a];
                value = (input >= in->f[0] && input < in->f[1]) ? regs[in->b] : regs[in->c];
                break;
            }
            case OP_ISELECT: {
                float input = regs[in->a];
                int count = in->b;
                const u32* thresholds = data + in->c;
                const u32* branches = thresholds + (count - 1);
                int chosen = count - 1;
                for (int i = 0; i < count - 1; i++) {
                    if (input < f32_bits(thresholds[i])) {
                        chosen = i;
                        break;
                    }
                }
                value = regs[branches[chosen]];
                break;
            }
            case OP_NOISE:
                value = stack_bulk(layers + in->a, perms, in->b, in->c != 0, in->g[0], in->g[1], 1.0f,
                                   (double)p[0], (double)p[1], (double)p[2]);
                break;
            case OP_SHIFTB:
                // shift_b's transposed plane: X from Z, Y from X, Z zero; amplitude 4.
                value = stack_bulk(layers + in->a, perms, in->b, in->c != 0, 0.25, 0.25, 4.0f,
                                   (double)p[2], (double)p[0], 0.0);
                break;
            case OP_SHIFTED: {
                double sx_ = (double)p[0] * in->g[0] + (double)regs[in->c];
                double sy_ = (double)p[1] * in->g[1];
                if (in->e >= 0) sy_ += (double)regs[in->e];
                double sz_ = (double)p[2] * in->g[0] + (double)regs[in->d];
                value = stack_get3(layers + in->a, perms, in->b, (in->f[0] != 0.0f), sx_, sy_, sz_);
                break;
            }
            case OP_SPLINE: {
                const u32* list = data + in->b;
                int count = (int)list[0];
                for (int i = 0; i < count && i < 32; i++) coordinates[i] = regs[list[1 + i]];
                value = spline(data, in->a, coordinates);
                break;
            }
            case OP_INTERP:
                value = interp[(long long)in->a * total + index];
                break;
            default:
                value = F32_NAN;
        }
        regs[in->out] = value;
    }
    out[index] = regs[root];
}

// InterpolatedSampler's whole-cell fill (fill_whole_cells): one thread per
// volume, column and cell row. `lattice` holds the input on the cell lattice,
// per volume (cx * cy * cz values, index (x + z * cx) * cy + y). Writes the
// block volume (sx * sy * sz per volume) into `out`.
extern "C" __global__ void density_interpolate(
    const float* lattice,
    int volumes,
    int sx,
    int sy,
    int sz,
    int cell_x,
    int cell_y,
    int cell_z,
    float inverse_x,
    float inverse_y,
    float inverse_z,
    float* out) {
    long long index = THREAD_INDEX();
    int cells_y = (sy + cell_y - 1) / cell_y;
    long long per_volume = (long long)sx * sz * cells_y;
    if (index >= per_volume * volumes) {
        return;
    }
    int volume = (int)(index / per_volume);
    int local = (int)(index - (long long)volume * per_volume);
    int row = local % cells_y;
    int column = local / cells_y;
    int x = column % sx;
    int z = column / sx;
    int cx = sx / cell_x + 1, cy = cells_y + 1, cz = sz / cell_z + 1;
    const float* l = lattice + (long long)volume * cx * cy * cz;
    int cell_xi = x / cell_x, cell_zi = z / cell_z;
    float alpha_z = (float)(z % cell_z) * inverse_z;
    // `(x % cell + lane) as f32 * inverse`, lane = x % cell from a cell-aligned x.
    float alpha_x = (float)(x % cell_x) * inverse_x;
    const float* near0 = l + (cell_xi + cell_zi * cx) * cy;
    const float* near1 = l + (cell_xi + (cell_zi + 1) * cx) * cy;
    const float* far0 = l + ((cell_xi + 1) + cell_zi * cx) * cy;
    const float* far1 = l + ((cell_xi + 1) + (cell_zi + 1) * cx) * cy;
#define LEVEL(yy) \
    lerp1(alpha_x, lerp1(alpha_z, near0[yy], near1[yy]), lerp1(alpha_z, far0[yy], far1[yy]))
    float bottom = LEVEL(row);
    float top = LEVEL(row + 1);
#undef LEVEL
    float increment = (top - bottom) * inverse_y;
    float value = bottom + increment * 0.0f;
    float* o = out + (long long)volume * sx * sy * sz + (long long)(x + z * sx) * sy;
    int start = row * cell_y;
    int end = start + cell_y < sy ? start + cell_y : sy;
    for (int y = start; y < end; y++) {
        o[y] = value;
        value += increment;
    }
}
