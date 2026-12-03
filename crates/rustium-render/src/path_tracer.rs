//! Progressive compute-shader path tracer (ADR 0001): traverses the chunk grid uploaded by [`TraceScene`],
//! accumulates samples into an `Rgba32Float` texture and tonemaps the result into the viewport.

#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
#[cfg(not(target_arch = "wasm32"))]
use rustium_core::MaterialGraph;
use rustium_core::NodeId;
use tracing::warn;
use web_time::{Duration, Instant};

use crate::bloom::{BloomChain, BloomPipelines};
use crate::environment::Environment;
use crate::error::Error;
use crate::material_compiler::default_compiled;
#[cfg(not(target_arch = "wasm32"))]
use crate::material_compiler::{CompileError, compile_materials};
use crate::materials::MaterialBuffers;
use crate::ray_scene::RayScene;
use crate::resolve::{self, ResolveInput, Resolver};
use crate::trace_scene::TraceScene;

const ACCUM_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
const WORKGROUP: u32 = 8;

/// Analytic sky presets (Light tab); the sun colour and softness come with them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sky {
    /// Blue sky, warm sun.
    Clear,
    /// Grey, soft light.
    Overcast,
    /// Orange horizon, low red sun.
    Sunset,
    /// Dark blue, a dim cold light.
    Night,
}

impl Sky {
    /// Every preset, in menu order.
    pub const ALL: [Self; 4] = [Self::Clear, Self::Overcast, Self::Sunset, Self::Night];

    /// Linear zenith colour, horizon colour, sun radiance and sun angular radius (radians).
    fn look(self) -> ([f32; 3], [f32; 3], [f32; 3], f32) {
        match self {
            Self::Clear => ([0.16, 0.34, 0.78], [0.62, 0.74, 0.90], [2.2, 2.0, 1.75], 0.035),
            Self::Overcast => ([0.42, 0.45, 0.50], [0.62, 0.64, 0.67], [0.45, 0.45, 0.45], 0.30),
            Self::Sunset => ([0.10, 0.18, 0.42], [0.95, 0.48, 0.24], [3.0, 1.45, 0.6], 0.05),
            Self::Night => ([0.008, 0.014, 0.04], [0.03, 0.045, 0.09], [0.25, 0.32, 0.6], 0.04),
        }
    }
}

/// Which traversal finds the nearest hit and shadow rays; settable in Settings → Performance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RayTracing {
    /// Hardware ray query when the adapter has it, the software DDA otherwise.
    #[default]
    Auto,
    /// The software two-level DDA, which runs on every GPU.
    Software,
    /// Hardware ray query (acceleration structures); falls back to software where the adapter lacks it.
    Hardware,
}

/// The traversal a [`PathTracer`] actually runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraceEngine {
    /// Two-level DDA in the compute shader.
    Software,
    /// Hardware ray query over chunk boxes, voxel DDA inside each box.
    Hardware,
}

impl RayTracing {
    /// The engine this preference gives on `device`: hardware only where the device was opened with ray query.
    pub fn resolve(self, device: &wgpu::Device) -> TraceEngine {
        let capable = device.features().contains(wgpu::Features::EXPERIMENTAL_RAY_QUERY);
        if self == Self::Hardware && !capable {
            warn!("hardware ray query requested but the device lacks it, using the software tracer");
        }
        if capable && self != Self::Software {
            TraceEngine::Hardware
        } else {
            TraceEngine::Software
        }
    }
}

/// What the ground below the model looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ground {
    /// No ground: rays going down see the sky.
    None,
    /// A light matte floor that catches shadows and bounce light.
    Studio,
    /// Invisible floor that only shows the shadow the model casts.
    Shadow,
}

/// How the image is shaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderStyle {
    /// Full path tracing with the Colors' material graphs.
    Traced,
    /// Every surface the same matte grey, lit by the sun and sky.
    Clay,
    /// Sun light in three flat bands with dark outlines on silhouettes and creases.
    Toon,
    /// Rendered at a coarse resolution and enlarged without smoothing.
    Pixel,
    /// Light lines on the edges between voxel faces over dark faces.
    Wire,
}

impl RenderStyle {
    /// Every style, in the order of the Style row.
    pub const ALL: [Self; 5] = [Self::Traced, Self::Clay, Self::Toon, Self::Pixel, Self::Wire];

    /// The number the shaders use for this style.
    pub(crate) fn index(self) -> u32 {
        match self {
            Self::Traced => 0,
            Self::Clay => 1,
            Self::Toon => 2,
            Self::Pixel => 3,
            Self::Wire => 4,
        }
    }
}

/// Which layer of the render is shown and saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderPass {
    /// The finished picture.
    Beauty,
    /// The Color of the first surface each pixel sees, without lighting.
    Albedo,
    /// Surface normals as colours (`xyz * 0.5 + 0.5`).
    Normal,
    /// Distance from the camera, near is bright.
    Depth,
    /// How many voxel and chunk steps the rays of each pixel took, as a heat map (a debugging aid).
    Steps,
}

impl RenderPass {
    /// Every pass, in menu order.
    pub const ALL: [Self; 5] = [Self::Beauty, Self::Albedo, Self::Normal, Self::Depth, Self::Steps];

    pub(crate) fn index(self) -> u32 {
        match self {
            Self::Beauty => 0,
            Self::Albedo => 1,
            Self::Normal => 2,
            Self::Depth => 3,
            Self::Steps => 4,
        }
    }
}

/// A thin lens for depth of field. Lengths are in voxels, the unit of the Scene.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThinLens {
    /// Camera position.
    pub eye: [f32; 3],
    /// Radius of the aperture; zero is a pinhole.
    pub radius: f32,
    /// Distance from the camera to the plane that is in focus, along the view direction.
    pub focus_distance: f32,
    /// Aperture blades: 0 is a round opening, 3 and more a regular polygon.
    pub blades: u32,
}

/// A point `(x, y)` of the unit aperture for the uniform samples `u`, `v` in 0..1: the disc for fewer than three
/// blades, else the regular polygon with that many corners inscribed in it. Keep in step with `aperture_sample` in
/// `trace_style.wgsl`.
#[must_use]
pub fn aperture_sample(blades: u32, u: f32, v: f32) -> [f32; 2] {
    let phi = std::f32::consts::TAU * v;
    if blades < 3 {
        let radius = u.sqrt();
        return [radius * phi.cos(), radius * phi.sin()];
    }
    let n = blades as f32;
    let sector = std::f32::consts::TAU / n;
    let angle = phi.rem_euclid(std::f32::consts::TAU);
    let local = angle % sector - sector * 0.5;
    // Distance from the centre to the polygon's edge along this direction.
    let edge = (sector * 0.5).cos() / local.cos();
    let radius = u.sqrt() * edge;
    [radius * angle.cos(), radius * angle.sin()]
}

/// How the camera turns a pixel into a ray.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Projection {
    /// The view's own camera: perspective or orthographic, whatever `inv_view_proj` says.
    #[default]
    View,
    /// 360° × 180° equirectangular panorama around the camera position.
    Equirectangular,
    /// 360° cylinder around the camera position; the height keeps the image's aspect.
    Cylindrical,
}

impl Projection {
    /// Every choice, in menu order.
    pub const ALL: [Self; 3] = [Self::View, Self::Equirectangular, Self::Cylindrical];

    /// Value of `params.lens.w` in the shader.
    fn code(self) -> f32 {
        match self {
            Self::View => 0.0,
            Self::Equirectangular => 1.0,
            Self::Cylindrical => 2.0,
        }
    }

    /// Whether rays leave from the camera position in every direction, which the denoiser's guides cannot follow.
    #[must_use]
    pub fn is_panoramic(self) -> bool {
        self != Self::View
    }
}

/// Direction of the panorama ray through `(u, v)` (0..=1 across and down the image) in the camera's own frame
/// (x right, y up, z forward), for an image of `aspect` = height / width. The shader's `panorama_ray` does the same.
#[must_use]
pub fn panorama_direction(projection: Projection, u: f32, v: f32, aspect: f32) -> [f32; 3] {
    let longitude = (u - 0.5) * std::f32::consts::TAU;
    let (sin_lon, cos_lon) = longitude.sin_cos();
    let direction = if projection == Projection::Cylindrical {
        let height = (0.5 - v) * std::f32::consts::TAU * aspect;
        Vec3::new(sin_lon, height, cos_lon)
    } else {
        let latitude = (0.5 - v) * std::f32::consts::PI;
        let (sin_lat, cos_lat) = latitude.sin_cos();
        Vec3::new(cos_lat * sin_lon, sin_lat, cos_lat * cos_lon)
    };
    direction.normalize().to_array()
}

/// Colour temperature that leaves the picture as it is.
pub const NEUTRAL_KELVIN: f32 = 6500.0;

/// RGB colour of a black body at `kelvin` (Tanner Helland's fit), linear-ish, each channel `0..=1`.
fn kelvin_colour(kelvin: f32) -> [f32; 3] {
    let t = kelvin.clamp(1000.0, 15000.0) / 100.0;
    let red = if t <= 66.0 {
        255.0
    } else {
        329.698_73 * (t - 60.0).powf(-0.133_204_76)
    };
    let green = if t <= 66.0 {
        99.470_8 * t.ln() - 161.119_57
    } else {
        288.122_17 * (t - 60.0).powf(-0.075_514_85)
    };
    let blue = if t >= 66.0 {
        255.0
    } else if t <= 19.0 {
        0.0
    } else {
        138.517_73 * (t - 10.0).ln() - 305.044_8
    };
    [red, green, blue].map(|c| (c / 255.0).clamp(0.0, 1.0))
}

