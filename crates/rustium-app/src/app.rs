#[cfg(target_arch = "wasm32")]
use std::cell::RefCell;
use std::path::PathBuf;
#[cfg(target_arch = "wasm32")]
use std::rc::Rc;
use std::sync::Arc;

use color_eyre::eyre::{Result, WrapErr, eyre};
use egui::ViewportId;
use fluent_bundle::FluentValue;
use glam::{IVec3, Vec3};
use rustium_core::{Borders, ChunkMesh, Volume, mesh_chunk};
use rustium_platform::{HitRegions, Platform};
use rustium_render::{
    AdapterChoice, CameraUniform, CubeInstance, GlassRect, GpuContext, GpuPreferences, LineVertex, ModelDraw,
    RayTracing, TraceFrame, ViewportFrame, ViewportRenderer,
};
#[cfg(not(target_arch = "wasm32"))]
use rustium_render::{available_adapters, startup_fallback};
#[cfg(not(target_arch = "wasm32"))]
use tracing::warn;
use tracing::{error, info};
use web_time::{Duration, Instant};
use winit::application::ApplicationHandler;
#[cfg(not(target_arch = "wasm32"))]
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::window::{Icon, Window, WindowId};

use crate::camera::OrbitCamera;
use crate::edit_anim::{self, Animator};
use crate::editor::Editor;
use crate::effects_preview::{self, Preview};
use crate::files::{self, Document, Io, Pending};
use crate::hud::{self, AppCommand, Hud, Mode, PreviewShape, Toast, UiState};
use crate::i18n::I18n;
use crate::mcp::McpHost;
use crate::mesh_worker::MeshWorker;
use crate::recent::{self, RecentFile};
#[cfg(not(target_arch = "wasm32"))]
use crate::render_job::{Destination, JobSpec, Output, OutputKind};
#[cfg(not(target_arch = "wasm32"))]
use crate::render_mode::Backdrop;
use crate::render_mode::ImageFormat;
use crate::render_output::SaveOutcome;
#[cfg(not(target_arch = "wasm32"))]
use crate::settings::Backend;
use crate::settings::{FrameLimit, RayTracingMode, Settings};
use crate::{render_job, settings_window, splash, theme};

mod documents;

use documents::PromptAnswer;

/// Time one frame spends meshing chunks; the rest waits for the next frame.
const MESH_BUDGET: Duration = Duration::from_millis(6);

/// Chunks meshed on the frame (the ones under the brush); a worker thread takes the rest.
const FRAME_CHUNKS: usize = 4;

#[cfg(not(target_arch = "wasm32"))]
fn start_mesher() -> Option<MeshWorker> {
    MeshWorker::start()
}

#[cfg(target_arch = "wasm32")]
fn start_mesher() -> Option<MeshWorker> {
    None
}

const LOGO_PNG: &[u8] = include_bytes!("../assets/logo.png");

/// Events other threads send to the event loop through its `EventLoopProxy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UserEvent {
    /// The MCP server queued requests for the UI thread.
    Automation,
    /// The IO thread finished a job.
    Io,
    /// The browser answered the request for a GPU (see [`App::gpu_slot`]).
    #[cfg(target_arch = "wasm32")]
    GpuReady,
}

/// The winit application: owns the settings and, once resumed, the running editor.
pub(crate) struct App {
    settings: Settings,
    proxy: EventLoopProxy<UserEvent>,
    running: Option<Running>,
    error: Option<color_eyre::Report>,
    /// A file named on the command line, opened at startup.
    #[cfg_attr(target_arch = "wasm32", expect(dead_code, reason = "a page has no command line"))]
    open_path: Option<PathBuf>,
    /// The canvas while the browser is still looking for a GPU.
    #[cfg(target_arch = "wasm32")]
    pending_window: Option<Arc<Window>>,
    /// Where the asynchronous GPU request leaves its result before it sends [`UserEvent::GpuReady`].
    #[cfg(target_arch = "wasm32")]
    gpu_slot: Rc<RefCell<Option<Result<GpuContext>>>>,
}

impl App {
    pub(crate) fn new(settings: Settings, proxy: EventLoopProxy<UserEvent>, open_path: Option<PathBuf>) -> Self {
        Self {
            settings,
            proxy,
            running: None,
            error: None,
            open_path,
            #[cfg(target_arch = "wasm32")]
            pending_window: None,
            #[cfg(target_arch = "wasm32")]
            gpu_slot: Rc::default(),
        }
    }

    /// The error that stopped the event loop, if any.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn into_result(self) -> Result<()> {
        self.error.map_or(Ok(()), Err)
    }

    /// Builds the editor around the GPU the browser handed out.
    #[cfg(target_arch = "wasm32")]
    fn start_with_gpu(&mut self, event_loop: &ActiveEventLoop) {
        let opened = self.gpu_slot.borrow_mut().take();
        let (Some(window), Some(opened)) = (self.pending_window.take(), opened) else {
            return;
        };
        let started = opened.and_then(|gpu| {
            let logo = decode_png(LOGO_PNG).wrap_err("cannot decode the logo")?;
            Ok(Running::assemble(
                window,
                gpu,
                &logo,
                None,
                &mut self.settings,
                &self.proxy,
                None,
            ))
        });
        match started {
            Ok(running) => {
                running.window.request_redraw();
                self.running = Some(running);
            }
            Err(report) => self.fail(event_loop, report),
        }
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, report: color_eyre::Report) {
        error!(error = ?report, "fatal error");
        #[cfg(target_arch = "wasm32")]
        crate::web::show_fatal_error(&format!("{report:#}"));
        self.error = Some(report);
        event_loop.exit();
    }
}

impl std::fmt::Debug for App {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("App")
            .field("running", &self.running.is_some())
            .finish_non_exhaustive()
    }
}

/// What a render job produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JobKind {
    /// One still of the live view at the output size.
    Image,
    Turntable,
    Queue,
}

