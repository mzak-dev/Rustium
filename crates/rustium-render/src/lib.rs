//! wgpu renderer for the Rustium viewport.
//!
//! [`GpuContext`] owns the device and the window surface. [`ViewportRenderer`] draws the voxel Scene
//! (greedy-meshed chunks from `rustium-core`), the ground grid and overlay lines into an offscreen target with
//! optional MSAA, blurs it for glass panels and composites the result onto the surface, leaving room for the
//! interface to be drawn on top.
#![warn(clippy::panic, clippy::expect_used)]

mod bloom;
mod environment;
mod error;
mod frustum;
mod ggx_lut;
mod glass_pass;
mod gpu_context;
#[cfg_attr(
    target_arch = "wasm32",
    expect(dead_code, reason = "only the desktop times its offline trace")
)]
mod gpu_timer;
mod material_compiler;
mod material_pipelines;
mod materials;
#[cfg(not(target_arch = "wasm32"))]
mod offline;
#[cfg(all(feature = "oidn", not(target_arch = "wasm32")))]
mod oidn;
mod path_tracer;
mod ray_scene;
mod resolve;
mod taa;
mod trace_scene;
mod viewport_renderer;

pub use bloom::glow as bloom_glow;
pub use environment::Environment;
pub use error::Error;
pub use glass_pass::GlassRect;
pub use gpu_context::{
    AdapterChoice, GpuContext, GpuPreferences, GraphicsBackend, available_adapters, request_device,
    selectable_backends, startup_fallback,
};
pub use material_compiler::{CompileError, CompiledMaterials, PARAM_CAPACITY, compile_materials};
pub use material_pipelines::CompileStatus;
pub use materials::{GpuColor, GpuMaterialTable, MaterialBuffers};
#[cfg(not(target_arch = "wasm32"))]
pub use offline::OfflineRenderer;
#[cfg(all(feature = "oidn", not(target_arch = "wasm32")))]
pub use oidn::{Oidn, OidnError};
pub use path_tracer::{
    Ground, NEUTRAL_KELVIN, PathTracer, Projection, RayTracing, RenderPass, RenderStyle, Sky, ThinLens, Tonemapper,
    TraceEngine, TraceFrame, TraceImage, TraceProgress, aperture_sample, check_image_size, panorama_direction,
    trace_image_bytes, trace_image_limits, white_balance_gain,
};
pub use viewport_renderer::{CameraUniform, CubeInstance, LineVertex, ModelDraw, ViewportFrame, ViewportRenderer};