/// Per-channel gain that makes light of `kelvin` look white: 1 for [`NEUTRAL_KELVIN`], warm light (low Kelvin) gets
/// its red pulled down and its blue pushed up. The gain keeps the luminance of grey.
#[must_use]
pub fn white_balance_gain(kelvin: f32) -> [f32; 3] {
    let reference = kelvin_colour(NEUTRAL_KELVIN);
    let light = kelvin_colour(kelvin);
    let raw = [0, 1, 2].map(|i| reference[i] / light[i].max(0.02));
    let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let scale = 1.0 / luma(raw).max(1e-4);
    raw.map(|c| c * scale)
}

/// How linear radiance becomes display colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tonemapper {
    /// ACES filmic with a lifted toe.
    #[default]
    Aces,
    /// Khronos PBR Neutral: keeps base colours as they are until highlights compress.
    Neutral,
    /// `AgX` (Troy Sobotka's look, in Benjamin Wrensch's polynomial form): soft highlights that desaturate towards
    /// white.
    AgX,
}

impl Tonemapper {
    /// Every choice, in menu order.
    pub const ALL: [Self; 3] = [Self::Aces, Self::Neutral, Self::AgX];

    fn code(self) -> f32 {
        match self {
            Self::Aces => 0.0,
            Self::Neutral => 1.0,
            Self::AgX => 2.0,
        }
    }
}

/// Everything the path tracer needs for one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TraceFrame {
    /// Column-major clip-to-voxel-space matrix of the camera.
    pub inv_view_proj: [[f32; 4]; 4],
    /// Image size in pixels; the accumulation texture has exactly this size.
    pub size: (u32, u32),
    /// Samples per pixel to accumulate before stopping.
    pub samples: u32,
    /// Most bounces per path.
    pub bounces: u32,
    /// Sun azimuth in degrees.
    pub sun_turn_degrees: f32,
    /// Sun elevation above the horizon in degrees.
    pub sun_height_degrees: f32,
    /// Sky preset.
    pub sky: Sky,
    /// Ground option.
    pub ground: Ground,
    /// Whether pixels that see only the sky get zero coverage.
    pub transparent: bool,
    /// Pixel rectangle `[x0, y0, x1, y1)` to render; `None` renders the whole image.
    pub region: Option<[u32; 4]>,
    /// Whether to keep accumulating; paused frames only redraw.
    pub running: bool,
    /// Where the image is shown on the target, `[x, y, width, height]` in target pixels.
    pub frame_rect: [f32; 4],
    /// Linear exposure multiplier applied before tonemapping.
    pub exposure: f32,
    /// The tonemapping curve.
    pub tonemapper: Tonemapper,
    /// How pixels become rays.
    pub projection: Projection,
    /// Share of the light that bleeds from highlights into their surroundings, `0` for none.
    pub bloom: f32,
    /// Brightness multiplier of the environment image, when one is set (see [`PathTracer::set_environment`]).
    pub env_intensity: f32,
    /// Turn of the environment image around the vertical axis, in degrees.
    pub env_rotation_degrees: f32,
    /// Colour temperature of the light that should look white, in Kelvin ([`NEUTRAL_KELVIN`] changes nothing).
    pub white_balance_kelvin: f32,
    /// How the image is shaded.
    pub style: RenderStyle,
    /// Whether the accumulated image is denoised for display and readback.
    pub denoise: bool,
    /// Depth of field; `None` renders with a pinhole.
    pub lens: Option<ThinLens>,
    /// Which layer is shown. Passes other than [`RenderPass::Beauty`] are already display-ready colours: they are
    /// shown without exposure and tonemapping, and [`TraceImage::display_ready`] says so for saving.
    pub pass: RenderPass,
}

/// The part of a [`TraceFrame`] that changes what is rendered; any difference restarts accumulation. The shown pass is
/// not part of it: every pass is accumulated beside the beauty image, so switching only changes the resolve stage.
#[derive(Debug, Clone, Copy, PartialEq)]
struct TraceKey {
    inv_view_proj: [[f32; 4]; 4],
    size: (u32, u32),
    bounces: u32,
    sun: [f32; 2],
    sky: Sky,
    ground: Ground,
    transparent: bool,
    region: Option<[u32; 4]>,
    style: RenderStyle,
    lens: Option<ThinLens>,
    projection: Projection,
    environment: [f32; 2],
}

impl TraceFrame {
    fn key(&self) -> TraceKey {
        TraceKey {
            inv_view_proj: self.inv_view_proj,
            size: self.size,
            bounces: self.bounces,
            sun: [self.sun_turn_degrees, self.sun_height_degrees],
            sky: self.sky,
            ground: self.ground,
            transparent: self.transparent,
            region: self.region,
            style: self.style,
            lens: self.lens,
            projection: self.projection,
            environment: [self.env_intensity, self.env_rotation_degrees],
        }
    }

    fn resolve_input(&self, samples: u32, block: u32) -> ResolveInput {
        ResolveInput {
            inv_view_proj: self.inv_view_proj,
            size: self.size,
            style: self.style,
            denoise: self.denoise,
            pass: self.pass,
            samples,
            lens: self
                .lens
                .filter(|lens| lens.radius > 0.0)
                .map(|lens| (lens.radius, lens.focus_distance)),
            block,
        }
    }
}

/// How far accumulation has come.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TraceProgress {
    /// Samples per pixel accumulated so far.
    pub samples: u32,
    /// Samples per pixel the current frame asks for.
    pub target: u32,
    /// How much of the next sample the band-by-band sweep has traced, `0.0..1.0`.
    pub partial: f32,
    /// Increases every time accumulation restarts.
    pub generation: u64,
}

/// The accumulated image copied back to the CPU.
#[derive(Debug, Clone, PartialEq)]
pub struct TraceImage {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Samples per pixel the image holds.
    pub samples: u32,
    /// Linear RGBA, premultiplied alpha, row-major from the top-left, `width * height * 4` floats.
    pub rgba: Vec<f32>,
    /// Whether the colours are an AOV pass that must be saved as they are, without exposure and tonemapping.
    pub display_ready: bool,
    /// The curve the picture was shown with, for saving it the same way.
    pub tonemapper: Tonemapper,
    /// The white balance the picture was shown with, in Kelvin.
    pub white_balance_kelvin: f32,
    /// The bloom share the picture was shown with.
    pub bloom: f32,
}

/// Uniform block of `shaders/pathtracer.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Params {
    inv_view_proj: [[f32; 4]; 4],
    eye: [f32; 4],
    sun_dir: [f32; 4],
    sun_color: [f32; 4],
    sky_zenith: [f32; 4],
    sky_horizon: [f32; 4],
    image: [u32; 4],
    region: [u32; 4],
    options: [u32; 4],
    ground: [f32; 4],
    style: [u32; 4],
    lens: [f32; 4],
    band: [u32; 4],
    aov: [f32; 4],
    /// x: how many samples' worth the reprojected picture of the previous view counts for (0 = no history).
    history: [f32; 4],
    /// Clip space of the previous view, and its inverse.
    prev_view_proj: [[f32; 4]; 4],
    prev_inv_view_proj: [[f32; 4]; 4],
}

const _: () = assert!(size_of::<Params>() == 64 + 14 * 16 + 128);

/// How many samples' worth the reprojected picture of the previous view counts for when the camera moved.
const HISTORY_WEIGHT: f32 = 2.0;

/// Steps per sample that the Steps pass shows as white.
const STEPS_HEAT_FULL: f32 = 256.0;

/// Uniform block of `shaders/present.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct PresentParams {
    frame: [f32; 4],
    image: [f32; 4],
    letterbox: [f32; 4],
    /// x: 1 when the image is display-ready and skips exposure and tonemapping.
    options: [f32; 4],
    /// rgb: per-channel gain of the white balance.
    balance: [f32; 4],
}

const _: () = assert!(size_of::<PresentParams>() == 80);

/// First-hit data the trace pass writes for the resolve stage.
#[derive(Debug)]
struct GBuffer {
    geometry: wgpu::Texture,
    /// The geometry of the previous view, copied aside before the first sample of a moved view overwrites it.
    previous_geometry: wgpu::Texture,
    albedo: wgpu::Texture,
}

#[derive(Debug)]
struct Accumulation {
    size: (u32, u32),
    textures: [wgpu::Texture; 2],
    gbuffer: GBuffer,
    /// The view passes (albedo, normal, depth) accumulated beside the beauty image: two layers, ping-pong like
    /// `textures`.
    passes: [wgpu::Texture; 2],
    /// `compute_groups[i]` reads texture `i` and writes texture `1 - i`.
    compute_groups: [wgpu::BindGroup; 2],
    present_group: wgpu::BindGroup,
    bloom: BloomChain,
}

/// The inputs of the resolve stage that are not samples.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ResolveKey {
    size: (u32, u32),
    style: RenderStyle,
    denoise: bool,
    pass: RenderPass,
    block: u32,
}

