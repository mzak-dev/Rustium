// Render styles, depth of field and the G-buffer of the path tracer. Concatenated after pathtracer.wgsl, which declares
// `Params`, the scene bindings and `radiance`; WGSL module scope is order independent, so this file only adds helpers.

const STYLE_TRACED: u32 = 0u;
const STYLE_CLAY: u32 = 1u;
const STYLE_TOON: u32 = 2u;
const STYLE_PIXEL: u32 = 3u;
const STYLE_WIRE: u32 = 4u;

struct Ray {
    origin: vec3<f32>,
    dir: vec3<f32>,
};

// The panorama ray through `uv` (0..1 across and down the image): the camera's own frame is read off the view matrix
// (forward through the image centre, up towards its top edge), rays leave from the near-plane centre. Keep in step
// with `panorama_direction` in path_tracer.rs. `params.lens.w` is 1 for equirectangular, 2 for cylindrical.
fn panorama_ray(uv: vec2<f32>) -> Ray {
    let near = params.inv_view_proj * vec4<f32>(0.0, 0.0, 0.0, 1.0);
    let far = params.inv_view_proj * vec4<f32>(0.0, 0.0, 1.0, 1.0);
    let top = params.inv_view_proj * vec4<f32>(0.0, 1.0, 0.0, 1.0);
    let origin = near.xyz / near.w;
    let forward = normalize(far.xyz / far.w - origin);
    let to_top = top.xyz / top.w - origin;
    let up = normalize(to_top - forward * dot(to_top, forward));
    let right = cross(forward, up);
    let longitude = (uv.x - 0.5) * 6.28318530718;
    var local: vec3<f32>;
    if (params.lens.w > 1.5) {
        let aspect = f32(params.image.y) / f32(params.image.x);
        local = vec3<f32>(sin(longitude), (0.5 - uv.y) * 6.28318530718 * aspect, cos(longitude));
    } else {
        let latitude = (0.5 - uv.y) * 3.14159265359;
        local = vec3<f32>(cos(latitude) * sin(longitude), sin(latitude), cos(latitude) * cos(longitude));
    }
    return Ray(origin, normalize(right * local.x + up * local.y + forward * local.z));
}

// The camera ray through `position`, a fractional pixel coordinate (pinhole, no depth of field).
fn primary_ray(position: vec2<f32>) -> Ray {
    let uv = position / vec2<f32>(f32(params.image.x), f32(params.image.y));
    if (params.lens.w > 0.5) {
        return panorama_ray(uv);
    }
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let near = params.inv_view_proj * vec4<f32>(ndc, 0.0, 1.0);
    let far = params.inv_view_proj * vec4<f32>(ndc, 1.0, 1.0);
    let origin = near.xyz / near.w;
    return Ray(origin, normalize(far.xyz / far.w - origin));
}

// Centre of the pixel (or of the whole block in the Pixel style) that `pixel` belongs to.
fn pixel_centre(pixel: vec2<u32>) -> vec2<f32> {
    if (params.style.x == STYLE_PIXEL) {
        let block = max(params.style.y, 1u);
        return vec2<f32>(pixel / block * block) + vec2<f32>(f32(block) * 0.5);
    }
    return vec2<f32>(pixel) + vec2<f32>(0.5);
}

// Depth of field scatters paths over the aperture, so now and then one finds a very bright light that the average of a
// few samples cannot hide: a firefly. With the lens on, a sample brighter than this (relative luminance) is scaled
// down to it, keeping its colour.
const DEFOCUS_SAMPLE_LIMIT: f32 = 10.0;

fn limit_fireflies(sample_color: vec4<f32>) -> vec4<f32> {
    let brightness = luminance(sample_color.rgb);
    if (params.lens.z < 0.5 || brightness <= DEFOCUS_SAMPLE_LIMIT) {
        return sample_color;
    }
    return vec4<f32>(sample_color.rgb * (DEFOCUS_SAMPLE_LIMIT / brightness), sample_color.a);
}