/// Everything that exists while the window is open.
struct Running {
    window: Arc<Window>,
    gpu: GpuContext,
    viewport: ViewportRenderer,
    /// The Effects preview the last frame was drawn with (`None` outside Effects): a change drops the TAA history.
    drawn_preview: Option<PreviewShape>,
    egui_ctx: egui::Context,
    egui_state: egui_winit::State,
    egui_renderer: egui_wgpu::Renderer,
    logo: egui::TextureHandle,
    editor: Editor,
    camera: OrbitCamera,
    ui: UiState,
    i18n: I18n,
    mesh: ChunkMesh,
    /// Meshes the chunks that do not fit the frame; `None` where threads are not available.
    mesher: Option<MeshWorker>,
    /// Edit animations in the 3D view, timed on `clock`.
    animator: Animator,
    clock: Instant,
    preview: Preview,
    sample_counts: Vec<u32>,
    /// Every graphics device on the machine, for the Settings → Performance pickers.
    adapters: Vec<AdapterChoice>,
    /// The listing of `adapters` while it runs.
    adapters_job: Option<std::thread::JoinHandle<Vec<AdapterChoice>>>,
    /// Frames presented so far; the startup steps after the first one finish on the GPU.
    frames_drawn: u64,
    next_frame: Option<Instant>,
    /// Mode and Editor revision the path tracer's scene upload matches.
    last_mode: Mode,
    trace_revision: Option<u64>,
    mcp: McpHost,
    io: Io,
    doc: Document,
    /// The document and revision whose unsaved changes the user agreed to lose for the file being opened.
    accepted_loss: Option<(u64, u64)>,
    recent: Vec<RecentFile>,
    splash_was_open: bool,
    title: String,
    /// Win32 hit-testing for Snap Layouts; `None` off Windows.
    platform: Option<Platform>,
    /// The pointer position egui has was put there by [`Running::show_maximize_hover`].
    maximize_hover_injected: bool,
}

