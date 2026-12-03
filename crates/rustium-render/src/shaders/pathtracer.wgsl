// Software path tracer: two-level DDA over a sparse chunk grid per Model (ADR 0001). Concatenated after material.wgsl.
//
// Scene data comes from trace_scene.rs (chunk pool, one chunk index grid per Shape, a list of visible Models);
// everything below is shared traversal and shading; the nearest-hit and shadow-ray functions come from trace_dda.wgsl or
// trace_rq.wgsl.

struct Params {
    // Clip space to voxel space; unprojecting the near and far plane works for perspective and orthographic cameras.
    inv_view_proj: mat4x4<f32>,
    // xyz: camera position.
    eye: vec4<f32>,
    // xyz: unit vector towards the sun, w: angular radius of the sun disc in radians.
    sun_dir: vec4<f32>,
    // rgb: sun radiance as seen by a white diffuse surface facing the sun.
    sun_color: vec4<f32>,
    sky_zenith: vec4<f32>,
    sky_horizon: vec4<f32>,
    // x: image width, y: image height, z: samples already accumulated, w: max bounces.
    image: vec4<u32>,
    // Pixels outside [xy, zw) get no new samples: they keep what they held.
    region: vec4<u32>,
    // x: ground (0 none, 1 studio, 2 shadow catcher), y: 1 = transparent background, z: samples this pass,
    // w: number of Models.
    options: vec4<u32>,
    // rgb: studio ground albedo, w: ground height.
    ground: vec4<f32>,
    // x: render style (STYLE_*), y: pixel size of the Pixel style, z: 1 = also write the G-buffer this pass, w: number
    // of emissive voxels in `emitters`.
    style: vec4<u32>,
    // x: lens radius in voxels, y: focus distance in voxels, z: 1 = depth of field is on.
    lens: vec4<f32>,
    // x: first row traced by this dispatch, y: one past the last row (the other rows were copied beforehand).
    band: vec4<u32>,
    // y/z: nearest and farthest distance of the Models along the view direction, for the depth pass (x is unused).
    aov: vec4<f32>,
    // x: samples' worth the reprojected previous view counts for (0 = none).
    history: vec4<f32>,
    prev_view_proj: mat4x4<f32>,
    prev_inv_view_proj: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> params: Params;
// Binding 1 is the Color and Material table, declared in material.wgsl.
// 32768 voxels per chunk, one byte each (the Color id, 0 = empty), four to a word.
@group(0) @binding(2) var<storage, read> pool: array<u32>;
// The chunk grids of all Shapes, one after the other: pool slot + 1 per cell, or 0 for a cell without voxels.
@group(0) @binding(3) var<storage, read> chunk_grid: array<u32>;
@group(0) @binding(4) var history: texture_2d<f32>;
@group(0) @binding(5) var output: texture_storage_2d<rgba32float, write>;
// First-hit data of every pixel for the denoiser and the toon outlines (see trace_style.wgsl): xyz normal, w distance;
// and rgb albedo.
@group(0) @binding(7) var gbuffer_geometry: texture_storage_2d<rgba32float, write>;
@group(0) @binding(8) var gbuffer_albedo: texture_storage_2d<rgba32float, write>;
// The view passes accumulated beside the beauty image, two layers each: layer 0 holds the albedo (rgb) and coverage
// (a), layer 1 the normal as a colour (rgb) and the depth as a grey value (a). They are display-ready, premultiplied by
// coverage.
@group(0) @binding(12) var history_aov: texture_2d_array<f32>;
// Emissive voxels sampled as lights: xyz is the voxel in Shape space, w the Model index (low 16 bits) and Color (high).
@group(0) @binding(14) var<storage, read> emitters: array<vec4<i32>>;
// Albedo of single-scattering GGX for a white metal: 32 x 32, row = roughness, column = view cosine (ggx_lut.rs).
@group(0) @binding(15) var<storage, read> ggx_albedo: array<f32>;
// The environment image (equirectangular, linear, top row first) and its sampling tables: `height + 1` cumulative row
// weights, then `width + 1` cumulative texel luminances per row (see environment.rs).
@group(0) @binding(16) var env_texture: texture_2d<f32>;
@group(0) @binding(17) var<storage, read> env_cdf: array<f32>;
@group(0) @binding(18) var previous_geometry: texture_2d<f32>;
@group(0) @binding(13) var output_aov: texture_storage_2d_array<rgba32float, write>;

// A visible Model: scene = (column_x, column_y, column_z) * local + offset, plus where its Shape's chunk grid is.
struct ModelRecord {
    column_x: vec4<f32>,
    column_y: vec4<f32>,
    column_z: vec4<f32>,
    offset: vec4<f32>,
    // xyz: chunk coordinate of the grid's first cell, w: where the grid starts in `chunk_grid`.
    grid_min: vec4<i32>,
    // xyz: grid size in chunks.
    grid_size: vec4<u32>,
};

@group(0) @binding(6) var<storage, read> models: array<ModelRecord>;

const CHUNK: i32 = 32;
const WORDS_PER_CHUNK: u32 = 8192u;
const GROUND_ID: u32 = 256u;
// Most tentative collisions delta tracking draws in one stretch of haze before the ray is let through.
const MAX_DELTA_STEPS = 256u;
const PI: f32 = 3.14159265;
const EPS: f32 = 0.002;
const GROUND_SLACK: f32 = 4.0 * EPS;
const FAR: f32 = 1.0e30;

// ---------------------------------------------------------------------------------------------------------------
// Random numbers (PCG).

var<private> rng_state: u32;
// Owen-scrambled Sobol points of this pixel's sample, for the first diffuse bounce's direction: the samples of a pixel
// spread evenly over the hemisphere instead of landing by chance.
var<private> first_bounce_sample: vec2<f32>;
// And for the sun's disc at the first diffuse vertex (soft shadows).
var<private> first_sun_sample: vec2<f32>;
// Owen-Sobol point of the environment next-event estimate at the first bounce (row and column of the image).
var<private> first_env_sample: vec2<f32>;

fn pcg(value: u32) -> u32 {
    let state = value * 747796405u + 2891336453u;
    let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

fn rand() -> f32 {
    rng_state = pcg(rng_state);
    return f32(rng_state >> 8u) * (1.0 / 16777216.0);
}

// Owen-scrambled Sobol (Burley 2020, "Practical Hash-based Owen Scrambling"): a low-discrepancy 2D point set whose
// every prefix of 2^k points is stratified, decorrelated between pixels by `seed`. Used for the two dimensions that
// matter most to the image (the position in the pixel and the point on the lens); the path itself keeps PCG.
fn laine_karras(value: u32, seed: u32) -> u32 {
    var x = value + seed;
    x ^= x * 0x6c50b47cu;
    x ^= x * 0xb82f1e52u;
    x ^= x * 0xc7afe638u;
    x ^= x * 0x8d22f6e6u;
    return x;
}

fn nested_uniform_scramble(value: u32, seed: u32) -> u32 {
    return reverseBits(laine_karras(reverseBits(value), seed));
}

// First two dimensions of the Sobol sequence for `index`.
fn sobol_2d(index: u32) -> vec2<u32> {
    var second = 0u;
    var matrix = 1u << 31u;
    var bits = index;
    loop {
        if (bits == 0u) {
            break;
        }
        if ((bits & 1u) != 0u) {
            second ^= matrix;
        }
        bits >>= 1u;
        matrix ^= matrix >> 1u;
    }
    return vec2<u32>(reverseBits(index), second);
}

// Point `index` of the scrambled set for one pixel and pair of dimensions, in [0, 1)².
fn owen_sobol_2d(index: u32, seed: u32) -> vec2<f32> {
    let shuffled = nested_uniform_scramble(index, seed);
    let point = sobol_2d(shuffled);
    let x = nested_uniform_scramble(point.x, pcg(seed ^ 0x68bc21ebu));
    let y = nested_uniform_scramble(point.y, pcg(seed ^ 0x02e5be93u));
    return vec2<f32>(f32(x >> 8u), f32(y >> 8u)) * (1.0 / 16777216.0);
}

// GGX microfacet reflection, sampled by visible normals (Heitz 2018). All directions are in the local frame of the
// surface normal (z up); `view` points away from the surface.
fn ggx_lambda(w: vec3<f32>, alpha: f32) -> f32 {
    let cos2 = max(w.z * w.z, 1.0e-6);
    let tan2 = (1.0 - cos2) / cos2;
    return 0.5 * (sqrt(1.0 + alpha * alpha * tan2) - 1.0);
}

fn sample_ggx_vndf(view: vec3<f32>, alpha: f32, u: vec2<f32>) -> vec3<f32> {
    let stretched = normalize(vec3<f32>(alpha * view.x, alpha * view.y, view.z));
    let length_sq = stretched.x * stretched.x + stretched.y * stretched.y;
    var t1 = vec3<f32>(1.0, 0.0, 0.0);
    if (length_sq > 1.0e-7) {
        t1 = vec3<f32>(-stretched.y, stretched.x, 0.0) * inverseSqrt(length_sq);
    }
    let t2 = cross(stretched, t1);
    let r = sqrt(u.x);
    let phi = 2.0 * PI * u.y;
    let p1 = r * cos(phi);
    var p2 = r * sin(phi);
    let blend = 0.5 * (1.0 + stretched.z);
    p2 = (1.0 - blend) * sqrt(max(1.0 - p1 * p1, 0.0)) + blend * p2;
    let h = p1 * t1 + p2 * t2 + sqrt(max(1.0 - p1 * p1 - p2 * p2, 0.0)) * stretched;
    return normalize(vec3<f32>(alpha * h.x, alpha * h.y, max(h.z, 0.0)));
}

// Bilinear lookup of the table at view cosine `mu` and roughness `roughness`.
fn ggx_directional_albedo(mu: f32, roughness: f32) -> f32 {
    let size = 32.0;
    let x = clamp(mu * size - 0.5, 0.0, size - 1.0);
    let y = clamp(roughness * size - 0.5, 0.0, size - 1.0);
    let x0 = u32(floor(x));
    let y0 = u32(floor(y));
    let x1 = min(x0 + 1u, 31u);
    let y1 = min(y0 + 1u, 31u);
    let fx = x - floor(x);
    let fy = y - floor(y);
    let top = mix(ggx_albedo[y0 * 32u + x0], ggx_albedo[y0 * 32u + x1], fx);
    let bottom = mix(ggx_albedo[y1 * 32u + x0], ggx_albedo[y1 * 32u + x1], fx);
    return max(mix(top, bottom, fy), 0.05);
}

fn view_unit_z(view: vec3<f32>) -> f32 {
    return normalize(view).z;
}

fn ggx_d(cos_h: f32, alpha: f32) -> f32 {
    let a2 = alpha * alpha;
    let d = cos_h * cos_h * (a2 - 1.0) + 1.0;
    return a2 / (PI * d * d);
}

// Solid angle of the sun disc, and the power-heuristic weight of a strategy whose pdf is `own` against one whose pdf
// is `other`.
fn sun_solid_angle() -> f32 {
    return 2.0 * PI * max(1.0 - cos(params.sun_dir.w), 1.0e-6);
}

fn power_weight(own: f32, other: f32) -> f32 {
    let a = own * own;
    return a / max(a + other * other, 1.0e-20);
}

// Orthonormal basis around `n` (Duff et al.): columns are tangent, bitangent, normal.
fn basis(n: vec3<f32>) -> mat3x3<f32> {
    let s = select(-1.0, 1.0, n.z >= 0.0);
    let a = -1.0 / (s + n.z);
    let b = n.x * n.y * a;
    return mat3x3<f32>(
        vec3<f32>(1.0 + s * n.x * n.x * a, s * b, -s * n.x),
        vec3<f32>(b, s + n.y * n.y * a, -n.y),
        n,
    );
}

fn cosine_hemisphere(n: vec3<f32>) -> vec3<f32> {
    return cosine_hemisphere_at(n, vec2<f32>(rand(), rand()));
}

// The cosine-weighted direction for the point `u` of the unit square.
fn cosine_hemisphere_at(n: vec3<f32>, u: vec2<f32>) -> vec3<f32> {
    let phi = 2.0 * PI * u.x;
    let r2 = u.y;
    let r = sqrt(r2);
    return basis(n) * vec3<f32>(r * cos(phi), r * sin(phi), sqrt(max(1.0 - r2, 0.0)));
}

fn unit_sphere() -> vec3<f32> {
    let z = 1.0 - 2.0 * rand();
    let phi = 2.0 * PI * rand();
    let r = sqrt(max(1.0 - z * z, 0.0));
    return vec3<f32>(r * cos(phi), r * sin(phi), z);
}

// ---------------------------------------------------------------------------------------------------------------
// Scene traversal.

struct Hit {
    hit: bool,
    t: f32,
    // Face normal in Scene space, pointing back towards the ray origin.
    normal: vec3<f32>,
    color_index: u32,
    // Index of the Model that was hit.
    model: u32,
    // Shadow walks only: optical depth of the haze the ray crossed before the hit (or the end of the walk).
    optical: f32,
};

// How `trace_voxels` walks.
// MODE_NEAREST: the first non-empty voxel. MODE_INSIDE: through voxels of one Material (glass, haze) up to the first
// voxel of another Material, or air; that is always a hit, a grid edge counts as air (Color 0).
// MODE_SHADOW: the first voxel that blocks sunlight; voxels whose Material does not cast shadows are skipped and haze
// only adds to `Hit::optical`.
const MODE_NEAREST: u32 = 0u;
const MODE_INSIDE: u32 = 1u;
const MODE_SHADOW: u32 = 2u;
// Colour the sunlight picks up crossing glass on the shadow ray being walked; `shadow_light` resets it.
var<private> shadow_tint: vec3<f32>;
// How much of the path a shadow ray travels through glass counts towards its tint: real glass is a pair of surfaces
// and not a solid dye, so a thick block must not turn black.
const GLASS_SHADOW_THICKNESS: f32 = 0.3;
// Optical depth beyond which a shadow ray counts as blocked.
const OPAQUE_DEPTH: f32 = 12.0;

// `color_index` of the hit that ends a walk which ran out of steps inside a medium; the path stops there.
const WALK_ABORTED: u32 = 0xffffffffu;

// Largest value one indirect contribution may add; the sun disc seen through glass or a mirror is far brighter.
const INDIRECT_CLAMP: f32 = 24.0;

fn miss() -> Hit {
    return Hit(false, FAR, vec3<f32>(0.0, 1.0, 0.0), 0u, 0u, 0.0);
}

// The face normal for a ray that crossed into its current voxel through `axis` (-1: it started there).
fn crossing_normal(dir: vec3<f32>, step: vec3<i32>, axis: i32) -> vec3<f32> {
    var normal = -dir;
    if (axis >= 0) {
        normal = vec3<f32>(0.0);
        normal[axis] = -f32(step[axis]);
    }
    return normal;
}

fn chunk_slot(model: ModelRecord, cell: vec3<i32>) -> u32 {
    let size = vec3<i32>(model.grid_size.xyz);
    return chunk_grid[u32(model.grid_min.w) + u32(cell.x + size.x * (cell.z + size.z * cell.y))];
}

fn voxel_in(slot: u32, local: vec3<i32>) -> u32 {
    let index = u32(local.x + local.z * CHUNK + local.y * CHUNK * CHUNK);
    let word = pool[(slot - 1u) * WORDS_PER_CHUNK + (index >> 2u)];
    return (word >> ((index & 3u) * 8u)) & 255u;
}

// HOT PATH: runs for every ray segment and Model. Walks the chunk grid of `model` in its Shape's space; empty chunks are skipped in one jump, occupied
// chunks are walked voxel by voxel. `mode` picks what counts as a hit (see MODE_*); `inside` is the Material index + 1
// of the glass or haze the ray travels through in MODE_INSIDE. MODE_NEAREST gives up past `t_limit`, the distance of
// a hit already found on another Model.
// Voxel and chunk steps taken by the rays of the sample being traced; the Steps view pass shows it as a heat map.
var<private> dda_steps: u32;

fn trace_voxels(model: ModelRecord, origin: vec3<f32>, dir: vec3<f32>, mode: u32, inside: u32, t_limit: f32) -> Hit {
    let grid_min = model.grid_min.xyz * CHUNK;
    let size_voxels = vec3<i32>(model.grid_size.xyz) * CHUNK;
    let box_min = vec3<f32>(grid_min);
    let box_max = vec3<f32>(grid_min + size_voxels);
    let positive = dir >= vec3<f32>(0.0);
    let safe_dir = select(dir, vec3<f32>(1.0e-20), abs(dir) < vec3<f32>(1.0e-20));
    let inv = 1.0 / safe_dir;

    let t_a = (box_min - origin) * inv;
    let t_b = (box_max - origin) * inv;
    let t_lo = min(t_a, t_b);
    let t_hi = max(t_a, t_b);
    let t_enter = max(max(t_lo.x, t_lo.y), max(t_lo.z, 0.0));
    let t_exit = min(t_hi.x, min(t_hi.y, t_hi.z));
    if (t_enter >= t_exit) {
        if (mode == MODE_INSIDE) {
            return Hit(true, 0.0, -dir, 0u, 0u, 0.0);
        }
        return miss();
    }

    if (mode == MODE_NEAREST && t_enter > t_limit) {
        return miss();
    }

    // The axis the ray entered the grid through, or -1 when it starts inside.
    var last_axis = -1;
    if (max(t_lo.x, max(t_lo.y, t_lo.z)) > 0.0) {
        last_axis = select(select(2, 1, t_lo.y >= t_lo.z), 0, t_lo.x >= t_lo.y && t_lo.x >= t_lo.z);
    }

    let start = origin + dir * (t_enter + 1.0e-3);
    var voxel = clamp(vec3<i32>(floor(start)), grid_min, grid_min + size_voxels - vec3<i32>(1));
    let step = select(vec3<i32>(-1), vec3<i32>(1), positive);
    let delta = abs(inv);
    var t_max = (vec3<f32>(voxel) + select(vec3<f32>(0.0), vec3<f32>(1.0), positive) - origin) * inv;
    var t_cur = t_enter;
    var optical = 0.0;

    // A walk crosses at most one voxel boundary per axis step, so the grid's extent bounds it (jumps over empty chunks
    // only shorten it); a ray that still runs out is a numerical failure.
    let max_steps = size_voxels.x + size_voxels.y + size_voxels.z + 4;
    // The chunk slot is read again only when the ray moves into another chunk.
    var cached_cell = vec3<i32>(-1);
    var cached_slot = 0u;
    for (var iteration = 0; iteration < max_steps; iteration += 1) {
        dda_steps += 1u;
        if (mode == MODE_NEAREST && t_cur > t_limit) {
            break;
        }
        let rel = voxel - grid_min;
        if (any(rel < vec3<i32>(0)) || any(rel >= size_voxels)) {
            break;
        }
        let cell = vec3<i32>(rel.x >> 5u, rel.y >> 5u, rel.z >> 5u);
        if (any(cell != cached_cell)) {
            cached_cell = cell;
            cached_slot = chunk_slot(model, cell);
        }
        let slot = cached_slot;
        if (slot == 0u && mode == MODE_INSIDE) {
            // An empty chunk is air: the medium ends here.
            return Hit(true, t_cur, crossing_normal(dir, step, last_axis), 0u, 0u, 0.0);
        }
        if (slot == 0u) {
            // Jump to where the ray leaves this empty chunk.
            let cell_min = vec3<f32>(grid_min + cell * CHUNK);
            let boundary = select(cell_min, cell_min + vec3<f32>(f32(CHUNK)), positive);
            let t_leave = (boundary - origin) * inv;
            var axis = 0;
            var t_axis = t_leave.x;
            if (t_leave.y < t_axis) {
                axis = 1;
                t_axis = t_leave.y;
            }
            if (t_leave.z < t_axis) {
                axis = 2;
                t_axis = t_leave.z;
            }
            t_cur = t_axis;
            voxel = vec3<i32>(floor(origin + dir * t_axis));
            voxel[axis] = select(i32(cell_min[axis]) - 1, i32(cell_min[axis]) + CHUNK, positive[axis]);
            last_axis = axis;
            t_max = (vec3<f32>(voxel) + select(vec3<f32>(0.0), vec3<f32>(1.0), positive) - origin) * inv;
            continue;
        }
        let found = voxel_in(slot, rel - cell * CHUNK);
        if (mode == MODE_INSIDE) {
            if (found == 0u || color_graph(found) + 1u != inside) {
                return Hit(true, t_cur, crossing_normal(dir, step, last_axis), found, 0u, 0.0);
            }
        } else if (mode == MODE_SHADOW) {
            if (found != 0u) {
                var flags = color_flags(found);
                if (params.style.x == STYLE_CLAY || params.style.x == STYLE_TOON) {
                    // These styles draw glass and haze as solid, so they shade like solids.
                    flags = 0u;
                }
                if ((flags & COLOR_NO_SHADOW) == 0u) {
                    if ((flags & (COLOR_VOLUMETRIC | COLOR_TRANSMISSIVE)) == 0u) {
                        return Hit(true, t_cur, crossing_normal(dir, step, last_axis), found, 0u, optical);
                    }
                    let t_next = min(t_max.x, min(t_max.y, t_max.z));
                    let centre = vec3<f32>(voxel) + vec3<f32>(0.5);
                    // `centre` is in Shape space; the Material's World-space position is the Scene one.
                    let scene_centre = model.column_x.xyz * centre.x + model.column_y.xyz * centre.y + model.column_z.xyz * centre.z
                        + model.offset.xyz;
                    let stretch = max(t_next - t_cur, 0.0);
                    let medium = evaluate_material(found, scene_centre, vec3<f32>(0.0, 1.0, 0.0), centre, vec3<f32>(0.0, 1.0, 0.0));
                    if ((flags & COLOR_VOLUMETRIC) != 0u) {
                        // Haze dims the light by its density over the stretch of the voxel the ray crosses.
                        optical += medium.volume_density * stretch;
                        if (optical > OPAQUE_DEPTH) {
                            return Hit(true, t_cur, crossing_normal(dir, step, last_axis), found, 0u, optical);
                        }
                    } else {
                        // Glass lets part of the sunlight through: its transmission, tinted by its color, per voxel of
                        // path (the ray is not bent, so this is a cheap stand-in for the refracted light).
                        let tint = clamp(medium.base_color * medium.transmission, vec3<f32>(0.001), vec3<f32>(1.0));
                        shadow_tint *= pow(tint, vec3<f32>(stretch * GLASS_SHADOW_THICKNESS));
                    }
                }
            }
        } else if (found != 0u) {
            return Hit(true, t_cur, crossing_normal(dir, step, last_axis), found, 0u, 0.0);
        }
        var axis = 0;
        var t_axis = t_max.x;
        if (t_max.y < t_axis) {
            axis = 1;
            t_axis = t_max.y;
        }
        if (t_max.z < t_axis) {
            axis = 2;
            t_axis = t_max.z;
        }
        t_cur = t_axis;
        t_max[axis] += delta[axis];
        voxel[axis] += step[axis];
        last_axis = axis;
    }
    if (mode == MODE_INSIDE) {
        let rel_end = voxel - grid_min;
        if (any(rel_end < vec3<i32>(0)) || any(rel_end >= size_voxels)) {
            // The ray left the grid: beyond is air.
            return Hit(true, t_cur, crossing_normal(dir, step, last_axis), 0u, 0u, 0.0);
        }
        // The walk ran out of steps still inside the grid: end the path instead of letting light through.
        return Hit(true, t_cur, crossing_normal(dir, step, last_axis), WALK_ABORTED, 0u, 0.0);
    }
    var result = miss();
    result.optical = optical;
    return result;
}

// Traces `model` (the record of Model `index`, or a one-chunk stand-in for it): the ray is moved into the Model's Shape
// space (the transforms are signed axis permutations, so lengths and `t` carry over unchanged) and the hit normal is
// moved back. `mode`, `inside` and `t_limit` as for `trace_voxels`.
fn trace_record(model: ModelRecord, index: u32, origin: vec3<f32>, dir: vec3<f32>, mode: u32, inside: u32, t_limit: f32) -> Hit {
    let moved = origin - model.offset.xyz;
    let local_origin = vec3<f32>(dot(model.column_x.xyz, moved), dot(model.column_y.xyz, moved), dot(model.column_z.xyz, moved));
    let local_dir = vec3<f32>(dot(model.column_x.xyz, dir), dot(model.column_y.xyz, dir), dot(model.column_z.xyz, dir));
    var result = trace_voxels(model, local_origin, local_dir, mode, inside, t_limit);
    if (result.hit) {
        let n = result.normal;
        result.normal = model.column_x.xyz * n.x + model.column_y.xyz * n.y + model.column_z.xyz * n.z;
        result.model = index;
    }
    return result;
}

// `evaluate_material` for a point on Model `model`: its Shape-space position and normal come from the Model's
// transform, which is the inverse of the one `trace_record` applies to rays.
fn shade(color_index: u32, model: u32, point: vec3<f32>, normal: vec3<f32>) -> Surface {
    let record = models[model];
    let moved = point - record.offset.xyz;
    let local_position = vec3<f32>(dot(record.column_x.xyz, moved), dot(record.column_y.xyz, moved), dot(record.column_z.xyz, moved));
    let local_normal = vec3<f32>(dot(record.column_x.xyz, normal), dot(record.column_y.xyz, normal), dot(record.column_z.xyz, normal));
    return evaluate_material(color_index, point, normal, local_position, local_normal);
}

fn trace_model(index: u32, origin: vec3<f32>, dir: vec3<f32>, mode: u32, inside: u32) -> Hit {
    return trace_record(models[index], index, origin, dir, mode, inside, FAR);
}

// `trace_scene_hit` (nearest hit over all visible Models) and `shadow_light` (the sunlight that gets along a ray, per
// colour channel: 0 behind a voxel that casts shadows, dimmed by haze, dimmed and tinted by glass, 1 in the open) come from the traversal
// variant that is compiled in: trace_dda.wgsl (software) or trace_rq.wgsl (hardware ray query). Both return the same
// `Hit`, so everything below is shared.

// The nearest surface along the ray: every visible Model, plus the ground plane when it is on. A ray travelling
// through glass or haze (`inside` = Material index + 1) only looks at the Model it is in. Where Models overlap, the earlier one wins.
fn trace(origin: vec3<f32>, dir: vec3<f32>, inside: u32, inside_model: u32) -> Hit {
    var result = trace_scene_hit(origin, dir, inside, inside_model);
    // A ray that has just left the underside of a Model (or glass resting on the ground) starts a hair below the
    // ground, so the plane counts from `GROUND_SLACK` under it; such a ray meets it at once.
    if (inside == 0u && params.options.x != 0u && params.style.x != STYLE_WIRE && dir.y < -1.0e-5
        && origin.y > params.ground.w - GROUND_SLACK) {
        let t_ground = max((params.ground.w - origin.y) / dir.y, 0.0);
        if (t_ground < result.t) {
            result = Hit(true, t_ground, vec3<f32>(0.0, 1.0, 0.0), GROUND_ID, 0u, 0.0);
        }
    }
    return result;
}

// ---------------------------------------------------------------------------------------------------------------
// Lighting.

fn sky(dir: vec3<f32>) -> vec3<f32> {
    var color = mix(params.sky_horizon.rgb, params.sky_zenith.rgb, pow(clamp(dir.y, 0.0, 1.0), 0.45));
    if (dir.y < 0.0) {
        color = params.sky_horizon.rgb * 0.5;
    }
    let along_sun = max(dot(dir, params.sun_dir.xyz), 0.0);
    return color + params.sun_color.rgb * pow(along_sun, 48.0) * 0.06;
}

fn env_enabled() -> bool {
    return params.band.z != 0u;
}

// Longitude and latitude of a direction as 0..1 coordinates of the image; the turn of the image is
// `params.sky_horizon.w` radians.
fn env_uv(dir: vec3<f32>) -> vec2<f32> {
    let phi = atan2(dir.z, dir.x) - params.sky_horizon.w;
    return vec2<f32>(fract(phi / (2.0 * PI) + 0.5), acos(clamp(dir.y, -1.0, 1.0)) / PI);
}

fn env_direction(uv: vec2<f32>) -> vec3<f32> {
    let phi = (uv.x - 0.5) * 2.0 * PI + params.sky_horizon.w;
    let theta = uv.y * PI;
    let ring = sin(theta);
    return vec3<f32>(ring * cos(phi), cos(theta), ring * sin(phi));
}

fn env_texel(uv: vec2<f32>) -> vec2<i32> {
    let dims = vec2<i32>(textureDimensions(env_texture));
    return clamp(vec2<i32>(uv * vec2<f32>(dims)), vec2<i32>(0), dims - vec2<i32>(1));
}

fn env_radiance(dir: vec3<f32>) -> vec3<f32> {
    return textureLoad(env_texture, env_texel(env_uv(dir)), 0).rgb * params.sky_zenith.w;
}

// Solid-angle density of sampling `dir` with `sample_environment`: the texel's luminance over the sum of luminance times
// row solid angle, per texel solid angle.
fn env_pdf(dir: vec3<f32>) -> f32 {
    let dims = textureDimensions(env_texture);
    let total = env_cdf[dims.y];
    if (total <= 0.0) {
        return 0.0;
    }
    let lum = luminance(textureLoad(env_texture, env_texel(env_uv(dir)), 0).rgb);
    return lum * f32(dims.x * dims.y) / (2.0 * PI * PI * total);
}

// Importance-samples the image by luminance. xyz: direction, w: solid-angle pdf (zero when the image is black).
fn sample_environment(u: vec2<f32>) -> vec4<f32> {
    let dims = textureDimensions(env_texture);
    let total = env_cdf[dims.y];
    if (total <= 0.0) {
        return vec4<f32>(0.0, 1.0, 0.0, 0.0);
    }
    let wanted_row = u.x * total;
    var low = 0u;
    var high = dims.y;
    while (high - low > 1u) {
        let middle = (low + high) / 2u;
        if (env_cdf[middle] <= wanted_row) {
            low = middle;
        } else {
            high = middle;
        }
    }
    let row = low;
    let base = dims.y + 1u + row * (dims.x + 1u);
    let wanted_column = u.y * env_cdf[base + dims.x];
    low = 0u;
    high = dims.x;
    while (high - low > 1u) {
        let middle = (low + high) / 2u;
        if (env_cdf[base + middle] <= wanted_column) {
            low = middle;
        } else {
            high = middle;
        }
    }
    let uv = vec2<f32>((f32(low) + rand()) / f32(dims.x), (f32(row) + rand()) / f32(dims.y));
    let dir = env_direction(uv);
    return vec4<f32>(dir, env_pdf(dir));
}

// Radiance of the sun disc. The next-event estimate treats `sun_color` as the irradiance over pi (a Lambertian surface
// facing the sun returns `base_color * sun_color`), so the disc's radiance is `pi * sun_color / solid_angle`; with this
// a surface lit by sampling the disc and the disc seen directly carry the same energy.
fn sun_disc(dir: vec3<f32>) -> vec3<f32> {
    let cos_radius = cos(params.sun_dir.w);
    if (dot(dir, params.sun_dir.xyz) > cos_radius) {
        let solid_angle = 2.0 * PI * max(1.0 - cos_radius, 1.0e-6);
        return params.sun_color.rgb * (PI / solid_angle);
    }
    return vec3<f32>(0.0);
}

// A direction inside the cone of the sun disc, for soft shadows.
fn sun_sample() -> vec3<f32> {
    return sun_sample_at(vec2<f32>(rand(), rand()));
}

// The direction for the point `u` of the unit square.
fn sun_sample_at(u: vec2<f32>) -> vec3<f32> {
    let frame = basis(params.sun_dir.xyz);
    let radius = tan(params.sun_dir.w) * sqrt(u.x);
    let phi = 2.0 * PI * u.y;
    return normalize(params.sun_dir.xyz + frame[0] * (radius * cos(phi)) + frame[1] * (radius * sin(phi)));
}

// A point on the surface of a random emissive voxel: a random face of a random voxel, uniform over the face. The pdf
// per unit area is (chance of the voxel) / 6, which keeps the MIS weights below consistent.
struct LightSample {
    point: vec3<f32>,
    normal: vec3<f32>,
    color_index: u32,
    model: u32,
}

fn sample_emitter(shaded: vec3<f32>) -> LightSample {
    let count = params.style.w;
    // The light is chosen by its power: a binary search of the cumulative table that follows the records.
    let u = rand();
    var low = 0u;
    var high = count - 1u;
    while (low < high) {
        let middle = (low + high) / 2u;
        if (bitcast<f32>(emitters[count + middle].x) < u) {
            low = middle + 1u;
        } else {
            high = middle;
        }
    }
    let record = emitters[low];
    let model_index = u32(record.w) & 0xffffu;
    let model = models[model_index];
    // From outside a cube at most three faces can be seen, one per axis: the one on the shaded point's side. Picking
    // among those three (instead of all six) wastes no sample on a face that faces away.
    let axis = min(u32(rand() * 3.0), 2u);
    let centre = model.column_x.xyz * (f32(record.x) + 0.5) + model.column_y.xyz * (f32(record.y) + 0.5)
        + model.column_z.xyz * (f32(record.z) + 0.5) + model.offset.xyz;
    var axis_direction = model.column_x.xyz;
    if (axis == 1u) {
        axis_direction = model.column_y.xyz;
    } else if (axis == 2u) {
        axis_direction = model.column_z.xyz;
    }
    let positive = dot(axis_direction, shaded - centre) >= 0.0;
    var local_normal = vec3<f32>(0.0);
    local_normal[axis] = select(-1.0, 1.0, positive);
    var spot = vec3<f32>(rand(), rand(), rand());
    spot[axis] = select(0.0, 1.0, positive);
    let local = vec3<f32>(record.xyz) + spot;
    var light: LightSample;
    light.point = model.column_x.xyz * local.x + model.column_y.xyz * local.y + model.column_z.xyz * local.z + model.offset.xyz;
    light.normal = model.column_x.xyz * local_normal.x + model.column_y.xyz * local_normal.y + model.column_z.xyz * local_normal.z;
    light.color_index = u32(record.w) >> 16u;
    light.model = model_index;
    return light;
}

// Solid-angle pdf of choosing the point at distance `distance` on a light face whose normal makes `cos_light` with
// the direction back to the shaded point.
// `color_index` is the light's Color, whose weight over the sum of all weights is the chance of choosing its voxel.
fn emitter_pdf(distance: f32, cos_light: f32, color_index: u32) -> f32 {
    let count = params.style.w;
    let chance = bitcast<f32>(emitters[2u * count + color_index].x) / max(bitcast<f32>(emitters[2u * count + 256u].x), 1.0e-6);
    return distance * distance * chance / (3.0 * max(cos_light, 1.0e-4));
}

fn schlick(cos_theta: f32, r0: f32) -> f32 {
    return r0 + (1.0 - r0) * pow(clamp(1.0 - cos_theta, 0.0, 1.0), 5.0);
}

// Whether `point` can see the sun along `dir`: 1.0 in the open, 0.0 when something is in the way.
fn sun_visibility(point: vec3<f32>, dir: vec3<f32>) -> vec3<f32> {
    return shadow_light(point, dir);
}

// `shadow_light` as a single number, for the places that only need how much light arrives.
fn shadow_transmittance(origin: vec3<f32>, dir: vec3<f32>) -> f32 {
    return luminance(shadow_light(origin, dir));
}

fn luminance(color: vec3<f32>) -> f32 {
    return dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// Unpolarised Fresnel reflectance of a dielectric interface for light going from index `n_i` into `n_t`: 0 when the
// indices match, 1 under total internal reflection.
fn fresnel_dielectric(cos_i: f32, n_i: f32, n_t: f32) -> f32 {
    let eta = n_i / n_t;
    let sin2_t = eta * eta * (1.0 - cos_i * cos_i);
    if (sin2_t >= 1.0) {
        return 1.0;
    }
    let cos_t = sqrt(1.0 - sin2_t);
    let rs = (n_i * cos_i - n_t * cos_t) / max(n_i * cos_i + n_t * cos_t, 1.0e-6);
    let rp = (n_t * cos_i - n_i * cos_t) / max(n_t * cos_i + n_i * cos_t, 1.0e-6);
    return 0.5 * (rs * rs + rp * rp);
}

// Henyey-Greenstein phase function for the cosine between the directions of travel before and after scattering.
fn hg_phase(cos_theta: f32, g: f32) -> f32 {
    let denominator = 1.0 + g * g - 2.0 * g * cos_theta;
    return (1.0 - g * g) / (4.0 * PI * pow(max(denominator, 1.0e-4), 1.5));
}

// A new direction of travel after scattering, distributed by the Henyey-Greenstein function around `dir`.
fn sample_hg(dir: vec3<f32>, g: f32) -> vec3<f32> {
    let u = rand();
    var cos_theta = 1.0 - 2.0 * u;
    if (abs(g) > 1.0e-3) {
        let square = (1.0 - g * g) / (1.0 - g + 2.0 * g * u);
        cos_theta = (1.0 + g * g - square * square) / (2.0 * g);
    }
    let sin_theta = sqrt(max(1.0 - cos_theta * cos_theta, 0.0));
    let phi = 2.0 * PI * rand();
    return basis(dir) * vec3<f32>(sin_theta * cos(phi), sin_theta * sin(phi), cos_theta);
}

// Forward scattering of haze, shared by the scatter direction and the sun's phase value.

// Russian roulette: after a few bounces dim paths may end; the survivors are brightened to stay unbiased.
fn russian_roulette(throughput: ptr<function, vec3<f32>>, bounces: u32) -> bool {
    if (bounces > 3u) {
        let value = *throughput;
        let survive = clamp(max(value.x, max(value.y, value.z)), 0.05, 1.0);
        if (rand() > survive) {
            return false;
        }
        *throughput = value / survive;
    }
    return true;
}

// HOT PATH: one path through the scene. Returns premultiplied radiance in rgb and coverage in a.
//
// The path may travel through a medium: glass or haze voxels of one Material (`medium` = Material index + 1, 0 in
// open air). Inside it, haze scatters the ray (free-flight distance from the Material's density, sun by next-event
// estimation) and the first voxel of a different Material is an interface: Fresnel decides between reflecting and
// refracting, total internal reflection included.
fn radiance(start: vec3<f32>, start_dir: vec3<f32>) -> vec4<f32> {
    var origin = start;
    var dir = start_dir;
    var throughput = vec3<f32>(1.0);
    var color = vec3<f32>(0.0);
    var alpha = 1.0;
    var medium = 0u;
    var medium_color = 0u;
    var medium_model = 0u;
    var medium_ior = 1.0;
    var bounces = 0u;
    first_hit.hit = false;
    dda_steps = 0u;
    var specular = true;
    // Solid-angle pdf of the reflection that produced the current ray when the sun may also be sampled directly
    // (rough metal); zero for mirrors and glass, where only the ray can find the sun.
    var sun_pdf_of_ray = 0.0;
    // Solid-angle pdf of the diffuse bounce that produced the current ray while lights are sampled; zero otherwise.
    var light_pdf_of_ray = 0.0;
    // The same for the environment image alone: the pdf of the bounce, haze scatter or reflection that produced the
    // current ray, which a miss weighs against sampling the image directly. Zero when the image was not sampled.
    var env_bsdf_pdf = 0.0;
    // The ray has not been bent or scattered since the camera, so a sky behind it is the background.
    var straight = true;
    let max_bounces = params.image.w;

    for (var segment = 0u; segment < (max_bounces + 1u) * 3u + 2u; segment += 1u) {
        if (bounces > max_bounces) {
            break;
        }
        let hit = trace(origin, dir, medium, medium_model);
        if (hit.hit && hit.color_index == WALK_ABORTED) {
            break;
        }

        if (medium != 0u) {
            // Haze: sample where the ray scatters; the Material's colour is the albedo.
            // Delta tracking against the bound `volume_majorant`: tentative collisions are drawn at the bound's rate
            // and accepted with the density found there over the bound. A plain density is its own bound, so the
            // first collision is accepted and this is the one free-flight draw it always was; a pattern is
            // evaluated where the collision falls.
            var haze = shade(medium_color, medium_model, origin, -dir);
            var flight = 0.0;
            var collided = false;
            if (haze.volume_majorant > 0.0) {
                for (var tentative = 0u; tentative < MAX_DELTA_STEPS; tentative += 1u) {
                    flight += -log(max(1.0 - rand(), 1.0e-7)) / haze.volume_majorant;
                    if (hit.hit && flight >= hit.t) {
                        break;
                    }
                    let here = shade(medium_color, medium_model, origin + dir * flight, -dir);
                    if (rand() * haze.volume_majorant < here.volume_density) {
                        haze = here;
                        collided = true;
                        break;
                    }
                }
            }
            if (collided) {
                {
                    let at = origin + dir * flight;
                    throughput *= min(haze.volume_color, vec3<f32>(1.0));
                    let sun = sun_sample();
                    color += min(throughput * params.sun_color.rgb
                        * (PI * hg_phase(dot(dir, sun), haze.volume_g) * shadow_light(at, sun)), vec3<f32>(INDIRECT_CLAMP));
                    // Next-event estimation of the environment image through the haze, against the phase function.
                    if (env_enabled()) {
                        let sampled = sample_environment(vec2<f32>(rand(), rand()));
                        if (sampled.w > 0.0) {
                            let phase = hg_phase(dot(dir, sampled.xyz), haze.volume_g);
                            let lit = throughput * env_radiance(sampled.xyz) * shadow_light(at, sampled.xyz)
                                * (phase / sampled.w * power_weight(sampled.w, phase));
                            color += min(lit, vec3<f32>(INDIRECT_CLAMP));
                        }
                    }
                    let scattered = sample_hg(dir, haze.volume_g);
                    // The pdf of the scattered ray is the phase function itself; the image weighs it at a miss.
                    env_bsdf_pdf = select(0.0, hg_phase(dot(dir, scattered), haze.volume_g), env_enabled());
                    dir = scattered;
                    origin = at;
                    bounces += 1u;
                    specular = false;
                    straight = false;
                    if (!russian_roulette(&throughput, bounces)) {
                        break;
                    }
                    continue;
                }
            }
        }

        if (!hit.hit) {
            if (straight && params.options.y == 1u) {
                alpha = 0.0;
            } else if (bounces == 0u && params.style.x == STYLE_WIRE) {
                color = wire_background();
            } else {
                let sun_weight = select(1.0, power_weight(sun_pdf_of_ray, 1.0 / sun_solid_angle()), sun_pdf_of_ray > 0.0);
                var backdrop = sky(dir);
                if (env_enabled()) {
                    // The image found by a diffuse bounce is weighted against sampling it directly.
                    backdrop = env_radiance(dir)
                        * select(1.0, power_weight(env_bsdf_pdf, env_pdf(dir)), env_bsdf_pdf > 0.0);
                }
                let seen = throughput * (backdrop + select(vec3<f32>(0.0), sun_disc(dir) * sun_weight, specular));
                // Only a path that came straight from the camera shows the sun at its full brightness.
                color += select(min(seen, vec3<f32>(INDIRECT_CLAMP)), seen, straight);
            }
            break;
        }

        let point = origin + dir * hit.t;
        let facing = max(dot(-dir, hit.normal), 0.0);

        // Color 0 only comes back from inside a medium: the medium ended and air follows.
        let air = hit.color_index == 0u;
        var surface: Surface;
        if (air) {
            surface.base_color = vec3<f32>(1.0);
            surface.normal = hit.normal;
            surface.transmission = 1.0;
            surface.ior = 1.0;
        } else if (hit.color_index == GROUND_ID) {
            surface.base_color = params.ground.rgb;
            surface.normal = hit.normal;
            surface.roughness = 1.0;
            surface.ior = 1.5;
            if (segment == 0u) {
                record_first_hit(hit, params.ground.rgb);
            }
        } else {
            surface = shade(hit.color_index, hit.model, point, hit.normal);
            if (segment == 0u) {
                // What shows through glass or haze is not the surface's color: the view passes show white there.
                let clear = surface.transmission > 0.5 || surface.volume_density > 0.0;
                record_first_hit(hit, select(surface.base_color, vec3<f32>(1.0), clear));
            }
            if (params.style.x == STYLE_CLAY) {
                surface = clay_surface(surface);
            }
            var emission_weight = 1.0;
            if (light_pdf_of_ray > 0.0 && (material_table.colors[hit.color_index].graph & COLOR_EMITTER) != 0u) {
                emission_weight = power_weight(light_pdf_of_ray, emitter_pdf(hit.t, dot(hit.normal, -dir), hit.color_index));
            }
            color += throughput * surface.emission_color * surface.emission_strength * emission_weight;
        }
        let normal = surface.normal;
        // The weight applied to this hit's emission; any other bounce goes on without one.
        light_pdf_of_ray = 0.0;
        env_bsdf_pdf = 0.0;

        // Toon sees through glass and haze: the ray passes straight, tinted, and the first opaque surface behind is shaded.
        let toon_clear = params.style.x == STYLE_TOON
            && (air || (hit.color_index != GROUND_ID && (surface.transmission > 0.5 || surface.volume_density > 0.0)));
        if (toon_clear) {
            surface.ior = 1.0;
            surface.roughness = 0.0;
            surface.transmission = 1.0;
        }
        if (bounces == 0u && !toon_clear && (params.style.x == STYLE_TOON || params.style.x == STYLE_WIRE)
            && !(hit.color_index == GROUND_ID && params.options.x == 2u)) {
            // Non-photographic styles shade the first hit only.
            color = throughput * select(toon_shade(point, hit, surface), wire_shade(point, hit, surface), params.style.x == STYLE_WIRE);
            break;
        }

        if (hit.color_index == GROUND_ID && bounces == 0u && params.options.x == 2u) {
            // Shadow catcher: show only how much light the ground loses to the model.
            let up = vec3<f32>(0.0, 1.0, 0.0);
            let sun = sun_sample();
            let open_sun = max(sun.y, 0.0) * luminance(params.sun_color.rgb);
            let open_sky = 0.5 * luminance(params.sky_horizon.rgb + params.sky_zenith.rgb);
            let lit = open_sun * luminance(sun_visibility(point + up * EPS, sun))
                + open_sky * shadow_transmittance(point + up * EPS, cosine_hemisphere(up));
            let ratio = clamp(lit / max(open_sun + open_sky, 1.0e-4), 0.0, 1.0);
            if (params.options.y == 1u) {
                color = vec3<f32>(0.0);
                alpha = (1.0 - ratio) * 0.7;
            } else {
                color = params.sky_horizon.rgb * mix(0.45, 1.0, ratio);
            }
            break;
        }

        let r1 = rand();
        // Sun next-event estimate of the clear coat, made at every vertex that can take the coat or the diffuse branch
        // below (not only when the coat is drawn, which would make it rare and heavy): the coat's GGX lobe weighted by the
        // chance of the coat, against the ray that finds the sun after a coat bounce.
        let opaque_dielectric = !(air || r1 < surface.transmission)
            && r1 >= surface.transmission + (1.0 - surface.transmission) * surface.metallic;
        let coat_chance = schlick(facing, 0.04) * clamp(1.0 - surface.roughness, 0.0, 1.0);
        let coat_alpha = max(surface.roughness * surface.roughness, 1.0e-3);
        if (opaque_dielectric && coat_alpha > 2.0e-3 && coat_chance > 1.0e-4) {
            let frame_n = basis(normal);
            let view_n = normalize(vec3<f32>(dot(-dir, frame_n[0]), dot(-dir, frame_n[1]), max(dot(-dir, normal), 1.0e-4)));
            let sun_n = sun_sample();
            let sun_local_n = vec3<f32>(dot(sun_n, frame_n[0]), dot(sun_n, frame_n[1]), dot(sun_n, normal));
            if (sun_local_n.z > 0.0) {
                let lambda_n = ggx_lambda(view_n, coat_alpha);
                let facet_n = normalize(view_n + sun_local_n);
                let d = ggx_d(facet_n.z, coat_alpha);
                let g2 = 1.0 / (1.0 + lambda_n + ggx_lambda(sun_local_n, coat_alpha));
                let brdf_cos = coat_chance * d * g2 / (4.0 * view_n.z);
                let pdf_bsdf = coat_chance * (1.0 / (1.0 + lambda_n)) * d / (4.0 * view_n.z);
                let weight = power_weight(1.0 / sun_solid_angle(), pdf_bsdf);
                let lit = throughput * brdf_cos * params.sun_color.rgb * PI
                    * sun_visibility(point + normal * EPS, sun_n) * weight;
                color += select(min(lit, vec3<f32>(INDIRECT_CLAMP)), lit, straight);
            }
        }
        var bounced = true;
        if (air || r1 < surface.transmission) {
            // An interface between the current medium (or air) and the next one: reflect or refract.
            let n_from = medium_ior;
            let n_to = select(surface.ior, 1.0, air);
            var roughness = surface.roughness;
            if (air) {
                roughness = shade(medium_color, medium_model, point, hit.normal).roughness;
            }
            // Rough glass: the microfacet normal is the face normal scattered by the roughness.
            var facet = hit.normal;
            let alpha_r = roughness * roughness;
            if (alpha_r > 1.0e-4) {
                let scattered = normalize(hit.normal + alpha_r * unit_sphere());
                if (dot(scattered, -dir) > 0.05) {
                    facet = scattered;
                }
            }
            let cos_i = max(dot(-dir, facet), 0.0);
            var refracted = refract(dir, facet, n_from / n_to);
            if (dot(refracted, hit.normal) >= 0.0 || dot(refracted, refracted) < 0.25) {
                refracted = refract(dir, hit.normal, n_from / n_to);
            }
            let can_refract = dot(refracted, refracted) > 0.25;
            if (!can_refract || rand() < fresnel_dielectric(cos_i, n_from, n_to)) {
                var mirror = reflect(dir, facet);
                if (dot(mirror, hit.normal) <= 0.0) {
                    mirror = reflect(dir, hit.normal);
                }
                dir = mirror;
                origin = point + hit.normal * EPS;
                straight = false;
            } else {
                // A straight pass (same index, no roughness) is not a bounce, so fog and clear sheets cost nothing.
                bounced = abs(n_from - n_to) > 1.0e-4 || alpha_r > 1.0e-4;
                straight = straight && !bounced;
                dir = normalize(refracted);
                origin = point - hit.normal * EPS;
                if (air) {
                    medium = 0u;
                    medium_ior = 1.0;
                } else {
                    // Glass is tinted by its base color; haze that does not bend light is tinted by its scattering.
                    if (surface.ior > 1.001 || surface.volume_density <= 0.0) {
                        throughput *= surface.base_color;
                    }
                    medium = color_graph(hit.color_index) + 1u;
                    medium_color = hit.color_index;
                    medium_model = hit.model;
                    medium_ior = surface.ior;
                }
            }
            specular = true;
            sun_pdf_of_ray = 0.0;
        } else if (r1 < surface.transmission + (1.0 - surface.transmission) * surface.metallic) {
            // Metal: GGX reflection sampled by visible normals. The weight is Fresnel times G2 / G1 (height-correlated
            // Smith); a perfect mirror (alpha near zero) reduces to the tinted mirror it always was.
            let alpha_g = max(surface.roughness * surface.roughness, 1.0e-3);
            let frame = basis(normal);
            let view_local = vec3<f32>(dot(-dir, frame[0]), dot(-dir, frame[1]), max(dot(-dir, normal), 1.0e-4));
            let half_local = sample_ggx_vndf(normalize(view_local), alpha_g, vec2<f32>(rand(), rand()));
            let light_local = reflect(-normalize(view_local), half_local);
            if (light_local.z <= 0.0) {
                // The sampled facet reflects into the surface: the path ends.
                break;
            }
            let v_dot_h = max(dot(normalize(view_local), half_local), 0.0);
            let fresnel = surface.base_color + (vec3<f32>(1.0) - surface.base_color) * pow(1.0 - v_dot_h, 5.0);
            let lambda_v = ggx_lambda(normalize(view_local), alpha_g);
            let lambda_l = ggx_lambda(light_local, alpha_g);
            let shadowing = (1.0 + lambda_v) / (1.0 + lambda_v + lambda_l);
            // Multiple-scattering compensation (Turquin): the light single scattering loses comes back, tinted by F0.
            let view_albedo = ggx_directional_albedo(view_unit_z(view_local), surface.roughness);
            let compensation = vec3<f32>(1.0) + surface.base_color * (1.0 / view_albedo - 1.0);
            // Next-event estimation of the sun against this vertex's GGX lobe, weighted by the power heuristic.
            let sun_dir = sun_sample();
            let sun_local = vec3<f32>(dot(sun_dir, frame[0]), dot(sun_dir, frame[1]), dot(sun_dir, normal));
            let view_unit = normalize(view_local);
            if (sun_local.z > 0.0 && alpha_g > 2.0e-3) {
                let facet = normalize(view_unit + sun_local);
                let sun_v_dot_h = max(dot(view_unit, facet), 0.0);
                let d = ggx_d(facet.z, alpha_g);
                let lambda_sun = ggx_lambda(sun_local, alpha_g);
                let g2 = 1.0 / (1.0 + lambda_v + lambda_sun);
                let f_sun = surface.base_color + (vec3<f32>(1.0) - surface.base_color) * pow(1.0 - sun_v_dot_h, 5.0);
                // BRDF times cosine, then the sun's irradiance over pi times pi.
                let brdf_cos = f_sun * compensation * (d * g2 / (4.0 * view_unit.z));
                let pdf_bsdf = (1.0 / (1.0 + lambda_v)) * d / (4.0 * view_unit.z);
                let weight = power_weight(1.0 / sun_solid_angle(), pdf_bsdf);
                let lit = throughput * brdf_cos * params.sun_color.rgb * PI
                    * sun_visibility(point + normal * EPS, sun_dir) * weight;
                color += select(min(lit, vec3<f32>(INDIRECT_CLAMP)), lit, straight);
            }
            // Next-event estimation of the environment image against the same lobe.
            if (env_enabled() && alpha_g > 2.0e-3) {
                let sampled = sample_environment(select(vec2<f32>(rand(), rand()), first_env_sample, bounces == 0u));
                let env_local = vec3<f32>(dot(sampled.xyz, frame[0]), dot(sampled.xyz, frame[1]), dot(sampled.xyz, normal));
                if (env_local.z > 0.0 && sampled.w > 0.0) {
                    let facet = normalize(view_unit + env_local);
                    let env_v_dot_h = max(dot(view_unit, facet), 0.0);
                    let d = ggx_d(facet.z, alpha_g);
                    let g2 = 1.0 / (1.0 + lambda_v + ggx_lambda(env_local, alpha_g));
                    let f_env = surface.base_color + (vec3<f32>(1.0) - surface.base_color) * pow(1.0 - env_v_dot_h, 5.0);
                    let brdf_cos = f_env * compensation * (d * g2 / (4.0 * view_unit.z));
                    let pdf_bsdf = (1.0 / (1.0 + lambda_v)) * d / (4.0 * view_unit.z);
                    let blocker = trace(point + normal * EPS, sampled.xyz, 0u, 0u);
                    if (!blocker.hit) {
                        let weight = power_weight(sampled.w, pdf_bsdf);
                        let lit = throughput * brdf_cos * env_radiance(sampled.xyz) / sampled.w * weight;
                        color += select(min(lit, vec3<f32>(INDIRECT_CLAMP)), lit, straight);
                    }
                }
            }
            // Pdf of the reflection just sampled (visible normals): zero for a near mirror, which only the ray can find.
            sun_pdf_of_ray = 0.0;
            if (alpha_g > 2.0e-3) {
                sun_pdf_of_ray = (1.0 / (1.0 + lambda_v)) * ggx_d(half_local.z, alpha_g) / (4.0 * view_unit.z);
                env_bsdf_pdf = select(0.0, sun_pdf_of_ray, env_enabled());
            }
            dir = normalize(frame * light_local);
            origin = point + normal * EPS;
            throughput *= fresnel * shadowing * compensation;
            specular = true;
            straight = false;
        } else if (rand() < schlick(facing, 0.04) * clamp(1.0 - surface.roughness, 0.0, 1.0)) {
            // Clear coat on glossy dielectrics: a GGX lobe of the surface's roughness sampled by visible normals (a mirror
            // while the surface is polished), weighted by G2 / G1 as the metal's lobe is.
            let alpha_c = max(surface.roughness * surface.roughness, 1.0e-3);
            let frame_c = basis(normal);
            let view_c = normalize(vec3<f32>(dot(-dir, frame_c[0]), dot(-dir, frame_c[1]), max(dot(-dir, normal), 1.0e-4)));
            let half_c = sample_ggx_vndf(view_c, alpha_c, vec2<f32>(rand(), rand()));
            let light_c = reflect(-view_c, half_c);
            sun_pdf_of_ray = 0.0;
            if (alpha_c > 2.0e-3 && light_c.z > 0.0) {
                let lambda_c = ggx_lambda(view_c, alpha_c);
                let shadowing_c = (1.0 + lambda_c) / (1.0 + lambda_c + ggx_lambda(light_c, alpha_c));
                dir = normalize(frame_c * light_c);
                throughput *= shadowing_c;
                // The pdf of this direction as the sun's estimate above counted it: the coat's chance times the lobe's.
                sun_pdf_of_ray = coat_chance * (1.0 / (1.0 + lambda_c)) * ggx_d(half_c.z, alpha_c) / (4.0 * view_c.z);
            } else {
                dir = reflect(dir, normal);
            }
            origin = point + normal * EPS;
            specular = true;
            straight = false;
        } else {
            // Diffuse: sun by next-event estimation, everything else by a cosine-weighted bounce.
            let sun = sun_sample_at(select(vec2<f32>(rand(), rand()), first_sun_sample, bounces == 0u));
            let cos_sun = dot(normal, sun);
            if (cos_sun > 0.0) {
                let shadow_origin = point + normal * EPS;
                let lit = throughput * surface.base_color * params.sun_color.rgb * (cos_sun * sun_visibility(shadow_origin, sun));
                color += select(min(lit, vec3<f32>(INDIRECT_CLAMP)), lit, straight);
            }
            // Next-event estimation of the emissive voxels (a random point on a random face), weighted against the
            // cosine-weighted bounce below by the power heuristic.
            if (params.style.w > 0u) {
                let light = sample_emitter(point);
                let to_light = light.point - point;
                let distance = length(to_light);
                let toward = to_light / max(distance, 1.0e-6);
                let cos_surface = dot(normal, toward);
                let cos_light = dot(light.normal, -toward);
                if (cos_surface > 0.0 && cos_light > 0.0 && distance > 1.0e-3) {
                    let blocker = trace(point + normal * EPS, toward, 0u, 0u);
                    if (!blocker.hit || blocker.t > distance - 0.02) {
                        let emitted = shade(light.color_index, light.model, light.point, light.normal);
                        let pdf_light = emitter_pdf(distance, cos_light, light.color_index);
                        let weight = power_weight(pdf_light, cos_surface / PI);
                        let lit = throughput * surface.base_color * emitted.emission_color * emitted.emission_strength
                            * (cos_surface / PI / pdf_light * weight);
                        color += select(min(lit, vec3<f32>(INDIRECT_CLAMP)), lit, straight);
                    }
                }
            }
            // Next-event estimation of the environment image by luminance.
            if (env_enabled()) {
                let sampled = sample_environment(select(vec2<f32>(rand(), rand()), first_env_sample, bounces == 0u));
                let cos_env = dot(normal, sampled.xyz);
                if (cos_env > 0.0 && sampled.w > 0.0) {
                    let blocker = trace(point + normal * EPS, sampled.xyz, 0u, 0u);
                    if (!blocker.hit) {
                        let weight = power_weight(sampled.w, cos_env / PI);
                        let lit = throughput * surface.base_color * env_radiance(sampled.xyz)
                            * (cos_env / PI / sampled.w * weight);
                        color += select(min(lit, vec3<f32>(INDIRECT_CLAMP)), lit, straight);
                    }
                }
            }
            dir = select(cosine_hemisphere(normal), cosine_hemisphere_at(normal, first_bounce_sample), bounces == 0u);
            origin = point + normal * EPS;
            throughput *= surface.base_color;
            specular = false;
            light_pdf_of_ray = select(0.0, max(dot(dir, normal), 1.0e-4) / PI, params.style.w > 0u || env_enabled());
            env_bsdf_pdf = select(0.0, max(dot(dir, normal), 1.0e-4) / PI, env_enabled());
            straight = false;
        }
        if (bounced) {
            bounces += 1u;
        }
        if (!russian_roulette(&throughput, bounces)) {
            break;
        }
    }
    return vec4<f32>(max(color, vec3<f32>(0.0)), alpha);
}

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) global_id: vec3<u32>) {
    // The dispatch covers the rows of this pass's band only.
    let id = vec3<u32>(global_id.x, global_id.y + params.band.x, global_id.z);
    let width = params.image.x;
    let height = params.image.y;
    if (id.x >= width || id.y >= height || id.y >= params.band.y) {
        return;
    }
    let pixel = vec2<i32>(id.xy);
    let previous = textureLoad(history, pixel, 0);
    let previous_albedo = textureLoad(history_aov, pixel, 0, 0);
    let previous_normal = textureLoad(history_aov, pixel, 1, 0);
    var result = vec4<f32>(0.0);
    var result_albedo = vec4<f32>(0.0);
    var result_normal = vec4<f32>(0.0);
    let in_region = id.x >= params.region.x && id.y >= params.region.y && id.x < params.region.z && id.y < params.region.w;
    if (!in_region) {
        // Outside the region nothing new is traced: the picture there stays as it was.
        textureStore(output, pixel, previous);
        textureStore(output_aov, pixel, 0, previous_albedo);
        textureStore(output_aov, pixel, 1, previous_normal);
        return;
    }
    let block = max(params.style.y, 1u);
    let pixelated = params.style.x == STYLE_PIXEL;
    // The Pixel style traces one pixel per block; the resolve pass copies it over the rest of the block.
    let traced = !pixelated || (id.x % block == 0u && id.y % block == 0u);
    if (traced) {
        let done = params.image.z;
        let count = params.options.z;
        let spread = select(1.0, f32(block), pixelated);
        var sum = vec4<f32>(0.0);
        var sum_albedo = vec4<f32>(0.0);
        var sum_normal = vec4<f32>(0.0);
        for (var s = 0u; s < count; s += 1u) {
            rng_state = pcg(id.x + id.y * width + pcg(done + s + 1u) * 2654435761u);
            let pixel_seed = pcg(id.x + pcg(id.y + 0x9e3779b9u));
            let jitter = owen_sobol_2d(done + s, pixel_seed);
            lens_sample = owen_sobol_2d(done + s, pcg(pixel_seed ^ 0x85ebca6bu));
            first_bounce_sample = owen_sobol_2d(done + s, pcg(pixel_seed ^ 0xc2b2ae35u));
            first_sun_sample = owen_sobol_2d(done + s, pcg(pixel_seed ^ 0x27d4eb2fu));
            first_env_sample = owen_sobol_2d(done + s, pcg(pixel_seed ^ 0x165667b1u));
            let position = vec2<f32>(id.xy) + jitter * spread;
            var ray = primary_ray(position);
            ray = thin_lens(ray);
            sum += limit_fireflies(radiance(ray.origin, ray.dir));
            let passes = first_hit_passes(ray);
            sum_albedo += passes.albedo;
            sum_normal += passes.normal;
        }
        let weight = f32(count) / f32(done + count);
        var seed = previous;
        // At `done == 0` the weight is 1 and the seed does not matter, unless history makes it smaller.
        var colour_weight = weight;
        var gbuffer_hit = GBufferHit(vec4<f32>(0.0, 1.0, 0.0, 1.0e6), vec3<f32>(0.0), false);
        if (params.style.z == 1u) {
            gbuffer_hit = write_gbuffer(id.xy, pixel_centre(id.xy));
        }
        if (done == 0u && params.history.x > 0.0 && gbuffer_hit.hit) {
            // The camera only moved: the previous picture, reprojected onto what this pixel sees now, is history.
            let reprojected = reproject(gbuffer_hit);
            if (reprojected.x >= 0.0) {
                seed = textureLoad(history, vec2<i32>(reprojected.xy), 0);
                colour_weight = f32(count) / (f32(count) + params.history.x);
            }
        }
        result = mix(seed, sum / f32(count), colour_weight);
        result_albedo = mix(previous_albedo, sum_albedo / f32(count), weight);
        result_normal = mix(previous_normal, sum_normal / f32(count), weight);
    }
    textureStore(output, pixel, result);
    textureStore(output_aov, pixel, 0, result_albedo);
    textureStore(output_aov, pixel, 1, result_normal);
}