// The Owen-Sobol point of this sample for the lens (set per sample by the trace loop).
var<private> lens_sample: vec2<f32>;

// A point of the unit aperture: the disc, or with `blades` (params.lens.z, 3 and more) the regular polygon inscribed
// in it. Keep in step with `aperture_sample` in path_tracer.rs.
fn aperture_sample(blades: f32) -> vec2<f32> {
    let phi = 2.0 * PI * lens_sample.y;
    var radius = sqrt(lens_sample.x);
    if (blades > 2.5) {
        let sector = 2.0 * PI / blades;
        let local = phi - floor(phi / sector) * sector - sector * 0.5;
        radius = radius * cos(sector * 0.5) / cos(local);
    }
    return vec2<f32>(radius * cos(phi), radius * sin(phi));
}

// Thin lens: the point where the ray crosses the focal plane stays, the ray's start moves over the aperture disc.
fn thin_lens(ray: Ray) -> Ray {
    if (params.lens.z < 0.5) {
        return ray;
    }
    let near = params.inv_view_proj * vec4<f32>(0.0, 0.0, 0.0, 1.0);
    let far = params.inv_view_proj * vec4<f32>(0.0, 0.0, 1.0, 1.0);
    let forward = normalize(far.xyz / far.w - near.xyz / near.w);
    let denominator = dot(ray.dir, forward);
    if (abs(denominator) < 1.0e-6) {
        return ray;
    }
    let plane_point = params.eye.xyz + forward * params.lens.y;
    let focus = ray.origin + ray.dir * (dot(plane_point - ray.origin, forward) / denominator);
    let frame = basis(forward);
    let spot = aperture_sample(params.lens.z) * params.lens.x;
    let origin = ray.origin + frame[0] * spot.x + frame[1] * spot.y;
    return Ray(origin, normalize(focus - origin));
}

// What `write_gbuffer` found at a pixel centre, for the history of a moved camera.
struct GBufferHit {
    // Normal and distance as stored in the G-buffer.
    geometry: vec4<f32>,
    position: vec3<f32>,
    hit: bool,
};

// First-hit geometry and albedo of one pixel for the resolve pass.
fn write_gbuffer(pixel: vec2<u32>, centre: vec2<f32>) -> GBufferHit {
    let ray = primary_ray(centre);
    let hit = trace(ray.origin, ray.dir, 0u, 0u);
    var geometry = vec4<f32>(0.0, 1.0, 0.0, 1.0e6);
    var albedo = vec3<f32>(1.0);
    var position = vec3<f32>(0.0);
    if (hit.hit) {
        geometry = vec4<f32>(hit.normal, min(hit.t, 1.0e6));
        position = ray.origin + ray.dir * hit.t;
        if (hit.color_index == GROUND_ID) {
            albedo = params.ground.rgb;
        } else {
            let surface = shade(hit.color_index, hit.model, position, hit.normal);
            // What shows through glass or haze is not the surface's color: a white albedo keeps the denoiser from
            // dividing the background by the tint (normal and distance still keep its edges).
            let clear = surface.transmission > 0.5 || surface.volume_density > 0.0;
            albedo = select(surface.base_color, vec3<f32>(1.0), clear);
        }
    }
    textureStore(gbuffer_geometry, vec2<i32>(pixel), geometry);
    textureStore(gbuffer_albedo, vec2<i32>(pixel), vec4<f32>(albedo, 1.0));
    return GBufferHit(geometry, position, hit.hit);
}