impl ApplicationHandler<UserEvent> for App {
    #[cfg(not(target_arch = "wasm32"))]
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.running.is_some() {
            return;
        }
        match Running::new(event_loop, &mut self.settings, &self.proxy, self.open_path.take()) {
            Ok(mut running) => {
                // The window stays hidden until it shows the start screen, so it never flashes white.
                if let Err(report) = running.redraw(&mut self.settings) {
                    return self.fail(event_loop, report);
                }
                running.window.set_visible(true);
                self.running = Some(running);
            }
            Err(report) => self.fail(event_loop, report),
        }
    }

    /// The browser hands out a GPU only asynchronously: the canvas is set up now, the editor once
    /// [`UserEvent::GpuReady`] arrives.
    #[cfg(target_arch = "wasm32")]
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.running.is_some() || self.pending_window.is_some() {
            return;
        }
        // Browsers show the page's favicon, not a window icon.
        let window = match create_window(event_loop, None) {
            Ok(window) => window,
            Err(report) => return self.fail(event_loop, report),
        };
        let size = window.inner_size();
        let target = Arc::clone(&window);
        let slot = Rc::clone(&self.gpu_slot);
        let proxy = self.proxy.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let opened = GpuContext::new(target, size.width, size.height, GpuPreferences::default())
                .await
                .wrap_err("cannot open the GPU (this browser may not support WebGPU)");
            *slot.borrow_mut() = Some(opened);
            let _ = proxy.send_event(UserEvent::GpuReady);
        });
        self.pending_window = Some(window);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _window_id: WindowId, event: WindowEvent) {
        let Some(running) = &mut self.running else {
            return;
        };
        let response = running.egui_state.on_window_event(&running.window, &event);
        match event {
            WindowEvent::CloseRequested => {
                if running.run_command(AppCommand::Quit, &mut self.settings) {
                    event_loop.exit();
                } else {
                    // The "unsaved changes" prompt has to appear.
                    running.window.request_redraw();
                }
            }
            WindowEvent::Resized(size) => {
                running.gpu.resize(size.width, size.height);
                running.window.request_redraw();
            }
            WindowEvent::RedrawRequested => match running.redraw(&mut self.settings) {
                Ok(true) => event_loop.exit(),
                Ok(false) => {}
                Err(report) => self.fail(event_loop, report),
            },
            _ => {}
        }
        if response.repaint
            && let Some(running) = &self.running
        {
            running.window.request_redraw();
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        #[cfg(target_arch = "wasm32")]
        if event == UserEvent::GpuReady {
            return self.start_with_gpu(event_loop);
        }
        let Some(running) = &mut self.running else {
            return;
        };
        match event {
            UserEvent::Automation => {
                running.mcp.drain(&mut running.editor);
                running.window.request_redraw();
            }
            UserEvent::Io => {
                if running.handle_io(&self.settings) {
                    event_loop.exit();
                }
                running.window.request_redraw();
            }
            #[cfg(target_arch = "wasm32")]
            UserEvent::GpuReady => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(running) = &mut self.running else {
            return;
        };
        running.autosave_tick(&self.settings);
        let wake = [running.next_frame, running.next_autosave(&self.settings)]
            .into_iter()
            .flatten()
            .min();
        match wake {
            Some(when) if when <= Instant::now() => {
                running.window.request_redraw();
                event_loop.set_control_flow(ControlFlow::Wait);
            }
            Some(when) => event_loop.set_control_flow(ControlFlow::WaitUntil(when)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

impl Running {
    #[cfg(not(target_arch = "wasm32"))]
    fn new(
        event_loop: &ActiveEventLoop,
        settings: &mut Settings,
        proxy: &EventLoopProxy<UserEvent>,
        open_path: Option<PathBuf>,
    ) -> Result<Self> {
        let logo = decode_png(LOGO_PNG).wrap_err("cannot decode the logo")?;
        let icon = Icon::from_rgba(logo.0.clone(), logo.1.0, logo.1.1).ok();
        // Listing takes most of a second, so it runs beside the startup and the start screen shows it as a step.
        let adapters_job = std::thread::spawn(list_adapters);
        let window = create_window(event_loop, icon)?;
        let (gpu, startup_notice) = open_gpu(&window, settings)?;
        let mut running = Self::assemble(window, gpu, &logo, startup_notice, settings, proxy, open_path);
        running.adapters_job = Some(adapters_job);
        Ok(running)
    }

    /// Builds the editor around an open window and GPU. `logo` is the decoded [`LOGO_PNG`]; `startup_notice` is
    /// shown as a toast.
    fn assemble(
        window: Arc<Window>,
        mut gpu: GpuContext,
        logo: &(Vec<u8>, (u32, u32)),
        startup_notice: Option<String>,
        settings: &mut Settings,
        proxy: &EventLoopProxy<UserEvent>,
        open_path: Option<PathBuf>,
    ) -> Self {
        let (logo_rgba, logo_size) = (&logo.0, logo.1);
        let platform = Platform::attach(&*window);
        // The window may have been resized while the GPU was being opened (in the browser the canvas gets its size
        // then), and that Resized event found no editor.
        let size = window.inner_size();
        gpu.resize(size.width, size.height);
        gpu.set_vsync(settings.vsync);
        let sample_counts = gpu.supported_sample_counts(wgpu::TextureFormat::Rgba8UnormSrgb);
        let samples = best_sample_count(&sample_counts, settings.msaa_samples);
        let mut viewport = ViewportRenderer::new(&gpu, samples);
        viewport.set_ray_tracing(&gpu, ray_tracing(settings.ray_tracing));
        info!(samples, "viewport ready");

        let egui_ctx = egui::Context::default();
        theme::install_fonts(&egui_ctx);
        theme::apply_style(&egui_ctx, settings);
        let egui_state = egui_winit::State::new(
            egui_ctx.clone(),
            ViewportId::ROOT,
            &window,
            Some(scale_factor(&window)),
            Some(winit::window::Theme::Dark),
            Some(gpu.device().limits().max_texture_dimension_2d as usize),
        );
        let egui_renderer = egui_wgpu::Renderer::new(
            gpu.device(),
            gpu.surface_format(),
            egui_wgpu::RendererOptions::default(),
        );
        let small_logo = downscale(logo_rgba, logo_size, 4);
        let logo_image = egui::ColorImage::from_rgba_unmultiplied(
            [(logo_size.0 / 4) as usize, (logo_size.1 / 4) as usize],
            &small_logo,
        );
        let logo = egui_ctx.load_texture("logo", logo_image, egui::TextureOptions::LINEAR);

        let editor = Editor::new(settings.default_voxel_size_cm / 100.0, settings.undo_steps as usize);
        let waker_proxy = proxy.clone();
        let mcp = McpHost::new(
            &settings.mcp,
            Arc::new(move || {
                // A closed event loop means the editor is exiting; the request will be refused anyway.
                let _ = waker_proxy.send_event(UserEvent::Automation);
            }),
        );
        let camera = OrbitCamera {
            field_of_view_degrees: settings.field_of_view_degrees,
            ..OrbitCamera::default()
        };
        let io_proxy = proxy.clone();
        let io = Io::new(Arc::new(move || {
            let _ = io_proxy.send_event(UserEvent::Io);
        }));
        let recent_files = recent::load();
        let mut ui = UiState::new(settings.show_start_screen && open_path.is_none());
        ui.recent = recent::check(recent_files.clone());
        ui.toast = startup_notice.map(|text| Toast::new(text, true));
        ui.prompt = startup_recovery(&recent_files).map(hud::Prompt::Recovery);
        if let Some(path) = open_path {
            io.submit(files::IoJob::Load { path });
        }
        let doc = Document::new(editor.revision);
        Self {
            window,
            gpu,
            viewport,
            drawn_preview: None,
            egui_ctx,
            egui_state,
            egui_renderer,
            logo,
            editor,
            camera,
            ui,
            i18n: I18n::new(settings.language),
            mesh: ChunkMesh::default(),
            mesher: start_mesher(),
            animator: Animator::default(),
            clock: Instant::now(),
            preview: Preview::default(),
            sample_counts,
            adapters: Vec::new(),
            adapters_job: None,
            frames_drawn: 0,
            next_frame: None,
            last_mode: Mode::Model,
            trace_revision: None,
            mcp,
            io,
            doc,
            accepted_loss: None,
            recent: recent_files,
            splash_was_open: false,
            title: String::new(),
            platform,
            maximize_hover_injected: false,
        }
    }

    /// Reports the title strip, the controls inside it and the maximize button to the platform layer.
    fn update_platform(&self, glass: &[hud::Glass], pixels_per_point: f32) {
        let Some(platform) = &self.platform else {
            return;
        };
        let to_pixels = |rect: egui::Rect| rustium_platform::Rect {
            left: rect.min.x * pixels_per_point,
            top: rect.min.y * pixels_per_point,
            right: rect.max.x * pixels_per_point,
            bottom: rect.max.y * pixels_per_point,
        };
        let size = self.window.inner_size();
        let strip = hud::MARGIN + hud::TITLE_HEIGHT + hud::TOP_BAR_HEIGHT;
        let regions = HitRegions {
            size: (size.width as f32, size.height as f32),
            resize_border: 6.0 * pixels_per_point,
            caption: Some(rustium_platform::Rect {
                left: 0.0,
                top: 0.0,
                right: size.width as f32,
                bottom: strip * pixels_per_point,
            }),
            controls: glass
                .iter()
                .map(|glass| glass.rect)
                .filter(|rect| rect.min.y < strip)
                .map(to_pixels)
                .collect(),
            maximize_button: self.ui.maximize_button.map(to_pixels),
        };
        platform.update(&regions);
    }

    /// On Windows the pointer over the maximize button produces non-client messages only, so egui never sees it:
    /// move its pointer onto the button (and away again) so the button highlights.
    fn show_maximize_hover(&mut self, raw_input: &mut egui::RawInput) {
        let hovered = self.platform.as_ref().is_some_and(Platform::maximize_hovered);
        match (hovered, self.ui.maximize_button) {
            (true, Some(button)) => {
                raw_input.events.push(egui::Event::PointerMoved(button.center()));
                self.maximize_hover_injected = true;
            }
            (false, _) if self.maximize_hover_injected => {
                raw_input.events.push(egui::Event::PointerGone);
                self.maximize_hover_injected = false;
            }
            _ => {}
        }
    }

    /// Runs the interface, applies its commands and draws one frame. Returns `true` to quit.
    fn redraw(&mut self, settings: &mut Settings) -> Result<bool> {
        self.update_title();
        self.refresh_recent_on_splash();
        if self.handle_io(settings) {
            return Ok(true);
        }
        // At a high interface scale a small window would crowd the islands, so the scale is capped to what fits.
        let size = self.window.inner_size();
        let zoom = theme::effective_zoom(
            settings.ui_scale_percent,
            (size.width, size.height),
            scale_factor(&self.window),
        );
        if (self.egui_ctx.zoom_factor() - zoom).abs() > 1e-3 {
            self.egui_ctx.set_zoom_factor(zoom);
        }
        self.advance_loading();
        let mut raw_input = self.egui_state.take_egui_input(&self.window);
        self.show_maximize_hover(&mut raw_input);
        let ctx = self.egui_ctx.clone();
        let maximized = self.window.is_maximized();
        let mut glass = Vec::new();
        let mut commands = Vec::new();
        let mut output = ctx.run_pass(raw_input, |ctx| {
            let mut hud = Hud {
                editor: &mut self.editor,
                camera: &mut self.camera,
                settings,
                ui: &mut self.ui,
                i18n: &self.i18n,
                logo: &self.logo,
                maximized,
                adapters: &self.adapters,
                trace_engine: self.viewport.trace_engine(),
                ray_query_supported: self.gpu.supports_ray_query(),
                sample_counts: &self.sample_counts,
                mcp_status: self.mcp.status(),
                material_status: self.viewport.material_status(),
                glass: Vec::new(),
                commands: Vec::new(),
            };
            hud::draw(ctx, &mut hud);
            splash::show(ctx, &mut hud);
            settings_window::show(ctx, &mut hud);
            glass = std::mem::take(&mut hud.glass);
            commands = std::mem::take(&mut hud.commands);
        });
        self.egui_state
            .handle_platform_output(&self.window, output.platform_output);

        for command in commands {
            if self.run_command(command, settings) {
                return Ok(true);
            }
        }
        self.animate_edits(settings);
        self.upload_dirty_chunks();
        self.sync_render();

        let repaint_delay = output
            .viewport_output
            .get(&ViewportId::ROOT)
            .map_or(Duration::MAX, |viewport| viewport.repaint_delay);
        let compiling = *self.viewport.material_status() == rustium_render::CompileStatus::Compiling
            || self.animator.is_moving()
            || self.editor.has_dirty()
            || self.mesher.as_ref().is_some_and(|worker| worker.pending() > 0)
            || self.ui.loading.is_some();
        let settling = self.ui.mode != Mode::Render && self.viewport.is_settling();
        let repaint_delay =
            if compiling || settling || (self.ui.mode == Mode::Render && self.ui.render.is_accumulating()) {
                Duration::ZERO
            } else if self.ui.render.job.is_some() {
                repaint_delay.min(Duration::from_millis(200))
            } else {
                repaint_delay
            };
        self.next_frame = Instant::now().checked_add(repaint_delay.max(frame_interval(settings)));

        let pixels_per_point = output.pixels_per_point;
        let paint_jobs = self
            .egui_ctx
            .tessellate(std::mem::take(&mut output.shapes), pixels_per_point);
        // Texture uploads must happen every pass, even when this frame is skipped.
        let mut textures = std::mem::take(&mut output.textures_delta);
        for (id, deltas) in textures.set.drain() {
            for delta in &deltas {
                self.egui_renderer
                    .update_texture(self.gpu.device(), self.gpu.queue(), id, delta);
            }
        }
        let freed: Vec<egui::TextureId> = textures.free.drain().collect();
        textures.clear();
        let Some(frame) = self.gpu.acquire_frame().wrap_err("cannot acquire a frame")? else {
            for id in &freed {
                self.egui_renderer.free_texture(id);
            }
            return Ok(false);
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let srgb_view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.gpu.surface_srgb_format()),
            ..Default::default()
        });
        let mut encoder = self
            .gpu
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame encoder"),
            });

        self.update_platform(&glass, pixels_per_point);

        let (lines, cubes) = if self.ui.mode == Mode::Effects {
            (Vec::new(), Vec::new())
        } else {
            (self.overlay_lines(settings), self.overlay_cubes(settings))
        };
        let glass_rects: Vec<GlassRect> = glass
            .iter()
            .filter(|glass| glass.radius >= 0.0)
            .map(|glass| GlassRect {
                min: (glass.rect.min.to_vec2() * pixels_per_point).into(),
                max: (glass.rect.max.to_vec2() * pixels_per_point).into(),
                radius: glass.radius * pixels_per_point,
            })
            .collect();
        // A background the user never changed follows the theme (AMOLED: true black).
        let background = if settings.background == Settings::default().background {
            let [r, g, b, _] = theme::viewport().to_srgba_unmultiplied();
            [r, g, b]
        } else {
            settings.background
        }
        .map(|channel| (f32::from(channel) / 255.0).powf(2.2));
        let effects_view = (self.ui.mode == Mode::Effects).then(|| self.effects_view(pixels_per_point));
        let preview = effects_view.is_some().then_some(self.ui.effects.preview);
        if preview != self.drawn_preview {
            // The preview camera squeezes the projection into its island; history from another view would ghost.
            self.viewport.reset_history();
            self.drawn_preview = preview;
        }
        let models = match &effects_view {
            Some(_) if self.ui.effects.preview != PreviewShape::Model => Preview::draws(),
            _ => self.model_draws(),
        };
        let frame_input = ViewportFrame {
            models: &models,
            camera: effects_view.unwrap_or_else(|| self.camera_uniform()),
            background,
            show_grid: settings.show_grid && self.ui.mode != Mode::Effects,
            lines: &lines,
            cubes: &cubes,
            glass: &glass_rects,
            blur: settings.translucent_panels,
            trace: self.trace_frame(pixels_per_point),
        };
        self.viewport.render(&self.gpu, &mut encoder, &srgb_view, &frame_input);
        if frame_input.trace.is_some() {
            self.ui
                .render
                .update_progress(self.viewport.trace_progress(), Instant::now());
        }

        let (width, height) = self.gpu.size();
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [width, height],
            pixels_per_point,
        };
        let user_buffers =
            self.egui_renderer
                .update_buffers(self.gpu.device(), self.gpu.queue(), &mut encoder, &paint_jobs, &screen);
        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("interface pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                })
                .forget_lifetime();
            self.egui_renderer.render(&mut pass, &paint_jobs, &screen);
        }
        self.gpu
            .queue()
            .submit(user_buffers.into_iter().chain(std::iter::once(encoder.finish())));
        self.gpu.queue().present(frame);
        self.frames_drawn += 1;
        for id in &freed {
            self.egui_renderer.free_texture(id);
        }
        Ok(false)
    }

    /// Applies one HUD command; returns `true` when the app should quit.
    fn run_command(&mut self, command: AppCommand, settings: &mut Settings) -> bool {
        match command {
            // A page is closed with its tab; leaving the event loop would only freeze it.
            AppCommand::Quit if !crate::DESKTOP => {}
            AppCommand::Quit => return self.request(Pending::Quit, settings),
            AppCommand::NewScene => return self.request(Pending::New, settings),
            AppCommand::Open(path) => return self.request(Pending::Open(path), settings),
            AppCommand::ImportVox => return self.request(Pending::ImportVox, settings),
            AppCommand::Save => self.save(None, false),
            AppCommand::SaveAs => self.save(None, true),
            AppCommand::ExportVox => self.export_vox(),
            AppCommand::ImportPalette => self.io.pick_import_palette(self.i18n.tr("dialog-import-palette")),
            AppCommand::ExportPalette => self.export_palette(),
            AppCommand::PromptSave | AppCommand::RecoveryRestore => {
                return self.answer_prompt(PromptAnswer::Primary, settings);
            }
            AppCommand::PromptDiscard | AppCommand::RecoveryDiscard => {
                return self.answer_prompt(PromptAnswer::Secondary, settings);
            }
            AppCommand::PromptCancel => return self.answer_prompt(PromptAnswer::Cancel, settings),
            AppCommand::Minimize => self.window.set_minimized(true),
            AppCommand::ToggleMaximize => self.window.set_maximized(!self.window.is_maximized()),
            AppCommand::DragWindow => {
                if let Err(error) = self.window.drag_window() {
                    tracing::warn!(%error, "cannot drag the window");
                }
            }
            AppCommand::DragResize(direction) => {
                if let Err(error) = self.window.drag_resize_window(direction) {
                    tracing::warn!(%error, "cannot resize the window");
                }
            }
            AppCommand::FrameModel => self.camera.frame(self.editor.scene.world_volume(self.editor.focus)),
            AppCommand::HistoryJump(target) => {
                while self.editor.history.done().count() > target && self.editor.history.can_undo() {
                    self.editor.undo();
                }
                while self.editor.history.done().count() < target && self.editor.history.can_redo() {
                    self.editor.redo();
                }
            }
            AppCommand::SettingsChanged => self.apply_settings(settings),
            AppCommand::SaveImage => {
                let kind = if self.ui.render.format == ImageFormat::Mp4 {
                    JobKind::Turntable
                } else {
                    JobKind::Image
                };
                self.start_job(kind);
            }
            AppCommand::QueueShots => self.start_job(JobKind::Queue),
            AppCommand::CancelJob => {
                if let Some(job) = &self.ui.render.job {
                    job.cancel();
                }
            }
            AppCommand::RestartRender => self.viewport.restart_trace(),
            #[cfg(not(target_arch = "wasm32"))]
            AppCommand::LoadEnvironment => self.load_environment(),
            // The browser has no file dialog for panoramas.
            #[cfg(target_arch = "wasm32")]
            AppCommand::LoadEnvironment => {}
            AppCommand::ClearEnvironment => {
                self.viewport.set_environment(&self.gpu, None);
                self.ui.render.environment_name = None;
            }
            #[cfg(not(target_arch = "wasm32"))]
            AppCommand::RunScript => self.run_script_file(),
            // Scripts are desktop only; the browser's menu has no entry for them.
            #[cfg(target_arch = "wasm32")]
            AppCommand::RunScript => {}
        }
        false
    }

    /// Asks for a panorama and lights the render with it.
    #[cfg(not(target_arch = "wasm32"))]
    fn load_environment(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter(self.i18n.tr("environment-filter"), &["hdr", "exr"])
            .pick_file()
        else {
            return;
        };
        match crate::environment_file::load(&path) {
            Ok(environment) => {
                self.viewport.set_environment(&self.gpu, Some(environment));
                self.ui.render.environment_name = path.file_name().map(|name| name.to_string_lossy().into_owned());
            }
            Err(error) => {
                warn!(path = %path.display(), %error, "cannot load the environment");
                let text = self
                    .i18n
                    .tr_args("environment-failed", &[("error", FluentValue::from(error.to_string()))]);
                self.ui.toast = Some(Toast::new(text, true));
            }
        }
    }

    fn apply_settings(&mut self, settings: &Settings) {
        theme::apply_style(&self.egui_ctx, settings);
        self.i18n.set_language(settings.language);
        self.gpu.set_vsync(settings.vsync);
        let samples = best_sample_count(&self.sample_counts, settings.msaa_samples);
        self.viewport.set_sample_count(&self.gpu, samples);
        if self
            .viewport
            .set_ray_tracing(&self.gpu, ray_tracing(settings.ray_tracing))
        {
            // The new tracer holds no Scene yet.
            self.trace_revision = None;
        }
        self.camera.field_of_view_degrees = settings.field_of_view_degrees;
        self.editor.history.set_limit(settings.undo_steps as usize);
        self.mcp.apply(&settings.mcp);
        settings.save();
    }

    /// Main menu → Run script: pick a `.luau` file, run it on the Focus Model as one History step and report.
    #[cfg(not(target_arch = "wasm32"))]
    fn run_script_file(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title(self.i18n.tr("menu-run-script"))
            .add_filter("Luau", &["luau", "lua"])
            .pick_file()
        else {
            return;
        };
        let result = std::fs::read_to_string(&path)
            .map_err(|error| error.to_string())
            .and_then(|source| {
                let model = self.editor.focus;
                self.editor
                    .run_script(model, &source, &rustium_script::Limits::default())
                    .map_err(|error| error.to_string())
            });
        let toast = match result {
            Ok(run) => {
                info!(path = %path.display(), changed = run.changed, "script finished");
                let mut text = self
                    .i18n
                    .tr(if run.changed { "script-done" } else { "script-no-change" });
                for line in run.log.iter().take(6) {
                    text.push('\n');
                    text.push_str(line);
                }
                Toast::new(text, false)
            }
            Err(error) => {
                warn!(path = %path.display(), %error, "script failed");
                let text = self
                    .i18n
                    .tr_args("script-failed", &[("error", FluentValue::from(error))]);
                Toast::new(text, true)
            }
        };
        self.ui.toast = Some(toast);
    }

    /// Moves the start screen's progress on as the startup work finishes: the GPU is open already, the Materials
    /// compile after the first frame, and the device list comes from its own thread. Once all is done the start
    /// screen unlocks, or closes when the user did not ask for it.
    fn advance_loading(&mut self) {
        let Some(loading) = self.ui.loading else {
            return;
        };
        if self
            .adapters_job
            .as_ref()
            .is_some_and(std::thread::JoinHandle::is_finished)
            && let Some(job) = self.adapters_job.take()
        {
            self.adapters = job.join().unwrap_or_default();
        }
        let compiling = *self.viewport.material_status() == rustium_render::CompileStatus::Compiling;
        let done = [
            true,
            self.frames_drawn > 0 && !compiling,
            self.adapters_job.is_none(),
            true,
        ];
        let finished = done.iter().filter(|step| **step).count();
        let step = done.iter().position(|step| !step).unwrap_or(done.len());
        if step == done.len() {
            self.ui.loading = None;
            if !loading.keep_open {
                self.ui.splash_open = false;
            }
            return;
        }
        self.ui.loading = Some(crate::splash::Loading {
            step,
            done: finished as f32 / done.len() as f32,
            ..loading
        });
    }

    /// Feeds the Editor's changes to the edit animations and remeshes chunks whose animated cells settled.
    fn animate_edits(&mut self, settings: &Settings) {
        let now = self.clock.elapsed().as_secs_f64();
        let animation = edit_anim::effective(settings.motion, settings.edit_animation);
        let palette = self.editor.scene.palette().clone();
        let color = |id| {
            palette.get(id).map_or([1.0; 3], |color| {
                color.color.map(|channel| (f32::from(channel) / 255.0).powf(2.2))
            })
        };
        for event in self.editor.take_events() {
            self.animator.handle(event, animation, now, color);
        }
        self.animator.tick(now);
        let remesh = self.animator.take_remesh();
        if !remesh.is_empty() {
            self.editor.mark_dirty(
                remesh
                    .into_iter()
                    .map(|(shape, coord)| (shape, coord, Borders::NONE))
                    .collect(),
            );
        }
    }

    fn upload_dirty_chunks(&mut self) {
        let placements = self.editor.scene.placements();
        let (reset, chunks) = self.editor.take_dirty(&placements);
        if reset {
            self.viewport.clear_chunks();
            self.preview.invalidate();
            if let Some(worker) = &mut self.mesher {
                worker.reset();
            }
        }
        // Meshes the worker finished since the last frame.
        if let Some(worker) = &mut self.mesher {
            for done in worker.take() {
                self.viewport
                    .upload_chunk(&self.gpu, done.shape_id, done.coord, &done.mesh);
            }
        }
        let mut chunks = chunks;
        self.editor.prioritise(&mut chunks);
        let started = Instant::now();
        let mut chunks = chunks.into_iter();
        let mut meshed = 0_usize;
        while let Some((shape_id, coord)) = chunks.next() {
            let on_frame = self.mesher.is_none() || meshed < FRAME_CHUNKS;
            // Without a worker (the web) the chunks that do not fit the budget wait for the next frame.
            if self.mesher.is_none() && meshed > 0 && started.elapsed() > MESH_BUDGET {
                self.editor
                    .requeue(std::iter::once((shape_id, coord)).chain(&mut chunks));
                break;
            }
            meshed += 1;
            let Some(shape) = self.editor.scene.shape(shape_id) else {
                continue;
            };
            // Cells in the middle of an edit animation are drawn by the animator instead.
            let hidden = if self.animator.hides_any(shape_id) {
                self.animator.hidden(shape_id, coord)
            } else {
                Vec::new()
            };
            let visible;
            let shape = if hidden.is_empty() {
                shape
            } else {
                visible = shape.with_hidden(hidden);
                &visible
            };
            match &mut self.mesher {
                Some(worker) if !on_frame => {
                    worker.submit(shape_id, coord, shape.clone(), self.editor.transparency());
                }
                worker => {
                    // The chunks under the brush are meshed here, so an edit shows in the same frame.
                    if let Some(worker) = worker {
                        worker.supersede(shape_id, coord);
                    }
                    mesh_chunk(shape, coord, self.editor.transparency(), &mut self.mesh);
                    self.viewport.upload_chunk(&self.gpu, shape_id, coord, &self.mesh);
                }
            }
        }
    }

    /// Keeps the GPU copies the renderers read in step with the Editor and the mode.
    fn sync_render(&mut self) {
        // A Cube or Ball preview points one Palette Color at the edited Material in the GPU copy only.
        let wanted = (self.ui.mode == Mode::Effects && self.ui.effects.preview != PreviewShape::Model)
            .then_some(self.ui.effects.graph);
        let mut dirty = self.editor.take_palette_dirty();
        if wanted != self.preview.applied_graph {
            self.preview.applied_graph = wanted;
            dirty = true;
        }
        if dirty {
            let scratch = wanted.map(|graph| Preview::scene_with_material(&self.editor.scene, graph));
            let scene = scratch.as_ref().unwrap_or(&self.editor.scene);
            self.viewport
                .set_materials(&self.gpu, scene.palette(), self.editor.scene.material_graphs());
        }
        if wanted.is_some() {
            let shape = self.ui.effects.preview;
            // Uploading marks the image as edited (and restarts temporal accumulation), so only do it on a change.
            if let Some((id, meshes)) = self.preview.take_upload(shape, &self.editor.scene) {
                for (coord, mesh) in meshes {
                    self.viewport.upload_chunk(&self.gpu, id, *coord, mesh);
                }
            }
        } else {
            self.preview.invalidate();
        }
        self.viewport.poll_materials(&self.gpu);
        let mode = self.ui.mode;
        if mode == Mode::Render {
            self.ui.render.image_limits = rustium_render::trace_image_limits(self.gpu.device());
            if self.last_mode != Mode::Render || self.trace_revision != Some(self.editor.revision) {
                self.viewport.upload_trace_scene(&self.gpu, &self.editor.scene);
                self.trace_revision = Some(self.editor.revision);
            }
            self.poll_job();
        }
        self.last_mode = mode;
    }

    /// The path tracer's input for this frame, or `None` outside Render mode.
    fn trace_frame(&self, pixels_per_point: f32) -> Option<TraceFrame> {
        if self.ui.mode == Mode::Render {
            self.ui
                .render
                .trace_frame(&self.camera, pixels_per_point, self.editor.scene.voxel_size())
        } else {
            None
        }
    }

    /// The browser cannot run render jobs (they need threads and files): says so under the Output tab.
    #[cfg(target_arch = "wasm32")]
    fn start_job(&mut self, _kind: JobKind) {
        self.ui.render.message = Some(self.i18n.tr("web-desktop-only"));
    }

    /// Starts a still, turntable or queue job on a worker thread, unless one is already running. Everything saved is
    /// rendered at the full output size by an offline renderer; the interactive preview is only a preview.
    #[cfg(not(target_arch = "wasm32"))]
    fn start_job(&mut self, kind: JobKind) {
        if self.ui.render.job.is_some() {
            return;
        }
        let render = &self.ui.render;
        let voxel_size = self.editor.scene.voxel_size();
        let still_format = match render.format {
            ImageFormat::Exr => ImageFormat::Exr,
            ImageFormat::Png16 => ImageFormat::Png16,
            ImageFormat::Png | ImageFormat::Mp4 => ImageFormat::Png,
        };
        let outputs = match kind {
            JobKind::Image => vec![Output {
                name: "render".to_owned(),
                kind: OutputKind::Still(still_format),
                frames: vec![render.frame_for(&self.camera, render.lens_mm, render.size, voxel_size)],
            }],
            JobKind::Turntable => vec![Output {
                name: "turntable".to_owned(),
                kind: OutputKind::Video,
                frames: render.turntable_frames(&self.camera, render.lens_mm, render.size, voxel_size),
            }],
            JobKind::Queue => render
                .queued_shots(&self.camera)
                .iter()
                .enumerate()
                .map(|(index, shot)| {
                    let name = format!("shot-{}", index + 1);
                    if render.format == ImageFormat::Mp4 {
                        let frames = render.turntable_frames(&shot.camera, shot.lens_mm, shot.size, voxel_size);
                        Output {
                            name,
                            kind: OutputKind::Video,
                            frames,
                        }
                    } else {
                        let frame = render.frame_for(&shot.camera, shot.lens_mm, shot.size, voxel_size);
                        Output {
                            name,
                            kind: OutputKind::Still(still_format),
                            frames: vec![frame],
                        }
                    }
                })
                .collect(),
        };
        if let Some(message) = self.image_too_large(&outputs) {
            // Shown under the Output tab only: a toast would cover the frame's size label.
            self.ui.render.message = Some(message);
            return;
        }
        let spec = JobSpec {
            outputs,
            destination: match kind {
                JobKind::Image | JobKind::Turntable => Destination::File,
                JobKind::Queue => Destination::Folder,
            },
            exposure: render.exposure(),
            transparent: render.backdrop == Backdrop::Transparent,
        };
        let renderer = self.viewport.offline_renderer(&self.gpu);
        let scene = self.editor.scene.clone();
        self.ui.render.message = None;
        self.ui.render.failure_key = match kind {
            JobKind::Image => "save-failed",
            JobKind::Turntable => "video-failed",
            JobKind::Queue => "queue-failed",
        };
        self.ui.render.job = Some(render_job::spawn(spec, renderer, scene));
    }

    /// The translated reason when an image of `outputs` does not fit the GPU, or `None` when they all do.
    #[cfg(not(target_arch = "wasm32"))]
    fn image_too_large(&self, outputs: &[Output]) -> Option<String> {
        outputs.iter().flat_map(|output| &output.frames).find_map(|frame| {
            match rustium_render::check_image_size(self.gpu.device(), frame.size) {
                Ok(()) => None,
                Err(rustium_render::Error::ImageTooLarge {
                    width,
                    height,
                    needed,
                    allowed,
                    max_side,
                }) => Some(self.i18n.tr_args(
                    "image-too-large",
                    &[
                        ("width", FluentValue::from(width)),
                        ("height", FluentValue::from(height)),
                        (
                            "needed",
                            FluentValue::from(format!("{:.1}", needed as f64 / f64::from(1u32 << 30))),
                        ),
                        (
                            "allowed",
                            FluentValue::from(format!("{:.1}", allowed as f64 / f64::from(1u32 << 30))),
                        ),
                        ("side", FluentValue::from(max_side)),
                    ],
                )),
                Err(error) => Some(error.to_string()),
            }
        })
    }

    /// Picks up the result of the running render job.
    fn poll_job(&mut self) {
        let Some(outcome) = self.ui.render.job.as_ref().and_then(render_job::JobHandle::poll) else {
            return;
        };
        self.ui.render.job = None;
        self.report(outcome);
    }

    /// Shows the result of a save or job under the Output tab, and as a toast for the cases that need attention.
    fn report(&mut self, outcome: SaveOutcome) {
        let (message, warning) = match outcome {
            SaveOutcome::Saved(path) => (
                Some(
                    self.i18n
                        .tr_args("save-done", &[("path", FluentValue::from(path.display().to_string()))]),
                ),
                false,
            ),
            SaveOutcome::Batch { folder, count } => (
                Some(self.i18n.tr_args(
                    "queue-done",
                    &[
                        ("count", FluentValue::from(count)),
                        ("path", FluentValue::from(folder.display().to_string())),
                    ],
                )),
                false,
            ),
            SaveOutcome::Sequence(directory) => (
                Some(self.i18n.tr_args(
                    "video-no-ffmpeg",
                    &[("path", FluentValue::from(directory.display().to_string()))],
                )),
                true,
            ),
            SaveOutcome::Cancelled => (None, false),
            SaveOutcome::Failed(reason) => (
                Some(
                    self.i18n
                        .tr_args(self.ui.render.failure_key, &[("reason", FluentValue::from(reason))]),
                ),
                true,
            ),
        };
        if warning && let Some(text) = &message {
            self.ui.toast = Some(Toast::new(text.clone(), true));
        }
        self.ui.render.message = message;
    }

    /// The Models to draw; everything outside the Focus is dimmed.
    fn model_draws(&self) -> Vec<ModelDraw> {
        let scene = &self.editor.scene;
        let focus = self.editor.focus;
        scene
            .placements()
            .into_iter()
            .map(|placement| ModelDraw {
                dim: if scene.is_ancestor_or_self(focus, placement.node) {
                    0.0
                } else {
                    1.0
                },
                placement,
            })
            .collect()
    }

    /// Camera of the Effects preview: the Scene or the Cube and Ball squeezed into the preview rectangle.
    fn effects_view(&self, pixels_per_point: f32) -> CameraUniform {
        let (width, height) = self.gpu.size();
        let screen = egui::vec2(width as f32 / pixels_per_point, height as f32 / pixels_per_point);
        let rect = hud::preview_view_rect(egui::Rect::from_min_size(egui::Pos2::ZERO, screen));
        let camera = effects_preview::camera_for(self.ui.effects.preview, &self.editor.scene);
        effects_preview::uniform(&camera, rect, screen)
    }

    fn camera_uniform(&self) -> CameraUniform {
        let (width, height) = self.gpu.size();
        let aspect = width as f32 / height.max(1) as f32;
        let eye = self.camera.eye();
        let major = (1.0 / self.editor.scene.voxel_size()).round().max(1.0);
        let extent = (self.camera.distance * 4.0).max(64.0);
        let centre = (self.camera.target / major).round() * major;
        CameraUniform {
            view_proj: self.camera.view_proj(aspect).to_cols_array_2d(),
            eye: eye.extend(1.0).to_array(),
            sun: Vec3::new(0.45, 0.8, 0.35).normalize().extend(0.0).to_array(),
            grid: [major, extent, centre.x, centre.z],
        }
    }

    /// Boxes drawn with the Models: the edit animations, the cells the Tool would change and the face it acts on.
    fn overlay_cubes(&self, settings: &Settings) -> Vec<CubeInstance> {
        let linear = |rgb: [u8; 3]| rgb.map(|channel| (f32::from(channel) / 255.0).powf(2.2));
        let accent = linear(settings.accent.rgb());
        let now = self.clock.elapsed().as_secs_f64();
        let mut cubes = self.animator.cubes(now, &self.editor.scene.placements());
        if let Some(cells) = self.editor.preview_cells() {
            let look = edit_anim::Look {
                alpha: 0.22,
                outline: 0.5,
                overlay: true,
                ..edit_anim::Look::FULL
            };
            cubes.extend(
                cells
                    .into_iter()
                    .map(|cell| edit_anim::cube(cell, &look, accent, |point| point, |vector| vector)),
            );
        }
        if let Some((cell, face)) = self.editor.hover_face() {
            // A thin slab on the face, a little off it so it does not fight the voxel's own face.
            let normal = face.normal().as_vec3();
            let look = edit_anim::Look {
                scale: Vec3::ONE - normal.abs() * 0.98,
                offset: normal * 0.5,
                alpha: 0.45,
                ..edit_anim::Look::FULL
            };
            cubes.push(edit_anim::cube(cell, &look, accent, |point| point, |vector| vector));
        }
        cubes
    }

    fn overlay_lines(&self, settings: &Settings) -> Vec<LineVertex> {
        let editor = &self.editor;
        let mut lines = Vec::new();
        let linear = |rgb: [u8; 3]| rgb.map(|channel| (f32::from(channel) / 255.0).powf(2.2));
        let [r, g, b] = linear(settings.accent.rgb());
        if settings.show_volume_bounds
            && let Some(volume) = editor.scene.world_volume(editor.focus)
        {
            push_box(&mut lines, volume, 0.0, [1.0, 1.0, 1.0, 0.22]);
        }
        for volume in editor.selection_boxes() {
            push_box(&mut lines, volume, 0.02, [1.0, 1.0, 1.0, 0.9]);
        }
        for quad in editor.mirror_planes() {
            for index in 0..4 {
                for point in [quad[index], quad[(index + 1) % 4]] {
                    lines.push(LineVertex {
                        position: point.to_array(),
                        color: [r, g, b, 0.55],
                    });
                }
            }
        }
        if let Some((start, end, _)) = editor.distance() {
            let centre = |cell: IVec3| cell.as_vec3() + Vec3::splat(0.5);
            push_box(&mut lines, Volume::point(start), 0.02, [r, g, b, 1.0]);
            push_box(&mut lines, Volume::point(end), 0.02, [r, g, b, 1.0]);
            for point in [centre(start), centre(end)] {
                lines.push(LineVertex {
                    position: point.to_array(),
                    color: [r, g, b, 1.0],
                });
            }
        }
        if let Some(bounds) = editor.hover_bounds() {
            push_box(&mut lines, bounds, 0.01, [r, g, b, 1.0]);
        }
        lines
    }
}

