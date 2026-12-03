// Software traversal variant: every visible Model is walked with the two-level DDA of `trace_voxels`.
// Concatenated after trace_style.wgsl; the ray-query variant is trace_rq.wgsl.

// The nearest voxel hit over the visible Models (the ground is added by `trace`). A ray inside glass only looks at the
// Model it is in.
// ponytail: loops over all Models per ray; add a BVH over Model bounds when scenes hold hundreds of Models.
fn trace_scene_hit(origin: vec3<f32>, dir: vec3<f32>, inside: u32, inside_model: u32) -> Hit {
    if (inside != 0u) {
        return trace_model(inside_model, origin, dir, MODE_INSIDE, inside);
    }
    var result = miss();
    for (var index = 0u; index < params.options.w; index += 1u) {
        // A Model whose walk passes the nearest hit so far gives up early.
        let candidate = trace_record(models[index], index, origin, dir, MODE_NEAREST, 0u, result.t);
        if (candidate.hit && candidate.t < result.t) {
            result = candidate;
        }
    }
    return result;
}

// The sunlight that gets along the ray: 1.0 in the open, 0.0 when a voxel that casts shadows is in the way, in between
// when it crosses haze or glass (see MODE_SHADOW).
fn shadow_light(origin: vec3<f32>, dir: vec3<f32>) -> vec3<f32> {
    shadow_tint = vec3<f32>(1.0);
    var optical = 0.0;
    for (var index = 0u; index < params.options.w; index += 1u) {
        let hit = trace_model(index, origin, dir, MODE_SHADOW, 0u);
        if (hit.hit) {
            return vec3<f32>(0.0);
        }
        optical += hit.optical;
    }
    return shadow_tint * exp(-optical);
}
