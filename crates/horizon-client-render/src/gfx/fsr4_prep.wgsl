// Pre-pass and post-pass for AMD FidelityFX FSR 4 (`gfx/fsr4.rs`).
//
// `cs_prep`: decodes input frame to linear HDR `[0, 65504]`, computes 2D camera motion vectors
//            from reversed-Z depth & `clip_to_prev_clip`, and primes `output` in GENERAL layout.
// `fs_finish`: re-encodes linear FSR 4 output to gamma (1/2.2) and restores each pixel's alpha
//              (`docs/hdr-passes.md` rule 4).

struct Params {
    clip_to_prev_clip: mat4x4<f32>,
    render_size: vec2<f32>,
    display_size: vec2<f32>,
    jitter: vec2<f32>,
    pad: vec2<f32>,
};

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var input_color: texture_2d<f32>;
@group(0) @binding(2) var input_depth: texture_2d<f32>;
@group(0) @binding(3) var out_linear_color: texture_storage_2d<rgba16float, write>;
@group(0) @binding(4) var out_motion: texture_storage_2d<rg16float, write>;
@group(0) @binding(5) var out_upscaled_init: texture_storage_2d<rgba16float, write>;

@group(1) @binding(0) var fsr4_output: texture_2d<f32>;
@group(1) @binding(1) var input_color_frag: texture_2d<f32>;
@group(1) @binding(2) var linear_sampler: sampler;

const FP16_MAX = 65504.0;

@compute @workgroup_size(8, 8) fn cs_prep(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<u32>(params.render_size);
    if id.x == 0u && id.y == 0u {
        textureStore(out_upscaled_init, vec2(0, 0), vec4(0.0));
    }
    if any(id.xy >= size) {
        return;
    }
    let p = vec2<i32>(id.xy);
    let src = textureLoad(input_color, p, 0);
    let lin = min(pow(max(src.rgb, vec3(0.0)), vec3(2.2)), vec3(FP16_MAX));
    textureStore(out_linear_color, p, vec4(lin, src.a));

    let depth = textureLoad(input_depth, p, 0).r;
    let uv = (vec2<f32>(p) + vec2(0.5)) / params.render_size - params.jitter / params.render_size;
    let ndc = vec2(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let prev = params.clip_to_prev_clip * vec4(ndc, depth, 1.0);
    let prev_ndc = prev.xy / prev.w;
    let prev_uv = vec2(prev_ndc.x * 0.5 + 0.5, 0.5 - prev_ndc.y * 0.5);
    let mv = prev_uv - uv;
    textureStore(out_motion, p, vec4(mv, 0.0, 0.0));
}

@vertex fn vs_finish(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4(p * 2.0 - 1.0, 0.0, 1.0);
}

@fragment fn fs_finish(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy);
    let lin = textureLoad(fsr4_output, p, 0).rgb;
    let encoded = min(pow(max(lin, vec3(0.0)), vec3(1.0 / 2.2)), vec3(FP16_MAX));
    let render_size = vec2<i32>(params.render_size);
    let lr = clamp(
        vec2<i32>(pos.xy / params.display_size * params.render_size),
        vec2(0),
        render_size - 1,
    );
    let alpha = textureLoad(input_color_frag, lr, 0).a;
    return vec4(encoded, alpha);
}