/// A recovery copy left by a session that did not end cleanly: the unsaved Scene's, else the newest file's.
fn startup_recovery(recent: &[RecentFile]) -> Option<files::RecoveryOffer> {
    files::find_recovery(None).or_else(|| recent.iter().find_map(|file| files::find_recovery(Some(&file.path))))
}

fn push_box(lines: &mut Vec<LineVertex>, volume: Volume, inflate: f32, color: [f32; 4]) {
    let min = volume.min.as_vec3() - inflate;
    let max = (volume.max + IVec3::ONE).as_vec3() + inflate;
    let corner = |index: usize| {
        Vec3::new(
            if index & 1 == 0 { min.x } else { max.x },
            if index & 2 == 0 { min.y } else { max.y },
            if index & 4 == 0 { min.z } else { max.z },
        )
    };
    for (a, b) in [
        (0, 1),
        (2, 3),
        (4, 5),
        (6, 7),
        (0, 2),
        (1, 3),
        (4, 6),
        (5, 7),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ] {
        lines.push(LineVertex {
            position: corner(a).to_array(),
            color,
        });
        lines.push(LineVertex {
            position: corner(b).to_array(),
            color,
        });
    }
}

/// The editor's frameless window, or in the browser the page's canvas.
fn create_window(event_loop: &ActiveEventLoop, icon: Option<Icon>) -> Result<Arc<Window>> {
    let attributes = Window::default_attributes()
        .with_title("Rustium")
        .with_decorations(false)
        .with_window_icon(icon);
    #[cfg(not(target_arch = "wasm32"))]
    let attributes = attributes
        .with_visible(false)
        .with_inner_size(LogicalSize::new(1440.0, 900.0))
        .with_min_inner_size(LogicalSize::new(960.0, 640.0));
    #[cfg(windows)]
    let attributes = {
        use winit::platform::windows::WindowAttributesExtWindows;
        attributes.with_undecorated_shadow(true)
    };
    #[cfg(target_arch = "wasm32")]
    let attributes = crate::web::canvas_attributes(attributes)?;
    let window = event_loop
        .create_window(attributes)
        .wrap_err("cannot create the window")?;
    Ok(Arc::new(window))
}

