// Terrain: the level's colour map (base_color_texture) multiplied by the tiling detail
// texture, sampled in world space like the original renderer, then lit by the sun so
// slopes shade and objects cast shadows.
//
// The detail is blended at two scales (to hide the repeat) and fades out with distance,
// so the colour map's paths and fields stay readable.

import bevy_pbr::render::{
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::alpha_discard,
    mesh_view_bindings::view,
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
    // x: detail strength (0..1), y: distance where the detail has faded out,
    // z: second-scale multiplier, w: unused
    blend: vec4<f32>,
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

    let p = in.world_position.xz;
    let near = textureSample(detail_texture, detail_sampler, p * terrain.params.x).rgb;
    let far = textureSample(detail_texture, detail_sampler, p * terrain.params.x * terrain.blend.z + vec2<f32>(0.37, 0.61)).rgb;
    let detail = mix(near, far, 0.4) * terrain.params.yzw;
    let dist = distance(in.world_position.xyz, view.world_position);
    let fade = clamp(1.0 - dist / terrain.blend.y, 0.0, 1.0);
    let modulate = mix(vec3<f32>(1.0), detail, terrain.blend.x * fade);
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
    out.color = apply_pbr_lighting(pbr_input);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
}
    return out;
}