// Where the surface `hit` found in the previous view was on screen, as a pixel; x < 0 when it was not visible there
// (off screen, a different surface, or hidden behind another one).
fn reproject(hit: GBufferHit) -> vec2<f32> {
    let none = vec2<f32>(-1.0);
    let clip = params.prev_view_proj * vec4<f32>(hit.position, 1.0);
    if (clip.w <= 0.0) {
        return none;
    }
    let ndc = clip.xy / clip.w;
    if (abs(ndc.x) >= 1.0 || abs(ndc.y) >= 1.0) {
        return none;
    }
    let size = vec2<f32>(f32(params.image.x), f32(params.image.y));
    let pixel = floor(vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5) * size);
    let before = textureLoad(previous_geometry, vec2<i32>(pixel), 0);
    if (before.w >= 1.0e5 || dot(before.xyz, hit.geometry.xyz) < 0.9) {
        return none;
    }
    let near = params.prev_inv_view_proj * vec4<f32>(ndc, 0.0, 1.0);
    let expected = length(hit.position - near.xyz / near.w);
    if (abs(before.w - expected) > 0.05 * expected + 0.5) {
        return none;
    }
    return pixel;
}

// ---------------------------------------------------------------------------------------------------------------
// View passes: albedo, normal and depth of the first surface the camera ray sees. `radiance` records that hit (so the
// passes cost no extra ray) and the sample loop accumulates them beside the beauty image, so anti-aliasing and depth of
// field apply to them too and switching the shown pass never restarts the render.

struct FirstHit {
    hit: bool,
    t: f32,
    normal: vec3<f32>,
    albedo: vec3<f32>,
};

var<private> first_hit: FirstHit;

struct ViewPasses {
    // Albedo in rgb, coverage in a.
    albedo: vec4<f32>,
    // Normal as a colour in rgb, depth as a grey value in a.
    normal: vec4<f32>,
};

fn record_first_hit(hit: Hit, albedo: vec3<f32>) {
    first_hit = FirstHit(true, hit.t, hit.normal, albedo);
}

// The passes of the sample just traced along `ray`. Premultiplied, display-ready; the sky is black and empty (opaque
// black unless the background is transparent).
fn first_hit_passes(ray: Ray) -> ViewPasses {
    if (params.aov.x > 0.5) {
        // The Steps pass: dark blue for few steps through yellow to white at `aov.w` steps and more.
        let heat = clamp(f32(dda_steps) / max(params.aov.w, 1.0), 0.0, 1.0);
        let color = mix(mix(vec3<f32>(0.02, 0.03, 0.25), vec3<f32>(0.9, 0.2, 0.1), clamp(heat * 2.0, 0.0, 1.0)),
            vec3<f32>(1.0, 1.0, 0.7), clamp(heat * 2.0 - 1.0, 0.0, 1.0));
        return ViewPasses(vec4<f32>(color, 1.0), vec4<f32>(0.0));
    }
    if (!first_hit.hit) {
        return ViewPasses(vec4<f32>(0.0, 0.0, 0.0, select(1.0, 0.0, params.options.y == 1u)), vec4<f32>(0.0));
    }
    // Distance along the view direction, mapped so the nearest part of the Models is white and the farthest black.
    let near = params.inv_view_proj * vec4<f32>(0.0, 0.0, 0.0, 1.0);
    let far = params.inv_view_proj * vec4<f32>(0.0, 0.0, 1.0, 1.0);
    let forward = normalize(far.xyz / far.w - near.xyz / near.w);
    let depth = dot(ray.origin + ray.dir * first_hit.t - near.xyz / near.w, forward);
    let span = max(params.aov.z - params.aov.y, 1.0e-3);
    let grey = 1.0 - clamp((depth - params.aov.y) / span, 0.0, 1.0);
    return ViewPasses(
        vec4<f32>(first_hit.albedo, 1.0),
        vec4<f32>(first_hit.normal * 0.5 + vec3<f32>(0.5), grey),
    );
}

// ---------------------------------------------------------------------------------------------------------------
// Clay: every surface becomes the same matte grey.