/// Opens the GPU the settings ask for, falling back to Automatic when that fails. The second value is a notice for the
/// user when the fallback was taken (and the settings were changed to match).
#[cfg(not(target_arch = "wasm32"))]
fn open_gpu(window: &Arc<Window>, settings: &mut Settings) -> Result<(GpuContext, Option<String>)> {
    let size = window.inner_size();
    let preferences = GpuPreferences {
        backend: settings.backend.into(),
        adapter: settings.gpu_adapter.clone(),
    };
    let opened = pollster::block_on(GpuContext::new(
        Arc::clone(window),
        size.width,
        size.height,
        preferences.clone(),
    ));
    match opened {
        Ok(gpu) => Ok((gpu, None)),
        Err(error) => {
            // A saved backend or device that no longer works must never keep the editor from starting.
            let Some(fallback) = startup_fallback(&preferences) else {
                return Err(error).wrap_err("cannot open the GPU");
            };
            warn!(%error, "the chosen graphics backend or device failed, falling back to Automatic");
            let gpu = pollster::block_on(GpuContext::new(Arc::clone(window), size.width, size.height, fallback))
                .wrap_err("cannot open the GPU")?;
            settings.backend = Backend::Automatic;
            settings.gpu_adapter = None;
            settings.save();
            Ok((gpu, Some(I18n::new(settings.language).tr("startup-gpu-fallback"))))
        }
    }
}