/// The compute pipeline, its accumulation textures and the GPU scene it walks.
#[derive(Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent on/off switches of one renderer"
)]
pub struct PathTracer {
    scene: TraceScene,
    /// Acceleration structures; present exactly when the engine is [`TraceEngine::Hardware`].
    rays: Option<RayScene>,
    materials: MaterialBuffers,
    compute_layout: wgpu::BindGroupLayout,
    compute_pipeline_layout: wgpu::PipelineLayout,
    compute_pipeline: wgpu::ComputePipeline,
    present_layout: wgpu::BindGroupLayout,
    present_pipeline: wgpu::RenderPipeline,
    bloom_pipelines: BloomPipelines,
    resolver: Resolver,
    /// What the resolved texture was last produced from; a difference means it is stale.
    resolved_for: Option<ResolveKey>,
    params_buffer: wgpu::Buffer,
    /// `E(mu, roughness)` of single-scattering GGX (see `ggx_lut.rs`), for the multiple-scattering compensation.
    ggx_albedo: wgpu::Buffer,
    present_buffer: wgpu::Buffer,
    /// The environment image (a 1x1 black one when none is set) and the tables to sample it by.
    env_texture: wgpu::Texture,
    env_cdf: wgpu::Buffer,
    environment: Option<Environment>,
    env_generation: u64,
    accumulation: Option<Accumulation>,
    /// Scene buffer generation the bind groups were built against.
    bound_generation: u64,
    key: Option<TraceKey>,
    /// Index of the texture holding the latest result.
    current: usize,
    /// Timestamp queries around the trace pass; `Some(None)` once found unsupported.
    #[expect(clippy::option_option, reason = "None: not asked yet; Some(None): unsupported")]
    timer: Option<Option<crate::gpu_timer::GpuTimer>>,
    /// GPU milliseconds the last offline trace pass took, when timestamps are supported.
    last_trace_ms: Option<f64>,
    tonemapper: Tonemapper,
    white_balance_kelvin: f32,
    bloom: f32,
    samples_done: u32,
    /// First row of the sample the viewport is tracing band by band; `0` between samples.
    sweep_row: u32,
    budget: BandBudget,
    /// Whether the view (or anything else that restarts accumulation) changed since the previous frame.
    changed: bool,
    /// Whether a moved camera keeps the previous picture as history (the interactive viewport only).
    temporal: bool,
    /// Samples' worth the history counts for in the current view; 0 when there is none.
    history_blend: f32,
    /// The previous view's G-buffer still has to be copied aside before the first pass of the current view.
    history_pending: bool,
    /// Clip space of the previous view and its inverse, for the history of the current one.
    previous_matrices: Option<(Mat4, Mat4)>,
    /// The coarse preview of a new view is being traced: it has no history.
    in_coarse_pass: bool,
    /// Block size of the coarse picture shown until the first sample of the current view is complete; `None` once
    /// the picture is fine everywhere.
    coarse: Option<u32>,
    /// When the viewport last encoded a frame that traced, to time the frames.
    last_traced: Option<Instant>,
    /// Corners of the visible Models, for the depth pass.
    bounds: Option<(Vec3, Vec3)>,
    target_samples: u32,
    generation: u64,
}

/// How long one interface frame may take while the viewport traces; the sweep adapts its band to stay near it.
const FRAME_BUDGET: Duration = Duration::from_millis(33);
/// The first band of a sweep, in rows, before any frame time is known.
const FIRST_BAND_ROWS: u32 = 128;
/// The most frames one sweep of the picture may be spread over.
const MAX_SWEEP_FRAMES: u32 = 32;
/// The coarsest block of the preview picture shown while the view changes.
const MAX_PREVIEW_BLOCK: u32 = 16;

/// The frame as the coarse picture shows it: the Pixel style (one traced pixel per block, copied over the block)
/// without denoising.
fn coarse_frame(frame: &TraceFrame) -> TraceFrame {
    TraceFrame {
        style: RenderStyle::Pixel,
        denoise: false,
        ..*frame
    }
}

/// The block of the coarse picture: at least `wanted`, and a whole number of the Pixel style's own blocks when that
/// style is on, so the pixels the sweep traces are the ones the coarse picture reads.
fn coarse_block(wanted: u32, style: RenderStyle, style_block: u32) -> u32 {
    if style == RenderStyle::Pixel {
        wanted.max(style_block).div_ceil(style_block) * style_block
    } else {
        wanted
    }
}

/// Decides how many rows of the picture one interface frame traces, so a slow GPU keeps the interface responsive: the
/// band shrinks when frames take too long and grows back when there is time to spare. A full sweep of all bands adds
/// one sample per pixel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BandBudget {
    rows: u32,
    /// Whether frames are timed; off, every frame traces the whole picture.
    timed: bool,
}

impl BandBudget {
    const fn new() -> Self {
        Self {
            rows: FIRST_BAND_ROWS,
            timed: true,
        }
    }

    /// The fewest rows a band may have: one workgroup row, but never so few that a sweep takes more than
    /// [`MAX_SWEEP_FRAMES`] frames. Frame time that does not scale with the band (interface, present, copies) would
    /// otherwise shrink the band without making the frame any shorter.
    fn minimum_rows(height: u32) -> u32 {
        (height.div_ceil(MAX_SWEEP_FRAMES).div_ceil(WORKGROUP) * WORKGROUP)
            .max(WORKGROUP)
            .min(height.max(1))
    }

    /// Adapts to the time the last frame took (interface and trace together) and returns the rows for the next one,
    /// at least [`BandBudget::minimum_rows`] and at most `height`.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the scaled row count is positive and at most twice a u32 that was an image height"
    )]
    fn next_rows(&mut self, last_frame: Option<Duration>, height: u32) -> u32 {
        if !self.timed {
            return height;
        }
        let minimum = Self::minimum_rows(height);
        if let Some(took) = last_frame {
            let ratio = FRAME_BUDGET.as_secs_f64() / took.as_secs_f64().max(1.0e-4);
            // Inside a 25% window around the budget the band stays; outside it moves by at most a factor of two.
            if !(0.8..=1.25).contains(&ratio) {
                let scaled = f64::from(self.rows) * ratio.clamp(0.5, 2.0);
                self.rows = (scaled as u32).max(minimum);
            }
        }
        self.rows = self.rows.clamp(minimum, height.max(minimum));
        // Whole workgroup rows, except that the last band may end at the image edge.
        if self.rows < height {
            self.rows = (self.rows / WORKGROUP * WORKGROUP).max(minimum);
        }
        self.rows
    }

    /// Edge length of the blocks of the coarse picture that covers the whole image while a new view has no complete
    /// sample yet; `None` when the GPU traces the whole picture within the budget anyway. A block costs one ray, so
    /// the picture takes about `1 / block²` of a full sample.
    fn preview_block(self, height: u32) -> Option<u32> {
        if !self.timed || self.rows >= height {
            return None;
        }
        let ratio = f64::from(height) / f64::from(self.rows.max(1));
        let mut block = 2;
        while f64::from(block * block) < ratio && block < MAX_PREVIEW_BLOCK {
            block *= 2;
        }
        Some(block)
    }
}

/// Bytes of GPU memory one pixel of a [`PathTracer`] image takes: two accumulation textures, two G-buffer textures, two
/// denoiser scratch textures, the resolved image and two two-layer view pass textures, 16 bytes each.
const BYTES_PER_PIXEL: u64 = 11 * 16;
/// The most video memory one tracer's images may take (3 GiB). `wgpu` reports no memory size, so this is a
/// conservative stand-in for a GPU with 8 GB, leaving room for the viewport tracer that runs beside an offline one.
const MAX_IMAGE_BYTES: u64 = 3 << 30;

/// GPU memory the textures of a `size` image take.
pub fn trace_image_bytes(size: (u32, u32)) -> u64 {
    u64::from(size.0) * u64::from(size.1) * BYTES_PER_PIXEL
}

/// The largest side in pixels and the most bytes an image on `device` may have.
pub fn trace_image_limits(device: &wgpu::Device) -> (u32, u64) {
    (device.limits().max_texture_dimension_2d, MAX_IMAGE_BYTES)
}

/// Whether an image of `size` fits the device's texture size limit and the memory budget.
///
/// # Errors
///
/// [`Error::ImageTooLarge`] with what the image needs and what is allowed.
pub fn check_image_size(device: &wgpu::Device, size: (u32, u32)) -> Result<(), Error> {
    let (max_side, max_bytes) = trace_image_limits(device);
    let needed = trace_image_bytes(size);
    if size.0 > max_side || size.1 > max_side || needed > max_bytes {
        return Err(Error::ImageTooLarge {
            width: size.0,
            height: size.1,
            needed,
            allowed: max_bytes,
            max_side,
        });
    }
    Ok(())
}

/// How many rows of `padded` bytes one read-back staging buffer holds: a quarter of the device's buffer limit, at
/// most 64 MiB, at least one row, at most the image.
#[cfg_attr(
    target_arch = "wasm32",
    expect(dead_code, reason = "only the native read-back uses it")
)]
fn readback_band_rows(max_buffer_size: u64, padded: u32, height: u32) -> u32 {
    let limit = (max_buffer_size / 4).min(64 << 20).max(u64::from(padded));
    u32::try_from(limit / u64::from(padded))
        .unwrap_or(u32::MAX)
        .clamp(1, height.max(1))
}

