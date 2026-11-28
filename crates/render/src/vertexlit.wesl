// BF1942 fixed-function vertex lighting for objects without a baked lightmap:
// texture x (ambient + diffuse x max(N.L, 0) x sun) x gain, computed in gamma space
// like the original, then drawn without dynamic lighting.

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

struct VertexLit {
    // rgb: ambient colour, w: 1 = light as if facing the sun (tree leaves)
    ambient: vec4<f32>,
    // rgb: diffuse (sun) colour, w: fraction of sun reaching the object
    diffuse: vec4<f32>,
    // xyz: direction toward the sun, w: gain
    sun: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var<uniform> vertexlit: VertexLit;

@fragment
fn fragment(
    in: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);

    let n = normalize(pbr_input.N);
    let ndl = select(max(dot(n, normalize(vertexlit.sun.xyz)), 0.0), 1.0, vertexlit.ambient.w > 0.5);
    let light_gamma = (vertexlit.ambient.rgb + vertexlit.diffuse.rgb * ndl * vertexlit.diffuse.w) * vertexlit.sun.w;
    // Texture x light in gamma space, with a linear texture: scale by light^2.2.
    let light = pow(max(light_gamma, vec3<f32>(0.0)), vec3<f32>(2.2));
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