/// Every graphics device on the machine, for the Settings → Performance pickers.
#[cfg(not(target_arch = "wasm32"))]
fn list_adapters() -> Vec<AdapterChoice> {
    pollster::block_on(available_adapters())
}

/// Minimum time between frames when vertical sync is off and a frame limit is set.
fn frame_interval(settings: &Settings) -> Duration {
    if settings.vsync {
        return Duration::ZERO;
    }
    match settings.frame_limit {
        FrameLimit::Fps60 => Duration::from_micros(16_667),
        FrameLimit::Fps144 => Duration::from_micros(6_944),
        FrameLimit::MatchDisplay | FrameLimit::Unlimited => Duration::ZERO,
    }
}

/// The renderer's name for the Settings choice.
fn ray_tracing(mode: RayTracingMode) -> RayTracing {
    match mode {
        RayTracingMode::Automatic => RayTracing::Auto,
        RayTracingMode::Software => RayTracing::Software,
        RayTracingMode::Hardware => RayTracing::Hardware,
    }
}

fn best_sample_count(supported: &[u32], requested: u32) -> u32 {
    supported
        .iter()
        .copied()
        .filter(|count| *count <= requested)
        .max()
        .unwrap_or(1)
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "display scale factors are small numbers that fit in f32"
)]
fn scale_factor(window: &Window) -> f32 {
    window.scale_factor() as f32
}