impl PathTracer {
    /// Builds the pipelines; `materials` are the buffers shared with the raster pass and `target_format` the format
    /// of the view [`PathTracer::encode`] draws into. The compute pipeline starts out with only the Default material
    /// compiled; call [`PathTracer::set_materials`] (or let the [`ViewportRenderer`](crate::ViewportRenderer) do it).
    pub fn new(
        device: &wgpu::Device,
        materials: &MaterialBuffers,
        target_format: wgpu::TextureFormat,
        ray_tracing: RayTracing,
    ) -> Self {
        let engine = ray_tracing.resolve(device);
        let hardware = engine == TraceEngine::Hardware;
        let present_source = format!(
            "{}{}",
            include_str!("shaders/fullscreen.wgsl"),
            include_str!("shaders/present.wgsl")
        );
        let present_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("path tracer present shader"),
            source: wgpu::ShaderSource::Wgsl(present_source.into()),
        });

        let buffer_entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let storage_texture_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::StorageTexture {
                access: wgpu::StorageTextureAccess::WriteOnly,
                format: ACCUM_FORMAT,
                view_dimension: wgpu::TextureViewDimension::D2,
            },
            count: None,
        };
        let uniform = wgpu::BufferBindingType::Uniform;
        let storage = wgpu::BufferBindingType::Storage { read_only: true };
        let mut compute_entries = vec![
            buffer_entry(0, uniform),
            buffer_entry(1, uniform),
            buffer_entry(2, storage),
            buffer_entry(3, storage),
            buffer_entry(6, storage),
            buffer_entry(9, storage),
            buffer_entry(14, storage),
            buffer_entry(15, storage),
            buffer_entry(17, storage),
            wgpu::BindGroupLayoutEntry {
                binding: 18,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 16,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 4,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            storage_texture_entry(5),
            storage_texture_entry(7),
            storage_texture_entry(8),
            wgpu::BindGroupLayoutEntry {
                binding: 12,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 13,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format: ACCUM_FORMAT,
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                },
                count: None,
            },
        ];
        if hardware {
            compute_entries.push(wgpu::BindGroupLayoutEntry {
                binding: 10,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::AccelerationStructure { vertex_return: false },
                count: None,
            });
            compute_entries.push(buffer_entry(11, storage));
        }
        let compute_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("path tracer bind group layout"),
            entries: &compute_entries,
        });
        let compute_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("path tracer pipeline layout"),
            bind_group_layouts: &[Some(&compute_layout)],
            immediate_size: 0,
        });
        let compute_pipeline = create_compute_pipeline(
            device,
            &compute_pipeline_layout,
            &default_compiled().shader_source(),
            engine,
        );

        let present_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("path tracer present bind group layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let present_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("path tracer present pipeline layout"),
            bind_group_layouts: &[Some(&present_layout)],
            immediate_size: 0,
        });
        let present_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("path tracer present pipeline"),
            layout: Some(&present_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &present_module,
                entry_point: Some("vs_fullscreen"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &present_module,
                entry_point: Some("fs_present"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let uniform_buffer = |label, size: usize| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        Self {
            scene: TraceScene::new(device),
            rays: hardware.then(|| RayScene::new(device)),
            materials: materials.clone(),
            compute_layout,
            compute_pipeline_layout,
            compute_pipeline,
            present_layout,
            present_pipeline,
            bloom_pipelines: BloomPipelines::new(device),
            resolver: Resolver::new(device),
            resolved_for: None,
            params_buffer: uniform_buffer("path tracer params", size_of::<Params>()),
            ggx_albedo: wgpu::util::DeviceExt::create_buffer_init(
                device,
                &wgpu::util::BufferInitDescriptor {
                    label: Some("ggx albedo table"),
                    contents: bytemuck::cast_slice(&crate::ggx_lut::table()),
                    usage: wgpu::BufferUsages::STORAGE,
                },
            ),
            present_buffer: uniform_buffer("path tracer present params", size_of::<PresentParams>()),
            env_texture: environment_texture(device, None, None),
            env_cdf: environment_cdf(device, None),
            environment: None,
            env_generation: 0,
            accumulation: None,
            bound_generation: u64::MAX,
            key: None,
            current: 0,
            timer: None,
            last_trace_ms: None,
            tonemapper: Tonemapper::default(),
            white_balance_kelvin: NEUTRAL_KELVIN,
            bloom: 0.0,
            samples_done: 0,
            sweep_row: 0,
            budget: BandBudget::new(),
            changed: false,
            temporal: false,
            history_blend: 0.0,
            history_pending: false,
            previous_matrices: None,
            in_coarse_pass: false,
            coarse: None,
            last_traced: None,
            bounds: None,
            target_samples: 0,
            generation: 0,
        }
    }

    /// GPU milliseconds the last offline trace pass took; `None` without timestamp queries or before a render.
    #[must_use]
    pub fn last_trace_ms(&self) -> Option<f64> {
        self.last_trace_ms
    }

    /// Uploads every visible Model of `scene` and restarts accumulation. Kept apart from tracing so another backend can
    /// consume the same chunk data.
    pub fn upload_scene(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, scene: &rustium_core::Scene) {
        self.scene.upload(device, queue, scene);
        self.bounds = scene
            .world_volume(NodeId::ROOT)
            .map(|volume| (volume.min.as_vec3(), (volume.max + 1).as_vec3()));
        if let Some(rays) = &mut self.rays {
            rays.update(device, queue, &self.scene);
        }
        self.restart();
    }

    /// Lights the scene with `environment` and shows it as the background, or goes back to the sky preset with `None`.
    /// Restarts accumulation.
    pub fn set_environment(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, environment: Option<Environment>) {
        self.env_texture = environment_texture(device, Some(queue), environment.as_ref());
        self.env_cdf = environment_cdf(device, environment.as_ref());
        self.environment = environment;
        self.env_generation += 1;
        self.restart();
    }

    /// Whether an environment image is lighting the scene.
    #[must_use]
    pub fn has_environment(&self) -> bool {
        self.environment.is_some()
    }

    /// Turns the frame-time budget of [`PathTracer::encode`] on (the default) or off. On, a frame traces only as many
    /// rows as keep the interface responsive; off, every frame traces the whole picture, which tests and tools that
    /// count samples per frame rely on.
    pub fn set_time_budget(&mut self, timed: bool) {
        self.budget.timed = timed;
    }

    /// The traversal this tracer runs.
    pub fn engine(&self) -> TraceEngine {
        if self.rays.is_some() {
            TraceEngine::Hardware
        } else {
            TraceEngine::Software
        }
    }

    /// Counts every replacement of a buffer or acceleration structure the bind groups point at.
    fn scene_generation(&self) -> u64 {
        self.scene.generation() + self.rays.as_ref().map_or(0, RayScene::generation) + self.env_generation
    }

    /// The layout the compute pipeline is built against (for rebuilding it on a worker thread).
    pub(crate) fn compute_pipeline_layout(&self) -> &wgpu::PipelineLayout {
        &self.compute_pipeline_layout
    }

    /// Rebuilds the compute pipeline from a complete material module (see `MaterialCompiler::live_source`).
    pub(crate) fn set_material_source(&mut self, device: &wgpu::Device, material_source: &str) {
        self.compute_pipeline =
            create_compute_pipeline(device, &self.compute_pipeline_layout, material_source, self.engine());
    }

    /// Swaps in a compute pipeline built from newly compiled Materials and restarts accumulation.
    pub(crate) fn set_compute_pipeline(&mut self, pipeline: wgpu::ComputePipeline) {
        self.compute_pipeline = pipeline;
        self.restart();
    }

    /// Compiles `graphs`, uploads their constants and swaps in the new pipeline, waiting for the driver. The viewport
    /// does this in the background instead; this is for tools and tests that have no frame to protect.
    ///
    /// # Errors
    ///
    /// [`CompileError`] when the graphs do not compile to valid WGSL.
    // Native only: blocks on the GPU, which a browser cannot do on its main thread.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn set_materials(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        graphs: &[MaterialGraph],
    ) -> Result<(), CompileError> {
        let compiled = compile_materials(graphs)?;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let pipeline = create_compute_pipeline(
            device,
            &self.compute_pipeline_layout,
            &compiled.shader_source(),
            self.engine(),
        );
        if let Some(error) = pollster::block_on(scope.pop()) {
            return Err(CompileError::Shader(error.to_string()));
        }
        self.materials.write_params(queue, &compiled.params);
        self.set_compute_pipeline(pipeline);
        Ok(())
    }

    /// Throws away accumulated samples; call after the Palette changed.
    pub fn restart(&mut self) {
        self.samples_done = 0;
        self.sweep_row = 0;
        self.key = None;
        self.generation += 1;
    }

    /// How far accumulation has come.
    pub fn progress(&self) -> TraceProgress {
        let height = self
            .accumulation
            .as_ref()
            .map_or(1, |accumulation| accumulation.size.1.max(1));
        TraceProgress {
            samples: self.samples_done,
            target: self.target_samples,
            partial: self.sweep_row as f32 / height as f32,
            generation: self.generation,
        }
    }

    // HOT PATH: runs every frame while Render mode is open. Everything else in this file runs on change only.
    /// Traces a band of rows of the next sample (the whole picture when the GPU is fast enough, adapted to the frame
    /// time) and draws the resolved image into `target`.
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        frame: &TraceFrame,
    ) {
        let frame = self.prepare(device, frame);
        let height = frame.size.1;
        let passes = (frame.running || self.samples_done == 0) && self.samples_done < self.target_samples;
        let now = Instant::now();
        // What the resolve stage does this frame: nothing (the picture on screen stays), the coarse picture of a new
        // view, or the accumulated image (`fresh`: even if only samples changed).
        let mut coarse_now = false;
        let mut fresh = false;
        if passes {
            if self.changed {
                // The picture of the old view is stale.
                self.coarse = None;
            }
            if self.history_pending {
                self.copy_geometry_to_history(encoder);
                self.history_pending = false;
            }
            // The time since the last traced frame is what this GPU needs for a frame; a long gap was an idle
            // interface, not a slow GPU.
            let took = self
                .last_traced
                .map(|then| now.saturating_duration_since(then))
                .filter(|took| *took < Duration::from_secs(10));
            let rows = self.budget.next_rows(took, height);
            if self.samples_done == 0 && self.sweep_row == 0 && self.coarse.is_none() {
                self.coarse = self
                    .budget
                    .preview_block(height)
                    .map(|block| coarse_block(block, frame.style, resolve::pixel_block(height)));
                if let Some(block) = self.coarse {
                    // A new view that the GPU cannot trace within the frame budget: show the whole picture at low
                    // resolution now, never a mix of the new view in some rows and the old one in the rest.
                    let coarse = coarse_frame(&frame);
                    self.in_coarse_pass = true;
                    self.write_params(queue, &coarse, 1, 0..height, block);
                    self.in_coarse_pass = false;
                    self.encode_trace_pass(encoder, frame.size, 0..height);
                    self.last_traced = None;
                    coarse_now = true;
                }
            }
            if !coarse_now {
                let end = (self.sweep_row + rows).min(height);
                self.write_params(queue, &frame, 1, self.sweep_row..end, resolve::pixel_block(height));
                self.encode_trace_pass(encoder, frame.size, self.sweep_row..end);
                self.last_traced = Some(now);
                if end >= height {
                    // The sweep wrote the other texture of the pair; it now holds the complete sample.
                    self.current = 1 - self.current;
                    self.sweep_row = 0;
                    self.samples_done += 1;
                    self.coarse = None;
                    fresh = true;
                } else {
                    self.sweep_row = end;
                }
            }
        } else {
            self.last_traced = None;
            self.write_params(queue, &frame, 0, 0..height, resolve::pixel_block(height));
        }
        if coarse_now {
            // The coarse picture sits in the texture the sweep is about to fill; it is resolved now and not again.
            if let Some(block) = self.coarse {
                self.encode_resolve(queue, encoder, &coarse_frame(&frame), block, true, 1 - self.current);
            }
        } else if self.coarse.is_none() || !passes {
            // While the first sample of a new view is being swept there is no complete image to resolve; the coarse
            // picture stays on screen until the sweep completes.
            self.encode_resolve(
                queue,
                encoder,
                &frame,
                resolve::pixel_block(height),
                fresh,
                self.current,
            );
        }
        let Some(accumulation) = &self.accumulation else {
            return;
        };
        if frame.bloom > 0.0 && frame.pass == RenderPass::Beauty {
            accumulation.bloom.encode(&self.bloom_pipelines, encoder);
        }
        let mut pass = encoder
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("path tracer present pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            })
            .forget_lifetime();
        pass.set_pipeline(&self.present_pipeline);
        pass.set_bind_group(0, &accumulation.present_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Renders `frame` to completion without drawing anything, for saved images and video frames. Samples go in
    /// small batches; `progress` gets the samples done after each one and returns `false` to cancel. The accumulation
    /// is shared with [`PathTracer::encode`], so use a tracer of its own for this.
    ///
    /// # Errors
    ///
    /// [`Error::Readback`] when the image cannot be copied back from the GPU. A cancelled render is `Ok(None)`.
    // Native only: blocks on the GPU, which a browser cannot do on its main thread.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn render_to_image(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &TraceFrame,
        mut progress: impl FnMut(u32) -> bool,
    ) -> Result<Option<TraceImage>, Error> {
        /// Samples traced per submission: a few at a time keeps one GPU job short.
        const BATCH: u32 = 4;
        check_image_size(device, frame.size)?;
        if self.timer.is_none() {
            self.timer = Some(crate::gpu_timer::GpuTimer::new(device, queue));
        }
        let scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let prepared = self.prepare(device, frame);
        if pollster::block_on(scope.pop()).is_some() {
            self.accumulation = None;
            return Err(Error::OutOfMemory);
        }
        let frame = TraceFrame {
            running: true,
            ..prepared
        };
        self.samples_done = 0;
        while self.samples_done < self.target_samples {
            let count = BATCH.min(self.target_samples - self.samples_done);
            self.write_params(
                queue,
                &frame,
                count,
                0..frame.size.1,
                resolve::pixel_block(frame.size.1),
            );
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("path tracer offline encoder"),
            });
            self.encode_trace_pass(&mut encoder, frame.size, 0..frame.size.1);
            if let Some(timer) = self.timer.as_ref().and_then(Option::as_ref) {
                timer.resolve(&mut encoder);
            }
            self.current = 1 - self.current;
            self.samples_done += count;
            queue.submit(std::iter::once(encoder.finish()));
            if let Err(error) = device.poll(wgpu::PollType::wait_indefinitely()) {
                warn!(%error, "waiting for the GPU failed");
                return Err(Error::Readback);
            }
            if let Some(timer) = self.timer.as_ref().and_then(Option::as_ref) {
                self.last_trace_ms = timer.read_ms(device).first().copied();
            }
            if !progress(self.samples_done) {
                return Ok(None);
            }
        }
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("path tracer resolve encoder"),
        });
        self.encode_resolve(
            queue,
            &mut encoder,
            &frame,
            resolve::pixel_block(frame.size.1),
            true,
            self.current,
        );
        queue.submit(std::iter::once(encoder.finish()));
        self.read_image(device, queue).map(Some)
    }

    /// Reads another view pass (Albedo, Normal, ...) of the render [`PathTracer::render_to_image`] just finished, from
    /// the samples already accumulated: nothing is traced again.
    ///
    /// # Errors
    ///
    /// [`Error::Readback`] when the image cannot be copied back from the GPU.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn read_pass(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &TraceFrame,
        pass: RenderPass,
    ) -> Result<TraceImage, Error> {
        let frame = TraceFrame {
            pass,
            size: self
                .accumulation
                .as_ref()
                .map_or(frame.size, |accumulation| accumulation.size),
            ..*frame
        };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("path tracer pass encoder"),
        });
        self.encode_resolve(
            queue,
            &mut encoder,
            &frame,
            resolve::pixel_block(frame.size.1),
            true,
            self.current,
        );
        queue.submit(std::iter::once(encoder.finish()));
        self.read_image(device, queue)
    }

    /// Turns the history of a moved camera on or off. Only the interactive viewport wants it: saved images and
    /// turntable frames must not carry anything over from the view before.
    pub fn set_temporal_history(&mut self, on: bool) {
        self.temporal = on;
        if !on {
            self.history_blend = 0.0;
            self.history_pending = false;
        }
    }

    /// Copies the G-buffer geometry of the previous view aside, before the first sample of the new one overwrites it.
    fn copy_geometry_to_history(&self, encoder: &mut wgpu::CommandEncoder) {
        let Some(accumulation) = &self.accumulation else {
            return;
        };
        let size = wgpu::Extent3d {
            width: accumulation.size.0,
            height: accumulation.size.1,
            depth_or_array_layers: 1,
        };
        encoder.copy_texture_to_texture(
            accumulation.gbuffer.geometry.as_image_copy(),
            accumulation.gbuffer.previous_geometry.as_image_copy(),
            size,
        );
    }

    /// Sizes the accumulation to the frame, restarts it when anything that changes the picture changed and returns the
    /// frame with its size clamped to what the device can hold.
    fn prepare(&mut self, device: &wgpu::Device, frame: &TraceFrame) -> TraceFrame {
        let max_dimension = device.limits().max_texture_dimension_2d;
        let size = (
            frame.size.0.clamp(1, max_dimension),
            frame.size.1.clamp(1, max_dimension),
        );
        self.tonemapper = frame.tonemapper;
        self.white_balance_kelvin = frame.white_balance_kelvin;
        self.bloom = frame.bloom;
        let frame = TraceFrame { size, ..*frame };
        if self
            .accumulation
            .as_ref()
            .is_none_or(|accumulation| accumulation.size != size)
        {
            self.accumulation = Some(self.create_accumulation(device, size));
            self.bound_generation = self.scene_generation();
            self.resolved_for = None;
            self.restart();
        } else if self.bound_generation != self.scene_generation() {
            self.rebuild_groups(device);
        }
        let key = frame.key();
        self.changed = self.key != Some(key);
        if self.changed {
            // A camera that only moved keeps the picture it had as history, when that picture is complete.
            let moved_only = self.key.is_some_and(|old| {
                let mut same = key;
                same.inv_view_proj = old.inv_view_proj;
                same == old && old.projection == Projection::View
            });
            let had_picture = self.samples_done > 0 && self.sweep_row == 0;
            let old_inverse = self.key.map(|old| Mat4::from_cols_array_2d(&old.inv_view_proj));
            match old_inverse {
                Some(inverse) if self.temporal && moved_only && had_picture => {
                    self.history_blend = HISTORY_WEIGHT;
                    self.history_pending = true;
                    self.previous_matrices = Some((inverse.inverse(), inverse));
                }
                _ => {
                    self.history_blend = 0.0;
                    self.history_pending = false;
                }
            }
            self.key = Some(key);
            self.samples_done = 0;
            self.sweep_row = 0;
            self.generation += 1;
        }
        self.target_samples = frame.samples.max(1);
        frame
    }

    /// Uploads the uniforms of the trace pass (`count` samples) and of the present pass.
    fn write_params(
        &self,
        queue: &wgpu::Queue,
        frame: &TraceFrame,
        count: u32,
        rows: std::ops::Range<u32>,
        block: u32,
    ) {
        let size = frame.size;
        let region = frame.region.map_or([0, 0, size.0, size.1], |region| {
            [
                region[0].min(size.0),
                region[1].min(size.1),
                region[2].min(size.0),
                region[3].min(size.1),
            ]
        });
        let (zenith, horizon, sun_color, sun_radius) = frame.sky.look();
        let sun = sun_direction(frame.sun_turn_degrees, frame.sun_height_degrees);
        let lens = frame.lens.unwrap_or(ThinLens {
            eye: [0.0; 3],
            radius: 0.0,
            focus_distance: 1.0,
            blades: 0,
        });
        let depth = self.depth_range(&frame.inv_view_proj);
        let params = Params {
            inv_view_proj: frame.inv_view_proj,
            eye: [lens.eye[0], lens.eye[1], lens.eye[2], 0.0],
            sun_dir: [sun.x, sun.y, sun.z, sun_radius],
            sun_color: if self.environment.is_some() {
                [0.0; 4]
            } else {
                [sun_color[0], sun_color[1], sun_color[2], 0.0]
            },
            sky_zenith: [zenith[0], zenith[1], zenith[2], frame.env_intensity],
            sky_horizon: [
                horizon[0],
                horizon[1],
                horizon[2],
                frame.env_rotation_degrees.to_radians(),
            ],
            image: [size.0, size.1, self.samples_done, frame.bounces],
            region,
            options: [
                match frame.ground {
                    Ground::None => 0,
                    Ground::Studio => 1,
                    Ground::Shadow => 2,
                },
                u32::from(frame.transparent),
                count,
                self.scene.model_count(),
            ],
            ground: [0.45, 0.45, 0.44, 0.0],
            style: [
                frame.style.index(),
                block,
                u32::from(self.samples_done == 0),
                self.scene.emitter_count(),
            ],
            lens: [
                lens.radius,
                lens.focus_distance,
                // 0 pinhole, 1 round aperture, 3 and more the number of blades.
                frame
                    .lens
                    .filter(|lens| lens.radius > 0.0)
                    .map_or(0.0, |lens| if lens.blades >= 3 { lens.blades as f32 } else { 1.0 }),
                frame.projection.code(),
            ],
            band: [rows.start, rows.end, u32::from(self.environment.is_some()), 0],
            aov: [
                f32::from(u8::from(frame.pass == RenderPass::Steps)),
                depth.0,
                depth.1,
                STEPS_HEAT_FULL,
            ],
            history: [
                if self.in_coarse_pass { 0.0 } else { self.history_blend },
                0.0,
                0.0,
                0.0,
            ],
            prev_view_proj: self
                .previous_matrices
                .map_or([[0.0; 4]; 4], |(view, _)| view.to_cols_array_2d()),
            prev_inv_view_proj: self
                .previous_matrices
                .map_or([[0.0; 4]; 4], |(_, inverse)| inverse.to_cols_array_2d()),
        };
        queue.write_buffer(&self.params_buffer, 0, bytemuck::bytes_of(&params));
        let present = PresentParams {
            frame: frame.frame_rect,
            image: [
                size.0 as f32,
                size.1 as f32,
                frame.exposure,
                f32::from(u8::from(frame.transparent)),
            ],
            letterbox: [0.006, 0.007, 0.009, 1.0],
            options: [
                f32::from(u8::from(frame.pass != RenderPass::Beauty)),
                frame.tonemapper.code(),
                if frame.pass == RenderPass::Beauty {
                    frame.bloom.clamp(0.0, 1.0)
                } else {
                    0.0
                },
                0.0,
            ],
            balance: {
                let [r, g, b] = white_balance_gain(frame.white_balance_kelvin);
                [r, g, b, 0.0]
            },
        };
        queue.write_buffer(&self.present_buffer, 0, bytemuck::bytes_of(&present));
    }

    /// Nearest and farthest distance of the Models' bounding box along the view direction, measured like the depth pass
    /// does from the near-plane centre of the camera.
    fn depth_range(&self, inv_view_proj: &[[f32; 4]; 4]) -> (f32, f32) {
        let Some((min, max)) = self.bounds else {
            return (0.0, 1.0);
        };
        let inverse = Mat4::from_cols_array_2d(inv_view_proj);
        let origin = inverse.project_point3(Vec3::ZERO);
        let forward = (inverse.project_point3(Vec3::Z) - origin).normalize_or_zero();
        let depths = (0..8).map(|corner| {
            let point = Vec3::new(
                if corner & 1 == 0 { min.x } else { max.x },
                if corner & 2 == 0 { min.y } else { max.y },
                if corner & 4 == 0 { min.z } else { max.z },
            );
            (point - origin).dot(forward)
        });
        depths.fold((f32::MAX, f32::MIN), |(near, far), depth| {
            (near.min(depth), far.max(depth))
        })
    }

    /// Traces one sample per pixel for the rows in `rows`, reading the image in `current` and writing the other
    /// texture of the pair. Every row of the image has to be traced (or copied by the shader outside the region)
    /// before the pair is swapped, so a sweep in bands needs no copying; the caller swaps `current` when it is done.
    fn encode_trace_pass(&self, encoder: &mut wgpu::CommandEncoder, size: (u32, u32), rows: std::ops::Range<u32>) {
        let Some(accumulation) = &self.accumulation else {
            return;
        };
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("path tracer pass"),
            timestamp_writes: self
                .timer
                .as_ref()
                .and_then(Option::as_ref)
                .map(|timer| timer.writes(0)),
        });
        pass.set_pipeline(&self.compute_pipeline);
        pass.set_bind_group(0, &accumulation.compute_groups[self.current], &[]);
        let band_rows = u32::try_from(rows.len()).unwrap_or(size.1);
        pass.dispatch_workgroups(size.0.div_ceil(WORKGROUP), band_rows.div_ceil(WORKGROUP), 1);
    }

    /// Refreshes the resolved image from the accumulation texture `read` when `fresh` or when the style, pass or
    /// denoise setting changed.
    fn encode_resolve(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        frame: &TraceFrame,
        block: u32,
        fresh: bool,
        read: usize,
    ) {
        let key = ResolveKey {
            size: frame.size,
            style: frame.style,
            denoise: frame.denoise,
            pass: frame.pass,
            block,
        };
        if !fresh && self.resolved_for == Some(key) {
            return;
        }
        self.resolved_for = Some(key);
        self.resolver
            .encode(queue, encoder, read, &frame.resolve_input(self.samples_done, block));
    }

    /// Copies the resolved image (denoised and styled as the last frame asked) to the CPU, blocking until the GPU has
    /// finished.
    ///
    /// # Errors
    ///
    /// [`Error::Readback`] when nothing has been rendered yet or the GPU read fails.
    // Native only: blocks on the GPU, which a browser cannot do on its main thread.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn read_image(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Result<TraceImage, Error> {
        let accumulation = self.accumulation.as_ref().ok_or(Error::Readback)?;
        let resolved = self.resolver.resolved().ok_or(Error::Readback)?;
        if self.samples_done == 0 {
            return Err(Error::Readback);
        }
        let (width, height) = accumulation.size;
        let row_bytes = width * 16;
        let padded = row_bytes.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        // Read back in bands of rows: one staging buffer for the whole image would exceed `max_buffer_size` (and
        // fail validation) for large renders. A band stays within a quarter of the limit and 64 MiB.
        let band_rows = readback_band_rows(device.limits().max_buffer_size, padded, height);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("path tracer readback"),
            size: u64::from(padded) * u64::from(band_rows),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
        let mut first_row = 0;
        while first_row < height {
            let rows = band_rows.min(height - first_row);
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("path tracer readback encoder"),
            });
            let mut source = resolved.as_image_copy();
            source.origin.y = first_row;
            encoder.copy_texture_to_buffer(
                source,
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(padded),
                        rows_per_image: Some(rows),
                    },
                },
                wgpu::Extent3d {
                    width,
                    height: rows,
                    depth_or_array_layers: 1,
                },
            );
            queue.submit(std::iter::once(encoder.finish()));
            let (sender, receiver) = mpsc::channel();
            buffer.slice(..).map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
            if let Err(error) = device.poll(wgpu::PollType::wait_indefinitely()) {
                warn!(%error, "waiting for the readback failed");
                return Err(Error::Readback);
            }
            receiver
                .recv()
                .map_err(|_| Error::Readback)?
                .map_err(|_| Error::Readback)?;
            let mapped = buffer.slice(..).get_mapped_range().map_err(|_| Error::Readback)?;
            for row in mapped.chunks(padded as usize).take(rows as usize) {
                let texels: &[f32] = bytemuck::cast_slice(row.get(..row_bytes as usize).ok_or(Error::Readback)?);
                rgba.extend_from_slice(texels);
            }
            drop(mapped);
            buffer.unmap();
            first_row += rows;
        }
        Ok(TraceImage {
            width,
            height,
            samples: self.samples_done,
            rgba,
            display_ready: self.resolved_for.is_some_and(|key| key.pass != RenderPass::Beauty),
            tonemapper: self.tonemapper,
            white_balance_kelvin: self.white_balance_kelvin,
            bloom: self.bloom,
        })
    }

    fn create_accumulation(&mut self, device: &wgpu::Device, size: (u32, u32)) -> Accumulation {
        let texture = |label| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: ACCUM_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::STORAGE_BINDING
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        };
        let textures = [
            texture("path tracer accumulation A"),
            texture("path tracer accumulation B"),
        ];
        let gbuffer = GBuffer {
            geometry: texture("path tracer G-buffer geometry"),
            previous_geometry: texture("path tracer G-buffer previous geometry"),
            albedo: texture("path tracer G-buffer albedo"),
        };
        let pass_texture = |label| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 2,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: ACCUM_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
                view_formats: &[],
            })
        };
        let passes = [
            pass_texture("path tracer view passes A"),
            pass_texture("path tracer view passes B"),
        ];
        let resolved = self
            .resolver
            .bind(device, size, &textures, &gbuffer.geometry, &gbuffer.albedo, &passes);
        let compute_groups = self.compute_groups_for(device, &textures, &gbuffer, &passes);
        let bloom = BloomChain::new(device, &self.bloom_pipelines, size, &self.present_buffer, &resolved);
        let present_group = self.present_group(device, &resolved, bloom.result());
        Accumulation {
            size,
            textures,
            gbuffer,
            passes,
            compute_groups,
            present_group,
            bloom,
        }
    }

    fn rebuild_groups(&mut self, device: &wgpu::Device) {
        if let Some(accumulation) = self.accumulation.take() {
            let compute_groups = self.compute_groups_for(
                device,
                &accumulation.textures,
                &accumulation.gbuffer,
                &accumulation.passes,
            );
            self.accumulation = Some(Accumulation {
                compute_groups,
                ..accumulation
            });
        }
        self.bound_generation = self.scene_generation();
    }

    fn compute_groups_for(
        &self,
        device: &wgpu::Device,
        textures: &[wgpu::Texture; 2],
        gbuffer: &GBuffer,
        passes: &[wgpu::Texture; 2],
    ) -> [wgpu::BindGroup; 2] {
        let views = textures
            .each_ref()
            .map(|texture| texture.create_view(&wgpu::TextureViewDescriptor::default()));
        let pass_views = passes
            .each_ref()
            .map(|texture| texture.create_view(&wgpu::TextureViewDescriptor::default()));
        let geometry_view = gbuffer.geometry.create_view(&wgpu::TextureViewDescriptor::default());
        let albedo_view = gbuffer.albedo.create_view(&wgpu::TextureViewDescriptor::default());
        let previous_geometry_view = gbuffer
            .previous_geometry
            .create_view(&wgpu::TextureViewDescriptor::default());
        let env_view = self.env_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let compute = |read: usize| {
            let mut entries = vec![
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.params_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.materials.colors().as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.scene.pool().as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.scene.grids().as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: self.scene.models().as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: self.materials.params().as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 14,
                    resource: self.scene.emitters().as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 15,
                    resource: self.ggx_albedo.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 16,
                    resource: wgpu::BindingResource::TextureView(&env_view),
                },
                wgpu::BindGroupEntry {
                    binding: 18,
                    resource: wgpu::BindingResource::TextureView(&previous_geometry_view),
                },
                wgpu::BindGroupEntry {
                    binding: 17,
                    resource: self.env_cdf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&views[read]),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&views[1 - read]),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(&geometry_view),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(&albedo_view),
                },
                wgpu::BindGroupEntry {
                    binding: 12,
                    resource: wgpu::BindingResource::TextureView(&pass_views[read]),
                },
                wgpu::BindGroupEntry {
                    binding: 13,
                    resource: wgpu::BindingResource::TextureView(&pass_views[1 - read]),
                },
            ];
            if let Some(rays) = &self.rays {
                entries.push(wgpu::BindGroupEntry {
                    binding: 10,
                    resource: rays.tlas().as_binding(),
                });
                entries.push(wgpu::BindGroupEntry {
                    binding: 11,
                    resource: rays.chunk_boxes().as_entire_binding(),
                });
            }
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("path tracer bind group"),
                layout: &self.compute_layout,
                entries: &entries,
            })
        };
        [compute(0), compute(1)]
    }

    /// The bind group that shows the resolved image.
    fn present_group(
        &self,
        device: &wgpu::Device,
        resolved: &wgpu::TextureView,
        bloom: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("path tracer present bind group"),
            layout: &self.present_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.present_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(resolved),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(bloom),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(self.bloom_pipelines.sampler()),
                },
            ],
        })
    }
}

