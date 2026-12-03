//! A path tracer that renders finished images on a worker thread, apart from the one that draws the viewport.

use rustium_core::Scene;

use crate::error::Error;
#[cfg(all(feature = "oidn", not(target_arch = "wasm32")))]
use crate::path_tracer::RenderPass;
use crate::path_tracer::{PathTracer, TraceFrame, TraceImage};

/// Renders [`TraceFrame`]s to CPU images without touching the viewport's accumulation. Built by
/// `ViewportRenderer::offline_renderer` and then moved to a worker thread.
#[derive(Debug)]
pub struct OfflineRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    tracer: PathTracer,
    /// Open Image Denoise, when the feature is on and its library is installed; finished renders use it in place of
    /// the built-in denoiser.
    #[cfg(all(feature = "oidn", not(target_arch = "wasm32")))]
    oidn: Option<crate::Oidn>,
}

impl OfflineRenderer {
    pub(crate) fn new(device: wgpu::Device, queue: wgpu::Queue, tracer: PathTracer) -> Self {
        Self {
            device,
            queue,
            tracer,
            #[cfg(all(feature = "oidn", not(target_arch = "wasm32")))]
            oidn: crate::Oidn::load(),
        }
    }

    /// Uploads every visible Model of `scene`; call again after the Scene changed.
    pub fn upload_scene(&mut self, scene: &Scene) {
        self.tracer.upload_scene(&self.device, &self.queue, scene);
    }

    /// Renders `frame` to completion. `progress` gets the samples per pixel done so far and returns `false` to cancel,
    /// which makes the result `Ok(None)`.
    ///
    /// # Errors
    ///
    /// [`Error::Readback`] when the GPU fails to hand the image back.
    pub fn render(
        &mut self,
        frame: &TraceFrame,
        progress: impl FnMut(u32) -> bool,
    ) -> Result<Option<TraceImage>, Error> {
        #[cfg(all(feature = "oidn", not(target_arch = "wasm32")))]
        if frame.denoise
            && frame.pass == crate::RenderPass::Beauty
            && let Some(oidn) = &self.oidn
        {
            // The picture is traced raw and cleaned once, at the end, by the library.
            let raw = TraceFrame {
                denoise: false,
                ..*frame
            };
            let Some(image) = self.tracer.render_to_image(&self.device, &self.queue, &raw, progress)? else {
                return Ok(None);
            };
            // Albedo and normal of the first surface guide the library; they come from the same accumulated samples.
            let albedo = self
                .tracer
                .read_pass(&self.device, &self.queue, &raw, RenderPass::Albedo);
            let normal = self
                .tracer
                .read_pass(&self.device, &self.queue, &raw, RenderPass::Normal);
            let (albedo, normal) = match (albedo, normal) {
                (Ok(albedo), Ok(normal)) => (Some(albedo.rgba), Some(normal_vectors(&normal.rgba))),
                _ => (None, None),
            };
            return match oidn.denoise(&image, albedo.as_deref(), normal.as_deref()) {
                Ok(cleaned) => Ok(Some(cleaned)),
                Err(error) => {
                    tracing::warn!(%error, "Open Image Denoise failed; the render stays undenoised");
                    Ok(Some(image))
                }
            };
        }
        self.tracer.render_to_image(&self.device, &self.queue, frame, progress)
    }
}

/// The Normal pass stores `xyz * 0.5 + 0.5` as colours; the library wants the unit vectors.
#[cfg(all(feature = "oidn", not(target_arch = "wasm32")))]
fn normal_vectors(rgba: &[f32]) -> Vec<f32> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .flat_map(|pixel| [pixel[0] * 2.0 - 1.0, pixel[1] * 2.0 - 1.0, pixel[2] * 2.0 - 1.0, 1.0])
        .collect()
}

#[cfg(all(test, feature = "oidn"))]
#[expect(clippy::unwrap_used, reason = "test code")]
mod tests {
    use glam::{IVec3, Vec3};
    use rustium_core::{Brush, ColorId, Command, Face, HitTarget, Mirror, NodeId, RayHit, Scene, VoxelTool, apply};

    use super::*;
    use crate::gpu_context::GraphicsBackend;
    use crate::path_tracer::{Ground, RayTracing, RenderPass, RenderStyle, Sky};
    use crate::{MaterialBuffers, NEUTRAL_KELVIN};