fn clay_surface(surface: Surface) -> Surface {
    var clay = surface;
    clay.base_color = vec3<f32>(0.72);
    clay.metallic = 0.0;
    clay.roughness = 1.0;
    clay.transmission = 0.0;
    clay.emission_strength = 0.0;
    return clay;
}

// ---------------------------------------------------------------------------------------------------------------
// Toon: sun light quantised into three bands, hard shadows. The outlines are drawn by the resolve pass.

fn toon_shade(point: vec3<f32>, hit: Hit, surface: Surface) -> vec3<f32> {
    let normal = surface.normal;
    let sun = params.sun_dir.xyz;
    let cos_sun = dot(normal, sun);
    var lit = 0.0;
    if (cos_sun > 0.0) {
        lit = cos_sun * luminance(sun_visibility(point + normal * EPS, sun));
    }
    var band = 0.0;
    if (lit > 0.65) {
        band = 1.0;
    } else if (lit > 0.3) {
        band = 0.7;
    } else if (lit > 0.0) {
        band = 0.4;
    }
    let ambient = 0.5 * mix(params.sky_horizon.rgb, params.sky_zenith.rgb, clamp(normal.y, 0.0, 1.0));
    return surface.base_color * (ambient + params.sun_color.rgb * (band * 0.75)) + surface.emission_color * surface.emission_strength;
}

// ---------------------------------------------------------------------------------------------------------------
// Wire: dark faces with light lines along the edges between voxel faces that are not coplanar.

fn wire_background() -> vec3<f32> {
    return vec3<f32>(0.03, 0.035, 0.045);
}

fn solid_local(model: ModelRecord, cell: vec3<i32>) -> bool {
    let rel = cell - model.grid_min.xyz * CHUNK;
    let size_voxels = vec3<i32>(model.grid_size.xyz) * CHUNK;
    if (any(rel < vec3<i32>(0)) || any(rel >= size_voxels)) {
        return false;
    }
    let chunk = vec3<i32>(rel.x >> 5u, rel.y >> 5u, rel.z >> 5u);
    let slot = chunk_slot(model, chunk);
    if (slot == 0u) {
        return false;
    }
    return voxel_in(slot, rel - chunk * CHUNK) != 0u;
}

// 1.0 where `point` on the face of a voxel lies within a line width of a convex or concave edge, else 0.0.
fn wire_line(point: vec3<f32>, hit: Hit) -> f32 {
    let model = models[hit.model];
    let moved = point - model.offset.xyz;
    let local_point = vec3<f32>(dot(model.column_x.xyz, moved), dot(model.column_y.xyz, moved), dot(model.column_z.xyz, moved));
    let local_normal = round(vec3<f32>(
        dot(model.column_x.xyz, hit.normal),
        dot(model.column_y.xyz, hit.normal),
        dot(model.column_z.xyz, hit.normal),
    ));
    let cell = vec3<i32>(floor(local_point - local_normal * 0.5));
    let front = vec3<i32>(local_normal);
    let width = 0.06;
    for (var axis = 0; axis < 3; axis += 1) {
        if (front[axis] != 0) {
            continue;
        }
        let fraction = local_point[axis] - floor(local_point[axis]);
        if (min(fraction, 1.0 - fraction) >= width) {
            continue;
        }
        var step = vec3<i32>(0);
        step[axis] = select(-1, 1, fraction >= 0.5);
        let neighbour = cell + step;
        if (!solid_local(model, neighbour) || solid_local(model, neighbour + front)) {
            return 1.0;
        }
    }
    return 0.0;
}

fn wire_shade(point: vec3<f32>, hit: Hit, surface: Surface) -> vec3<f32> {
    var fill = mix(wire_background(), surface.base_color, 0.10);
    fill *= 0.55 + 0.45 * max(dot(surface.normal, params.sun_dir.xyz), 0.0);
    if (hit.color_index != GROUND_ID && wire_line(point, hit) > 0.5) {
        return vec3<f32>(1.7, 1.78, 1.9);
    }
    return fill;
}