fn environment_texture(
    device: &wgpu::Device,
    queue: Option<&wgpu::Queue>,
    environment: Option<&Environment>,
) -> wgpu::Texture {
    let (width, height) = environment.map_or((1, 1), |env| (env.width(), env.height()));
    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("environment"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: ACCUM_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    // Without an image the texture stays as created: zero, which is black.
    if let (Some(queue), Some(environment)) = (queue, environment) {
        queue.write_texture(
            texture.as_image_copy(),
            bytemuck::cast_slice(environment.rgba()),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 16),
                rows_per_image: Some(height),
            },
            size,
        );
    }
    texture
}

fn environment_cdf(device: &wgpu::Device, environment: Option<&Environment>) -> wgpu::Buffer {
    let table = environment.map_or_else(|| vec![0.0; 4], Environment::cdf);
    wgpu::util::DeviceExt::create_buffer_init(
        device,
        &wgpu::util::BufferInitDescriptor {
            label: Some("environment tables"),
            contents: bytemuck::cast_slice(&table),
            usage: wgpu::BufferUsages::STORAGE,
        },
    )
}

/// The full WGSL of the path tracer: material module, the tracer, and the traversal of `engine`. The one place the
/// shader is composed, so the Material rebuild and the engine switch cannot disagree.
pub(crate) fn compute_shader_source(material_source: &str, engine: TraceEngine) -> String {
    let (prefix, traversal) = match engine {
        TraceEngine::Software => ("", include_str!("shaders/trace_dda.wgsl")),
        // `enable` directives must come before any declaration.
        TraceEngine::Hardware => ("enable wgpu_ray_query;\n", include_str!("shaders/trace_rq.wgsl")),
    };
    format!(
        "{prefix}{material_source}{}{}{traversal}",
        include_str!("shaders/pathtracer.wgsl"),
        include_str!("shaders/trace_style.wgsl")
    )
}

