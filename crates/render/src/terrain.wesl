// Terrain: the level's colour map (base_color_texture, baked lighting) multiplied by
// the tiling detail texture, sampled in world space like the original renderer.

import bevy_pbr::render::{
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::alpha_discard,
};

@if(PREPASS_PIPELINE)
import bevy_pbr::{
    prepass::io::{VertexOutput, FragmentOutput},
    deferred::functions::deferred_output,
};
@else
import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
};

struct TerrainDetail {
    // x: detail repeats per metre; yzw: per-channel gain that keeps the colour map's average colour
    params: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var<uniform> terrain: TerrainDetail;
@group(constants::MATERIAL_BIND_GROUP) @binding(101)
var detail_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102)
var detail_sampler: sampler;

@fragment
fn fragment(
    in: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);

    let uv = in.world_position.xz * terrain.params.x;
    let modulate = textureSample(detail_texture, detail_sampler, uv).rgb * terrain.params.yzw;
    pbr_input.material.base_color = vec4<f32>(pbr_input.material.base_color.rgb * modulate, pbr_input.material.base_color.a);

    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color
    );

    var out: FragmentOutput;
@if(PREPASS_PIPELINE) {
    out = deferred_output(in, pbr_input);
} @else {
    // The colour map has the lighting baked in: draw it unlit (fog still applies).
    out.color = pbr_input.material.base_color;
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
}
    return out;
}