fn decode_png(bytes: &[u8]) -> Result<(Vec<u8>, (u32, u32))> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA);
    let mut reader = decoder.read_info()?;
    let mut buffer = vec![0; reader.output_buffer_size().ok_or_else(|| eyre!("logo is too large"))?];
    let info = reader.next_frame(&mut buffer)?;
    buffer.truncate(info.buffer_size());
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return Err(eyre!(
            "logo must be 8-bit RGBA, found {:?} {:?}",
            info.color_type,
            info.bit_depth
        ));
    }
    Ok((buffer, (info.width, info.height)))
}

/// Box-filters an RGBA image by `factor` so the small logo does not shimmer.
fn downscale(rgba: &[u8], size: (u32, u32), factor: u32) -> Vec<u8> {
    let (width, height) = (size.0 / factor, size.1 / factor);
    let mut out = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let mut sum = [0_u32; 4];
            for dy in 0..factor {
                for dx in 0..factor {
                    let index = (((y * factor + dy) * size.0 + x * factor + dx) * 4) as usize;
                    for (channel, total) in sum.iter_mut().enumerate() {
                        *total += u32::from(rgba.get(index + channel).copied().unwrap_or(0));
                    }
                }
            }
            let samples = factor * factor;
            out.extend(sum.iter().map(|total| u8::try_from(total / samples).unwrap_or(u8::MAX)));
        }
    }
    out
}