pub(crate) fn create_compute_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    material_source: &str,
    engine: TraceEngine,
) -> wgpu::ComputePipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("path tracer shader"),
        source: wgpu::ShaderSource::Wgsl(compute_shader_source(material_source, engine).into()),
    });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("path tracer pipeline"),
        layout: Some(layout),
        module: &module,
        entry_point: Some("main"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    })
}

/// Unit vector towards the sun for an azimuth (`turn`) and elevation (`height`) in degrees.
fn sun_direction(turn_degrees: f32, height_degrees: f32) -> Vec3 {
    let turn = turn_degrees.to_radians();
    let height = height_degrees.clamp(0.0, 90.0).to_radians();
    Vec3::new(height.cos() * turn.sin(), height.sin(), height.cos() * turn.cos())
}

#[cfg(test)]
mod tests {
    #[test]
    fn readback_bands_respect_the_buffer_limit() {
        // 6000 pixels of 16 bytes per row: far more rows than a 256 MiB limit allows in one buffer.
        let padded = 96_000;
        let rows = readback_band_rows(256 << 20, padded, 4000);
        assert!(u64::from(rows) * u64::from(padded) <= (256 << 20) / 4);
        assert!((1..4000).contains(&rows));
        assert_eq!(
            readback_band_rows(u64::MAX, 256, 10),
            10,
            "small images are read in one go"
        );
        assert_eq!(readback_band_rows(16, 256, 10), 1, "a row is the least");
    }

