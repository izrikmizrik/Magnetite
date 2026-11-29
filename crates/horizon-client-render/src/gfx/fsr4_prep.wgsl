// Pre-pass and post-pass for AMD FidelityFX FSR 4 (`gfx/fsr4.rs`).
//
// `vs_full` / `fs_prep`: decodes input frame to linear HDR `[0, 65504]` (`@location(0)`,
//            Rgba16Float) and computes 2D camera motion vectors (`@location(1)`, Rg16Float)
//            from reversed-Z depth & `clip_to_prev_clip`.
// `vs_full` / `fs_finish`: re-encodes linear FSR 4 output to gamma (1/2.2) and restores each
//            pixel's alpha (`docs/hdr-passes.md` rule 4).

struct Params {
    clip_to_prev_clip: mat4x4<f32>,
    render_size: vec2<f32>,
    display_size: vec2<f32>,
    jitter: vec2<f32>,
    pad: vec2<f32>,
};

struct PrepOut {
    @location(0) linear_color: vec4<f32>,
    @location(1) motion: vec2<f32>,
};

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var input_color: texture_2d<f32>;
@group(0) @binding(2) var input_depth: texture_2d<f32>;

@group(1) @binding(0) var fsr4_output: texture_2d<f32>;
@group(1) @binding(1) var input_color_frag: texture_2d<f32>;

const FP16_MAX = 65504.0;

@vertex fn vs_full(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4(p * 2.0 - 1.0, 0.0, 1.0);
}

@fragment fn fs_prep(@builtin(position) pos: vec4<f32>) -> PrepOut {
    let p = vec2<i32>(pos.xy);
    let src = textureLoad(input_color, p, 0);
    let lin = min(pow(max(src.rgb, vec3(0.0)), vec3(2.2)), vec3(FP16_MAX));

    let depth = textureLoad(input_depth, p, 0).r;
    let uv = pos.xy / params.render_size - params.jitter / params.render_size;
    let ndc = vec2(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let prev = params.clip_to_prev_clip * vec4(ndc, depth, 1.0);
    let prev_ndc = prev.xy / prev.w;
    let prev_uv = vec2(prev_ndc.x * 0.5 + 0.5, 0.5 - prev_ndc.y * 0.5);
    let mv = prev_uv - uv;

    return PrepOut(vec4(lin, src.a), mv);
}

@fragment fn fs_finish(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy);
    let lin = textureLoad(fsr4_output, p, 0).rgb;
    let encoded = min(pow(max(lin, vec3(0.0)), vec3(1.0 / 2.2)), vec3(FP16_MAX));
    let render_size = vec2<i32>(textureDimensions(input_color_frag));
    let display_size = vec2<f32>(textureDimensions(fsr4_output));
    let lr = clamp(
        vec2<i32>(pos.xy / display_size * vec2<f32>(render_size)),
        vec2(0),
        render_size - 1,
    );
    let alpha = textureLoad(input_color_frag, lr, 0).a;
    return vec4(encoded, alpha);
}
