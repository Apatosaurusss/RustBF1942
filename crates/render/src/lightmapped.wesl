// Static objects with a baked BF1942 object lightmap: the surface texture times the
// lightmap (second UV set) times a gain, drawn without dynamic lighting like the original.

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
    pbr_functions::main_pass_post_lighting_processing,
};

struct Lightmapped {
    // x: gain, yzw: unused
    params: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var<uniform> lightmapped: Lightmapped;
@group(constants::MATERIAL_BIND_GROUP) @binding(101)
var lightmap_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102)
var lightmap_sampler: sampler;

@fragment
fn fragment(
    in: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);

    var light = vec3<f32>(1.0);
@if(VERTEX_UVS_B) {
    light = textureSample(lightmap_texture, lightmap_sampler, in.uv_b).rgb * lightmapped.params.x;
}
    pbr_input.material.base_color = vec4<f32>(pbr_input.material.base_color.rgb * light, pbr_input.material.base_color.a);

    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color
    );

    var out: FragmentOutput;
@if(PREPASS_PIPELINE) {
    out = deferred_output(in, pbr_input);
} @else {
    out.color = pbr_input.material.base_color;
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
}
    return out;
}