    use super::*;

    #[test]
    fn sun_height_zero_is_on_the_horizon_and_ninety_is_overhead() {
        assert!(sun_direction(135.0, 0.0).y.abs() < 1e-6);
        assert!((sun_direction(0.0, 90.0).y - 1.0).abs() < 1e-6);
        assert!((sun_direction(10.0, 42.0).length() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn the_band_shrinks_on_slow_frames_and_grows_on_fast_ones() {
        let mut budget = BandBudget::new();
        let first = budget.next_rows(None, 1080);
        assert_eq!(first, FIRST_BAND_ROWS);
        let slow = budget.next_rows(Some(Duration::from_millis(400)), 1080);
        assert!(slow < first, "a 400 ms frame halves the band: {slow}");
        let mut rows = slow;
        for _ in 0..20 {
            rows = budget.next_rows(Some(Duration::from_secs(2)), 1080);
        }
        assert_eq!(
            rows,
            BandBudget::minimum_rows(1080),
            "never below the floor, however slow the frames are"
        );
        assert!(rows >= WORKGROUP);
        for _ in 0..20 {
            rows = budget.next_rows(Some(Duration::from_millis(5)), 1080);
        }
        assert_eq!(rows, 1080, "a fast GPU traces the whole picture in one frame");
        let steady = budget.next_rows(Some(FRAME_BUDGET), 1080);
        assert_eq!(steady, 1080, "frames near the budget leave the band alone");
        assert_eq!(budget.next_rows(None, 40) % 8, 0, "bands are whole workgroup rows");
        budget.timed = false;
        assert_eq!(budget.next_rows(Some(Duration::from_secs(9)), 700), 700);
    }

    #[test]
    fn frames_that_are_slow_for_other_reasons_do_not_collapse_the_band() {
        let mut budget = BandBudget::new();
        let mut rows = 0;
        for _ in 0..40 {
            rows = budget.next_rows(Some(Duration::from_millis(300)), 1080);
        }
        assert!(
            1080_u32.div_ceil(rows) <= MAX_SWEEP_FRAMES,
            "a sweep takes at most {MAX_SWEEP_FRAMES} frames: {rows} rows"
        );
        assert_eq!(BandBudget::minimum_rows(16), WORKGROUP);
        assert_eq!(BandBudget::minimum_rows(4), 4);
        // Frames longer than a second still adapt the band.
        let mut budget = BandBudget::new();
        budget.rows = 2000;
        assert_eq!(budget.next_rows(Some(Duration::from_secs(5)), 4000), 1000);
    }

    #[test]
    fn the_preview_picture_gets_coarser_the_more_the_gpu_lacks() {
        let mut budget = BandBudget::new();
        budget.rows = 1080;
        assert_eq!(budget.preview_block(1080), None, "a fast GPU traces the whole picture");
        budget.rows = 540;
        assert_eq!(budget.preview_block(1080), Some(2));
        budget.rows = 128;
        assert_eq!(budget.preview_block(1080), Some(4));
        budget.rows = 8;
        assert_eq!(budget.preview_block(2160), Some(MAX_PREVIEW_BLOCK));
        budget.timed = false;
        assert_eq!(budget.preview_block(1080), None, "untimed frames trace everything");
    }

    #[test]
    fn the_coarse_block_keeps_to_the_pixel_styles_own_blocks() {
        assert_eq!(coarse_block(4, RenderStyle::Clay, 3), 4);
        assert_eq!(coarse_block(4, RenderStyle::Pixel, 3), 6);
        assert_eq!(coarse_block(2, RenderStyle::Pixel, 5), 5);
    }

    #[test]
    fn only_rendering_inputs_restart_accumulation() {
        let frame = TraceFrame {
            inv_view_proj: [[0.0; 4]; 4],
            size: (64, 64),
            samples: 128,
            bounces: 4,
            sun_turn_degrees: 135.0,
            sun_height_degrees: 42.0,
            sky: Sky::Clear,
            ground: Ground::Studio,
            transparent: false,
            region: None,
            running: true,
            frame_rect: [0.0; 4],
            exposure: 1.0,
            tonemapper: Tonemapper::default(),
            white_balance_kelvin: NEUTRAL_KELVIN,
            bloom: 0.0,
            env_intensity: 1.0,
            env_rotation_degrees: 0.0,
            projection: Projection::default(),
            style: RenderStyle::Traced,
            denoise: false,
            lens: None,
            pass: RenderPass::Beauty,
        };
        let paused = TraceFrame {
            running: false,
            samples: 512,
            exposure: 2.0,
            tonemapper: Tonemapper::default(),
            white_balance_kelvin: NEUTRAL_KELVIN,
            bloom: 0.0,
            env_intensity: 1.0,
            env_rotation_degrees: 0.0,
            projection: Projection::default(),
            frame_rect: [1.0, 2.0, 3.0, 4.0],
            ..frame
        };
        assert_eq!(frame.key(), paused.key());
        let panorama = TraceFrame {
            projection: Projection::Equirectangular,
            ..frame
        };
        assert_ne!(
            frame.key(),
            panorama.key(),
            "a panorama is another picture, so accumulation restarts"
        );
        let dimmer_sky = TraceFrame {
            env_intensity: 0.5,
            ..frame
        };
        assert_ne!(
            frame.key(),
            dimmer_sky.key(),
            "the environment's brightness restarts accumulation"
        );
        let brighter_sun = TraceFrame {
            sun_height_degrees: 50.0,
            ..frame
        };
        assert_ne!(frame.key(), brighter_sun.key());
        let denoised = TraceFrame { denoise: true, ..frame };
        assert_eq!(frame.key(), denoised.key(), "denoising only changes the resolve stage");
        let clay = TraceFrame {
            style: RenderStyle::Clay,
            ..frame
        };
        assert_ne!(frame.key(), clay.key());
        let albedo = TraceFrame {
            pass: RenderPass::Albedo,
            ..frame
        };
        assert_eq!(
            frame.key(),
            albedo.key(),
            "every view pass is accumulated beside the beauty image, so switching does not restart"
        );
    }
}

#[cfg(test)]
mod white_balance_tests {
    use super::*;

    #[test]
    fn neutral_kelvin_changes_nothing() {
        for gain in white_balance_gain(NEUTRAL_KELVIN) {
            assert!((gain - 1.0).abs() < 1e-4, "{gain}");
        }
    }

    #[test]
    fn warm_light_is_cooled_and_cool_light_warmed() {
        let warm = white_balance_gain(3200.0);
        assert!(warm[0] < 1.0 && warm[2] > 1.0, "{warm:?}");
        let cool = white_balance_gain(10000.0);
        assert!(cool[0] > 1.0 && cool[2] < 1.0, "{cool:?}");
    }
}

#[cfg(test)]
mod projection_tests {
    use super::*;

    fn length(v: [f32; 3]) -> f32 {
        (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
    }

    #[test]
    fn the_centre_looks_forward_and_the_edges_look_back() {
        for projection in [Projection::Equirectangular, Projection::Cylindrical] {
            let centre = panorama_direction(projection, 0.5, 0.5, 0.5);
            assert!(centre[2] > 0.99, "{projection:?}: {centre:?}");
            let edge = panorama_direction(projection, 0.0, 0.5, 0.5);
            assert!(edge[2] < -0.99, "{projection:?}: {edge:?}");
        }
    }

    #[test]
    fn equirectangular_poles_look_straight_up_and_down() {
        assert!(panorama_direction(Projection::Equirectangular, 0.3, 0.0, 0.5)[1] > 0.999);
        assert!(panorama_direction(Projection::Equirectangular, 0.3, 1.0, 0.5)[1] < -0.999);
    }

    #[test]
    fn the_cylinder_keeps_the_aspect_and_every_direction_is_a_unit_vector() {
        // A quarter of the width is a quarter turn; the same distance up is a quarter of the full turn's height.
        let side = panorama_direction(Projection::Cylindrical, 0.75, 0.5, 0.5);
        assert!(side[0] > 0.99);
        for (u, v) in [(0.1, 0.2), (0.9, 0.8), (0.5, 0.0), (0.0, 1.0)] {
            for projection in [Projection::Equirectangular, Projection::Cylindrical] {
                assert!((length(panorama_direction(projection, u, v, 0.56)) - 1.0).abs() < 1e-5);
            }
        }
        let up = panorama_direction(Projection::Cylindrical, 0.5, 0.25, 0.5);
        let expected = (std::f32::consts::TAU * 0.5 * 0.25).atan2(1.0);
        assert!((up[1].atan2(up[2]) - expected).abs() < 1e-5);
    }
}

#[cfg(test)]
mod aperture_tests {
    use super::*;

    #[test]
    fn polygon_samples_stay_inside_the_unit_circle_and_reach_the_corners() {
        for blades in [0, 3, 5, 6, 8] {
            let mut farthest = 0.0f32;
            for i in 0..64 {
                for j in 0..64 {
                    let [x, y] = aperture_sample(blades, i as f32 / 63.0, j as f32 / 64.0);
                    let r = x.hypot(y);
                    assert!(r <= 1.0 + 1e-4, "{blades} blades: {r}");
                    farthest = farthest.max(r);
                }
            }
            assert!(farthest > 0.98, "{blades} blades never reach the rim: {farthest}");
        }
    }

    #[test]
    fn a_triangle_leaves_the_circle_between_its_corners_empty() {
        // Halfway between two corners (60°) the edge is at cos(60°) = 0.5 of the radius.
        let [x, y] = aperture_sample(3, 1.0, 1.0 / 6.0);
        assert!(x.hypot(y) <= 0.5 + 1e-3, "{}", x.hypot(y));
    }
}