    fn fill(scene: &mut Scene, min: IVec3, max: IVec3) {
        let model = scene.node(NodeId::ROOT).unwrap().children()[0];
        for y in min.y..=max.y {
            for z in min.z..=max.z {
                for x in min.x..=max.x {
                    let command = Command::ApplyBrush {
                        model,
                        tool: VoxelTool::Attach,
                        brush: Brush::default(),
                        hit: RayHit {
                            voxel: IVec3::new(x, y - 1, z),
                            face: Face::PosY,
                            target: HitTarget::Ground,
                        },
                        end: None,
                        color: ColorId::new(8).unwrap(),
                        mirror: Mirror::default(),
                    };
                    apply(scene, &command).unwrap();
                }
            }
        }
    }

    fn error(a: &TraceImage, b: &TraceImage) -> f32 {
        let sum: f32 = a
            .rgba
            .iter()
            .zip(&b.rgba)
            .map(|(x, y)| (x.min(8.0) - y.min(8.0)).powi(2))
            .sum();
        (sum / a.rgba.len() as f32).sqrt()
    }

    /// With the library installed, a render with denoising on is cleaner than the same render without it.
    #[test]
    fn a_finished_render_is_cleaned_by_open_image_denoise() {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
        descriptor.backends = GraphicsBackend::Automatic.backends();
        let instance = wgpu::Instance::new(descriptor);
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
            eprintln!("skipped: no GPU adapter");
            return;
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
        let mut scene = Scene::new();
        fill(&mut scene, IVec3::new(-8, 0, -8), IVec3::new(8, 0, 8));
        fill(&mut scene, IVec3::new(-3, 1, -2), IVec3::new(0, 3, 1));
        let buffers = MaterialBuffers::new(&device);
        buffers.write_colors(&queue, scene.palette(), scene.material_graphs());
        let mut tracer = PathTracer::new(
            &device,
            &buffers,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            RayTracing::Software,
        );
        tracer.set_time_budget(false);
        tracer.set_materials(&device, &queue, scene.material_graphs()).unwrap();
        let mut renderer = OfflineRenderer::new(device, queue, tracer);
        if renderer.oidn.is_none() {
            eprintln!("skipped: the Open Image Denoise library is not installed");
            return;
        }
        renderer.upload_scene(&scene);
        let view = glam::camera::rh::view::look_at_mat4(Vec3::new(10.0, 10.0, 14.0), Vec3::new(0.0, 1.0, 0.0), Vec3::Y);
        let projection = glam::camera::rh::proj::directx::perspective(45_f32.to_radians(), 1.0, 0.1, 500.0);
        let frame = |samples: u32, denoise: bool| TraceFrame {
            inv_view_proj: (projection * view).inverse().to_cols_array_2d(),
            size: (96, 96),
            samples,
            bounces: 4,
            sun_turn_degrees: 135.0,
            sun_height_degrees: 45.0,
            sky: Sky::Clear,
            ground: Ground::Studio,
            transparent: false,
            region: None,
            running: true,
            frame_rect: [0.0, 0.0, 96.0, 96.0],
            exposure: 0.5,
            tonemapper: crate::Tonemapper::default(),
            white_balance_kelvin: NEUTRAL_KELVIN,
            bloom: 0.0,
            env_intensity: 1.0,
            env_rotation_degrees: 0.0,
            projection: crate::Projection::View,
            style: RenderStyle::Traced,
            denoise,
            lens: None,
            pass: RenderPass::Beauty,
        };
        let reference = renderer.render(&frame(512, false), |_| true).unwrap().unwrap();
        let raw = renderer.render(&frame(4, false), |_| true).unwrap().unwrap();
        let cleaned = renderer.render(&frame(4, true), |_| true).unwrap().unwrap();
        let (raw_error, cleaned_error) = (error(&raw, &reference), error(&cleaned, &reference));
        eprintln!("offline 4 spp against 512 spp: raw {raw_error:.4}, with Open Image Denoise {cleaned_error:.4}");
        assert!(cleaned_error < raw_error * 0.7, "{cleaned_error} vs {raw_error}");
    }
}
