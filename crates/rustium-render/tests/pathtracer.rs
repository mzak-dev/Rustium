//! Renders tiny scenes headless on the real GPU and checks what the path tracer produces. Skipped (with a note)
//! when the machine has no adapter. Set `RUSTIUM_DUMP_DIR` to also write the tonemapped images as PNG files.
#![expect(
    clippy::unwrap_used,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::many_single_char_names,
    clippy::print_stderr,
    reason = "test code"
)]

use glam::{IVec3, Mat4, Vec3};
use rustium_core::{
    Brush, ColorId, Command, Face, GraphEdit, GraphNodeKind, HitTarget, InputValue, Mirror, NodeId, Orientation,
    ParamValue, RayHit, SampleMaterial, Scene, SurfaceConstants, Transform, VoxelTool, apply,
};
use rustium_render::{
    GraphicsBackend, Ground, MaterialBuffers, PathTracer, RayTracing, RenderPass, RenderStyle, Sky, ThinLens,
    TraceEngine, TraceFrame, TraceImage,
};

const SIZE: u32 = 96;
/// The app's default exposure, -1 EV.
const EXPOSURE: f32 = 0.5;

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
}

fn gpu() -> Option<Gpu> {
    // The backends the app opens, so a machine with only DirectX 12 skips instead of failing.
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    descriptor.backends = GraphicsBackend::Automatic.backends();
    let instance = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).ok()?;
    let (device, queue) = pollster::block_on(rustium_render::request_device(&adapter)).ok()?;
    Some(Gpu { device, queue })
}

fn id(number: u8) -> ColorId {
    ColorId::new(number).unwrap()
}

fn first_model(scene: &Scene) -> NodeId {
    scene.node(NodeId::ROOT).unwrap().children()[0]
}

/// Fills a box of the first Model.
fn fill(scene: &mut Scene, min: IVec3, max: IVec3, color: ColorId) {
    let model = first_model(scene);
    fill_model(scene, model, min, max, color);
}

fn fill_model(scene: &mut Scene, model: NodeId, min: IVec3, max: IVec3, color: ColorId) {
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
                    color,
                    mirror: Mirror::default(),
                };
                apply(scene, &command).unwrap();
            }
        }
    }
}

/// Creates a material graph with `surface` and points Color `color` at it.
fn shade(scene: &mut Scene, color: u8, surface: SurfaceConstants) {
    let graph = u32::try_from(scene.material_graphs().len()).unwrap();
    let create = Command::CreateGraph {
        name: format!("Test {graph}"),
        surface,
    };
    apply(scene, &create).unwrap();
    apply(scene, &Command::AssignGraph { id: id(color), graph }).unwrap();
}

struct Camera {
    view_proj: Mat4,
}

impl Camera {
    fn looking_at(eye: Vec3, target: Vec3) -> Self {
        let view = glam::camera::rh::view::look_at_mat4(eye, target, Vec3::Y);
        let projection = glam::camera::rh::proj::directx::perspective(45_f32.to_radians(), 1.0, 0.1, 500.0);
        Self {
            view_proj: projection * view,
        }
    }

    /// The pixel a world point lands on.
    fn pixel(&self, point: Vec3) -> (u32, u32) {
        let clip = self.view_proj.project_point3(point);
        let x = ((clip.x * 0.5 + 0.5) * SIZE as f32)
            .round()
            .clamp(0.0, SIZE as f32 - 1.0);
        let y = ((0.5 - clip.y * 0.5) * SIZE as f32)
            .round()
            .clamp(0.0, SIZE as f32 - 1.0);
        (x as u32, y as u32)
    }
}

struct Setup {
    sky: Sky,
    ground: Ground,
    sun_height: f32,
    samples: u32,
    style: RenderStyle,
    denoise: bool,
    lens: Option<ThinLens>,
    pass: RenderPass,
    /// A pass to switch to once the samples are done, without restarting.
    switch_to: Option<RenderPass>,
    region: Option<[u32; 4]>,
    projection: rustium_render::Projection,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            sky: Sky::Clear,
            ground: Ground::None,
            sun_height: 45.0,
            samples: 16,
            style: RenderStyle::Traced,
            denoise: false,
            lens: None,
            pass: RenderPass::Beauty,
            switch_to: None,
            region: None,
            projection: rustium_render::Projection::View,
        }
    }
}

/// Renders with the software tracer.
fn render(gpu: &Gpu, scene: &Scene, camera: &Camera, setup: &Setup) -> TraceImage {
    render_with(gpu, scene, camera, setup, RayTracing::Software, None)
}

/// Renders `scene` with the given traversal; `before` is uploaded first, as an earlier state of the Scene.
fn render_with(
    gpu: &Gpu,
    scene: &Scene,
    camera: &Camera,
    setup: &Setup,
    ray_tracing: RayTracing,
    before: Option<&Scene>,
) -> TraceImage {
    let buffers = MaterialBuffers::new(&gpu.device);
    buffers.write_colors(&gpu.queue, scene.palette(), scene.material_graphs());
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut tracer = PathTracer::new(&gpu.device, &buffers, format, ray_tracing);
    tracer.set_time_budget(false);
    if ray_tracing == RayTracing::Hardware && has_ray_query(gpu) {
        assert_eq!(
            tracer.engine(),
            TraceEngine::Hardware,
            "the hardware engine is the one under test"
        );
    }
    tracer
        .set_materials(&gpu.device, &gpu.queue, scene.material_graphs())
        .unwrap();
    if let Some(before) = before {
        tracer.upload_scene(&gpu.device, &gpu.queue, before);
    }
    tracer.upload_scene(&gpu.device, &gpu.queue, scene);
    let target = gpu
        .device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("test target"),
            size: wgpu::Extent3d {
                width: SIZE,
                height: SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default());
    let frame = TraceFrame {
        inv_view_proj: camera.view_proj.inverse().to_cols_array_2d(),
        size: (SIZE, SIZE),
        samples: setup.samples,
        bounces: 5,
        sun_turn_degrees: 135.0,
        sun_height_degrees: setup.sun_height,
        sky: setup.sky,
        ground: setup.ground,
        transparent: false,
        region: setup.region,
        running: true,
        frame_rect: [0.0, 0.0, SIZE as f32, SIZE as f32],
        exposure: EXPOSURE,
        tonemapper: rustium_render::Tonemapper::default(),
        white_balance_kelvin: rustium_render::NEUTRAL_KELVIN,
        bloom: 0.0,
        env_intensity: 1.0,
        env_rotation_degrees: 0.0,
        projection: setup.projection,
        style: setup.style,
        denoise: setup.denoise,
        lens: setup.lens,
        pass: setup.pass,
    };
    for _ in 0..setup.samples {
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("test") });
        tracer.encode(&gpu.device, &gpu.queue, &mut encoder, &target, &frame);
        gpu.queue.submit(std::iter::once(encoder.finish()));
    }
    assert_eq!(tracer.progress().samples, setup.samples);
    if let Some(pass) = setup.switch_to {
        let generation = tracer.progress().generation;
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("test") });
        tracer.encode(
            &gpu.device,
            &gpu.queue,
            &mut encoder,
            &target,
            &TraceFrame { pass, ..frame },
        );
        gpu.queue.submit(std::iter::once(encoder.finish()));
        let progress = tracer.progress();
        assert_eq!(progress.samples, setup.samples, "switching the pass keeps the samples");
        assert_eq!(progress.generation, generation, "switching the pass does not restart");
    }
    tracer.read_image(&gpu.device, &gpu.queue).unwrap()
}

fn luminance(image: &TraceImage, (x, y): (u32, u32)) -> f32 {
    let index = ((y * image.width + x) * 4) as usize;
    let [r, g, b] = [image.rgba[index], image.rgba[index + 1], image.rgba[index + 2]];
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Mean luminance of the 7x7 pixels around `centre`, to average out path tracing noise.
fn area_luminance(image: &TraceImage, (cx, cy): (u32, u32)) -> f32 {
    let mut total = 0.0;
    for y in cy.saturating_sub(3)..=(cy + 3).min(image.height - 1) {
        for x in cx.saturating_sub(3)..=(cx + 3).min(image.width - 1) {
            total += luminance(image, (x, y));
        }
    }
    total / 49.0
}

/// ACES filmic curve plus the sRGB transfer function: what the screen shows for a linear value, in `0..=1`.
fn display(linear: f32) -> f32 {
    let aces = ((linear * (2.51 * linear + 0.03)) / (linear * (2.43 * linear + 0.59) + 0.14)).clamp(0.0, 1.0);
    let mapped = aces + (linear - aces) * (-linear / 0.04).exp();
    if mapped <= 0.003_130_8 {
        mapped * 12.92
    } else {
        1.055 * mapped.powf(1.0 / 2.4) - 0.055
    }
}

fn rgb(image: &TraceImage, (x, y): (u32, u32)) -> [f32; 3] {
    let index = ((y * image.width + x) * 4) as usize;
    [image.rgba[index], image.rgba[index + 1], image.rgba[index + 2]]
}

fn dump(name: &str, image: &TraceImage) {
    let Ok(dir) = std::env::var("RUSTIUM_DUMP_DIR") else {
        return;
    };
    let tonemap = |value: f32| {
        let x = value * EXPOSURE;
        let aces = ((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14)).clamp(0.0, 1.0);
        let mapped = aces + (x - aces) * (-x / 0.04).exp();
        let srgb = if mapped <= 0.003_130_8 {
            mapped * 12.92
        } else {
            1.055 * mapped.powf(1.0 / 2.4) - 0.055
        };
        (srgb * 255.0).round() as u8
    };
    let mut bytes = Vec::new();
    for texel in image.rgba.chunks(4) {
        bytes.extend([tonemap(texel[0]), tonemap(texel[1]), tonemap(texel[2]), 255]);
    }
    let file = std::fs::File::create(std::path::Path::new(&dir).join(format!("{name}.png"))).unwrap();
    let mut encoder = png::Encoder::new(file, image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header().unwrap().write_image_data(&bytes).unwrap();
}

macro_rules! gpu_or_skip {
    () => {
        match gpu() {
            Some(gpu) => gpu,
            None => {
                eprintln!("no GPU adapter, skipping");
                return;
            }
        }
    };
}

#[test]
fn an_empty_scene_shows_the_sky() {
    let gpu = gpu_or_skip!();
    let scene = Scene::new();
    let camera = Camera::looking_at(Vec3::new(0.0, 2.0, 10.0), Vec3::new(0.0, 4.0, 0.0));
    let setup = Setup {
        sky: Sky::Clear,
        ground: Ground::None,
        sun_height: 42.0,
        samples: 4,
        ..Setup::default()
    };
    let image = render(&gpu, &scene, &camera, &setup);
    dump("sky", &image);
    let [r, _, b] = rgb(&image, (SIZE / 2, 4));
    assert!(b > r, "clear sky is blue, got r={r} b={b}");
    assert!(luminance(&image, (SIZE / 2, 4)) > 0.1);
}

#[test]
fn a_cube_in_the_sun_casts_a_shadow_on_the_floor() {
    let gpu = gpu_or_skip!();
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(-12, 0, -12), IVec3::new(12, 0, 12), id(3));
    fill(&mut scene, IVec3::new(-2, 1, -2), IVec3::new(1, 4, 1), id(37));
    let camera = Camera::looking_at(Vec3::new(14.0, 14.0, 20.0), Vec3::new(0.0, 2.0, 0.0));
    let setup = Setup {
        sky: Sky::Clear,
        ground: Ground::Studio,
        sun_height: 40.0,
        samples: 48,
        ..Setup::default()
    };
    let image = render(&gpu, &scene, &camera, &setup);
    dump("sun-cube", &image);
    // The sun comes from turn 135 degrees (+x, +z side); the shadow falls towards -x, -z.
    let lit = luminance(&image, camera.pixel(Vec3::new(5.0, 1.0, 5.0)));
    let shadowed = luminance(&image, camera.pixel(Vec3::new(-4.5, 1.0, -4.5)));
    assert!(
        lit > shadowed * 1.5,
        "lit {lit} should be clearly brighter than shadowed {shadowed}"
    );
    assert!(shadowed > 0.0, "the shadow is lit by the sky, not black");
    // After exposure and tonemapping the lit studio floor is a light grey (the mockup's ~#BFC3C7 is 0.75), not white,
    // and the shadow stays clearly visible.
    let shown = |linear: f32| display(linear * EXPOSURE);
    let (lit_shown, shadow_shown) = (shown(lit), shown(shadowed));
    assert!((0.6..0.88).contains(&lit_shown), "lit floor shows as {lit_shown}");
    assert!(
        shadow_shown < lit_shown - 0.15,
        "shadow {shadow_shown} against floor {lit_shown}"
    );
}

#[test]
fn an_emissive_voxel_lights_its_surroundings() {
    let gpu = gpu_or_skip!();
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(-10, 0, -10), IVec3::new(10, 0, 10), id(3));
    fill(&mut scene, IVec3::new(0, 1, 0), IVec3::new(0, 1, 0), id(60));
    shade(
        &mut scene,
        60,
        SurfaceConstants {
            emission_color: [255, 200, 120],
            emission_strength: 20.0,
            ..SurfaceConstants::MATTE
        },
    );
    let camera = Camera::looking_at(Vec3::new(0.0, 12.0, 14.0), Vec3::new(0.0, 0.0, 0.0));
    let setup = Setup {
        sky: Sky::Night,
        ground: Ground::Studio,
        sun_height: 20.0,
        samples: 64,
        ..Setup::default()
    };
    let image = render(&gpu, &scene, &camera, &setup);
    dump("emissive", &image);
    let near = area_luminance(&image, camera.pixel(Vec3::new(2.5, 1.0, 0.5)));
    let far = area_luminance(&image, camera.pixel(Vec3::new(8.5, 1.0, 0.5)));
    assert!(
        near > far * 2.0,
        "floor next to the light ({near}) should beat the far floor ({far})"
    );
    let light = luminance(&image, camera.pixel(Vec3::new(0.5, 1.5, 0.5)));
    assert!(light > 5.0, "the emissive voxel itself is bright, got {light}");
}

#[test]
fn glass_and_metal_render_without_blowing_up() {
    let gpu = gpu_or_skip!();
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(-8, 0, -8), IVec3::new(8, 0, 8), id(8));
    fill(&mut scene, IVec3::new(-5, 1, -1), IVec3::new(-3, 3, 1), id(1));
    fill(&mut scene, IVec3::new(-1, 1, -1), IVec3::new(1, 3, 1), id(30));
    shade(
        &mut scene,
        1,
        SurfaceConstants {
            transmission: 1.0,
            roughness: 0.0,
            ..SurfaceConstants::MATTE
        },
    );
    shade(
        &mut scene,
        30,
        SurfaceConstants {
            metallic: 1.0,
            roughness: 0.15,
            ..SurfaceConstants::MATTE
        },
    );
    let camera = Camera::looking_at(Vec3::new(2.0, 8.0, 16.0), Vec3::new(0.0, 1.5, 0.0));
    let setup = Setup {
        sky: Sky::Clear,
        ground: Ground::Studio,
        sun_height: 45.0,
        samples: 64,
        ..Setup::default()
    };
    let image = render(&gpu, &scene, &camera, &setup);
    dump("colors", &image);
    assert!(
        image.rgba.iter().all(|value| value.is_finite()),
        "no NaN or infinity in the image"
    );
    let glass = area_luminance(&image, camera.pixel(Vec3::new(-4.0, 2.0, 1.0)));
    assert!(glass > 0.02, "clear glass shows what is behind it, got {glass}");
}

/// An L-shaped Model, a turned and moved Instance of it, a mirrored Instance and a hidden Model; every voxel glows.
fn instanced_scene() -> (Scene, Camera) {
    let mut scene = Scene::new();
    // Every voxel glows, so "lit" simply means "there is a voxel here".
    shade(
        &mut scene,
        60,
        SurfaceConstants {
            emission_strength: 8.0,
            ..SurfaceConstants::MATTE
        },
    );
    // An L: a bar of three along +X with one voxel on top of its first cell.
    let a = first_model(&scene);
    fill_model(&mut scene, a, IVec3::new(0, 1, 0), IVec3::new(2, 1, 0), id(60));
    fill_model(&mut scene, a, IVec3::new(0, 2, 0), IVec3::new(0, 2, 0), id(60));

    // An Instance of it, turned a quarter about Y and moved 10 voxels along X.
    apply(&mut scene, &Command::DuplicateAsInstance { node: a }).unwrap();
    let children = scene.node(NodeId::ROOT).unwrap().children().to_vec();
    let instance = children.into_iter().find(|child| *child != a).unwrap();
    assert_eq!(
        scene.model_shape(a).unwrap().0,
        scene.model_shape(instance).unwrap().0,
        "an Instance shares its Shape"
    );
    let transform = Transform {
        orientation: Orientation::rotation(1, 1),
        offset: IVec3::new(10, 0, 0),
    };
    apply(
        &mut scene,
        &Command::SetTransform {
            node: instance,
            transform,
        },
    )
    .unwrap();

    // A third Model that is filled and then hidden must not show up.
    apply(
        &mut scene,
        &Command::NewModel {
            parent: NodeId::ROOT,
            name: "Hidden".to_owned(),
        },
    )
    .unwrap();
    let hidden = scene.node(NodeId::ROOT).unwrap().children()[0];
    fill_model(&mut scene, hidden, IVec3::new(4, 1, -6), IVec3::new(6, 1, -4), id(60));
    apply(
        &mut scene,
        &Command::SetHidden {
            node: hidden,
            hidden: true,
        },
    )
    .unwrap();

    // A second Instance, mirrored across X and moved behind the first, shares the Shape through the same BLAS.
    apply(&mut scene, &Command::DuplicateAsInstance { node: a }).unwrap();
    let mirrored = scene
        .node(NodeId::ROOT)
        .unwrap()
        .children()
        .iter()
        .copied()
        .find(|child| *child != a && *child != instance && *child != hidden)
        .unwrap();
    apply(
        &mut scene,
        &Command::SetTransform {
            node: mirrored,
            transform: Transform {
                orientation: Orientation::mirror(0),
                offset: IVec3::new(-3, 0, -8),
            },
        },
    )
    .unwrap();

    let camera = Camera::looking_at(Vec3::new(5.0, 28.0, 6.0), Vec3::new(5.0, 0.0, -1.0));
    (scene, camera)
}

#[test]
fn models_are_placed_by_their_transforms_and_hidden_ones_are_skipped() {
    let gpu = gpu_or_skip!();
    let (scene, camera) = instanced_scene();
    let setup = Setup {
        sky: Sky::Clear,
        ground: Ground::None,
        sun_height: 45.0,
        samples: 16,
        ..Setup::default()
    };
    let image = render(&gpu, &scene, &camera, &setup);
    dump("models", &image);
    let lit = |x: f32, y: f32, z: f32| luminance(&image, camera.pixel(Vec3::new(x, y, z)));
    // The original L lies along +X from the origin.
    assert!(lit(1.5, 1.5, 0.5) > 3.0, "the original model is drawn");
    // The instance's bar runs along -Z from x = 10.5: its far end is only there if the rotation was applied.
    assert!(
        lit(10.5, 1.5, -2.5) > 3.0,
        "the rotated instance is drawn where its transform puts it"
    );
    assert!(
        lit(12.5, 1.5, 0.5) < 1.5,
        "nothing sits where an unrotated instance would be"
    );
    assert!(lit(5.5, 1.5, -4.5) < 1.5, "the hidden model is skipped");
}

/// A two-colour showpiece used by the style tests: a floor and two cubes of different Colors.
fn showpiece() -> (Scene, Camera) {
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(-12, 0, -12), IVec3::new(12, 0, 12), id(3));
    fill(&mut scene, IVec3::new(-6, 1, -2), IVec3::new(-3, 4, 1), id(37));
    fill(&mut scene, IVec3::new(2, 1, -2), IVec3::new(5, 4, 1), id(8));
    let camera = Camera::looking_at(Vec3::new(14.0, 14.0, 20.0), Vec3::new(0.0, 2.0, 0.0));
    (scene, camera)
}

/// The pixel on the top face of a cube, `x` along its width.
fn top_of(camera: &Camera, x: f32) -> (u32, u32) {
    camera.pixel(Vec3::new(x, 5.0, -0.5))
}

#[test]
fn clay_makes_every_color_the_same_grey() {
    let gpu = gpu_or_skip!();
    let (scene, camera) = showpiece();
    let setup = Setup {
        ground: Ground::Studio,
        samples: 32,
        ..Setup::default()
    };
    let traced = render(&gpu, &scene, &camera, &setup);
    let clay = render(
        &gpu,
        &scene,
        &camera,
        &Setup {
            style: RenderStyle::Clay,
            ..setup
        },
    );
    dump("style-clay", &clay);
    let (left, right) = (top_of(&camera, -4.5), top_of(&camera, 3.5));
    let traced_ratio = area_luminance(&traced, left) / area_luminance(&traced, right);
    let clay_ratio = area_luminance(&clay, left) / area_luminance(&clay, right);
    assert!(
        (traced_ratio - 1.0).abs() > 0.1,
        "the two Colors differ when traced: {traced_ratio}"
    );
    assert!(
        (clay_ratio - 1.0).abs() < 0.08,
        "clay lights both tops alike, ratio {clay_ratio}"
    );
}

#[test]
fn toon_has_flat_bands_and_dark_outlines() {
    let gpu = gpu_or_skip!();
    let (scene, camera) = showpiece();
    let toon = render(
        &gpu,
        &scene,
        &camera,
        &Setup {
            samples: 8,
            style: RenderStyle::Toon,
            ..Setup::default()
        },
    );
    dump("style-toon", &toon);
    // Walking along the row through the left cube crosses sky, outline, face and outline again.
    let (_, row) = camera.pixel(Vec3::new(-4.5, 2.5, -0.5));
    let sky = luminance(&toon, (2, row));
    let darkest = (0..SIZE).map(|x| luminance(&toon, (x, row))).fold(f32::MAX, f32::min);
    assert!(sky > 0.2, "sky is bright, got {sky}");
    assert!(darkest < 0.03, "an outline is nearly black, darkest pixel {darkest}");
    // A flat face is one band: neighbouring pixels on the top of the cube agree.
    let (x, y) = top_of(&camera, -4.5);
    let (a, b) = (luminance(&toon, (x, y)), luminance(&toon, (x + 1, y)));
    assert!((a - b).abs() < 1e-3, "flat band, got {a} and {b}");
}

#[test]
fn pixel_style_repeats_each_block() {
    let gpu = gpu_or_skip!();
    let (scene, camera) = showpiece();
    let pixel = render(
        &gpu,
        &scene,
        &camera,
        &Setup {
            ground: Ground::Studio,
            samples: 8,
            style: RenderStyle::Pixel,
            ..Setup::default()
        },
    );
    dump("style-pixel", &pixel);
    // The 96 px test image uses 2 px blocks.
    for y in (0..SIZE).step_by(2) {
        for x in (0..SIZE).step_by(2) {
            assert_eq!(rgb(&pixel, (x, y)), rgb(&pixel, (x + 1, y)), "block at {x},{y}");
            assert_eq!(rgb(&pixel, (x, y)), rgb(&pixel, (x, y + 1)), "block at {x},{y}");
        }
    }
}

#[test]
fn wire_leaves_flat_faces_free_of_stray_dots() {
    let gpu = gpu_or_skip!();
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(-10, 1, -10), IVec3::new(9, 20, 9), id(37));
    shade(
        &mut scene,
        37,
        SurfaceConstants {
            transmission: 1.0,
            roughness: 0.0,
            ..SurfaceConstants::MATTE
        },
    );
    let camera = Camera::looking_at(Vec3::new(30.0, 14.0, 40.0), Vec3::new(0.0, 10.0, 0.0));
    let wire = render(
        &gpu,
        &scene,
        &camera,
        &Setup {
            samples: 64,
            style: RenderStyle::Wire,
            ..Setup::default()
        },
    );
    dump("wire-flat", &wire);
    // The middle of the face that looks at the camera is five voxels from any edge.
    let (cx, cy) = camera.pixel(Vec3::new(0.0, 10.0, 10.0));
    let mut bright = 0;
    for y in cy - 6..=cy + 6 {
        for x in cx - 6..=cx + 6 {
            bright += usize::from(luminance(&wire, (x, y)) > 0.5);
        }
    }
    assert_eq!(bright, 0, "bright pixels in the middle of a flat face");
}

#[test]
fn wire_draws_light_lines_on_dark() {
    let gpu = gpu_or_skip!();
    let (scene, camera) = showpiece();
    let wire = render(
        &gpu,
        &scene,
        &camera,
        &Setup {
            ground: Ground::Studio,
            samples: 8,
            style: RenderStyle::Wire,
            ..Setup::default()
        },
    );
    dump("style-wire", &wire);
    let count = |keep: &dyn Fn(f32) -> bool| {
        (0..SIZE * SIZE)
            .filter(|index| keep(luminance(&wire, (index % SIZE, index / SIZE))))
            .count()
    };
    let lines = count(&|value| value > 0.8);
    let dark = count(&|value| value < 0.1);
    assert!(lines > 20, "edges are drawn, found {lines} bright pixels");
    assert!(
        dark > (SIZE * SIZE) as usize / 2,
        "faces and background stay dark, found {dark}"
    );
}

#[test]
fn denoising_removes_noise_but_keeps_the_mean() {
    let gpu = gpu_or_skip!();
    let (scene, camera) = showpiece();
    let setup = Setup {
        ground: Ground::Studio,
        samples: 6,
        ..Setup::default()
    };
    let noisy = render(&gpu, &scene, &camera, &setup);
    let clean = render(&gpu, &scene, &camera, &Setup { denoise: true, ..setup });
    dump("denoise-off", &noisy);
    dump("denoise-on", &clean);
    // A patch of floor in the open sun.
    let (cx, cy) = camera.pixel(Vec3::new(8.0, 1.0, 6.0));
    let spread = |image: &TraceImage| {
        let mut values = Vec::new();
        for y in cy - 5..=cy + 5 {
            for x in cx - 5..=cx + 5 {
                values.push(luminance(image, (x, y)));
            }
        }
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        let variance = values.iter().map(|value| (value - mean).powi(2)).sum::<f32>() / values.len() as f32;
        (mean, variance.sqrt())
    };
    let ((noisy_mean, noisy_spread), (clean_mean, clean_spread)) = (spread(&noisy), spread(&clean));
    assert!(
        clean_spread < noisy_spread * 0.6,
        "noise {noisy_spread} should drop clearly, got {clean_spread}"
    );
    assert!(
        (clean_mean / noisy_mean - 1.0).abs() < 0.1,
        "mean stays put: {noisy_mean} against {clean_mean}"
    );
    // The silhouette of the cube against the sky stays sharp.
    let sky_pixel = luminance(&clean, (2, 2));
    let cube = luminance(&clean, top_of(&camera, -4.5));
    assert!(
        (sky_pixel - cube).abs() > 0.1,
        "cube {cube} still differs from sky {sky_pixel}"
    );
}

#[test]
fn depth_of_field_blurs_what_is_off_the_focal_plane() {
    let gpu = gpu_or_skip!();
    let mut scene = Scene::new();
    // Two wide slabs, one at the focal distance and one twice as far.
    fill(&mut scene, IVec3::new(-8, 0, 0), IVec3::new(-3, 19, 0), id(37));
    fill(&mut scene, IVec3::new(3, 0, -30), IVec3::new(8, 19, -30), id(37));
    let eye = Vec3::new(0.0, 8.0, 30.0);
    let camera = Camera::looking_at(eye, Vec3::new(0.0, 8.0, 0.0));
    let sharp_setup = Setup {
        samples: 64,
        ..Setup::default()
    };
    let lens = ThinLens {
        eye: eye.to_array(),
        radius: 3.0,
        focus_distance: 30.0,
        blades: 0,
    };
    let sharp = render(&gpu, &scene, &camera, &sharp_setup);
    let blurred = render(
        &gpu,
        &scene,
        &camera,
        &Setup {
            lens: Some(lens),
            ..sharp_setup
        },
    );
    dump("dof", &blurred);
    // Steepest brightness change across a slab's vertical edge, relative to the edge's full contrast.
    let steepness = |image: &TraceImage, edge_x: f32| {
        let (px, py) = camera.pixel(Vec3::new(edge_x, 8.0, if edge_x < 0.0 { 0.0 } else { -30.0 }));
        let row: Vec<f32> = (px.saturating_sub(10)..=(px + 10).min(SIZE - 1))
            .map(|x| luminance(image, (x, py)))
            .collect();
        let contrast = row.iter().copied().fold(f32::MIN, f32::max) - row.iter().copied().fold(f32::MAX, f32::min);
        let step = row.windows(2).map(|pair| (pair[1] - pair[0]).abs()).fold(0.0, f32::max);
        assert!(contrast > 0.1, "the slab edge is visible, contrast {contrast}");
        step / contrast
    };
    let near_sharp = steepness(&blurred, -8.0);
    let far_blurred = steepness(&blurred, 9.0);
    let far_without_lens = steepness(&sharp, 9.0);
    assert!(
        near_sharp > far_blurred * 1.8,
        "the focused edge ({near_sharp}) is steeper than the defocused one ({far_blurred})"
    );
    assert!(
        far_without_lens > far_blurred * 1.5,
        "the pinhole keeps the far edge sharp ({far_without_lens} against {far_blurred})"
    );
}

#[test]
fn denoising_works_through_depth_of_field_without_fringes() {
    let gpu = gpu_or_skip!();
    let (scene, _) = showpiece();
    let eye = Vec3::new(14.0, 14.0, 20.0);
    let camera = Camera::looking_at(eye, Vec3::new(0.0, 1.0, 0.0));
    let lens = ThinLens {
        eye: eye.to_array(),
        radius: 1.5,
        focus_distance: 12.0,
        blades: 0,
    };
    let setup = Setup {
        ground: Ground::Studio,
        samples: 8,
        lens: Some(lens),
        ..Setup::default()
    };
    let noisy = render(&gpu, &scene, &camera, &setup);
    let clean = render(&gpu, &scene, &camera, &Setup { denoise: true, ..setup });
    dump("dof-denoise-off", &noisy);
    dump("dof-denoise-on", &clean);
    // A patch of defocused floor far from the focal plane.
    let (cx, cy) = camera.pixel(Vec3::new(8.0, 1.0, 6.0));
    let patch = |image: &TraceImage| {
        let mut values = Vec::new();
        for y in cy - 5..=cy + 5 {
            for x in cx - 5..=cx + 5 {
                values.push(luminance(image, (x, y)));
            }
        }
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        let variance = values.iter().map(|value| (value - mean).powi(2)).sum::<f32>() / values.len() as f32;
        (mean, variance.sqrt())
    };
    let ((noisy_mean, noisy_spread), (clean_mean, clean_spread)) = (patch(&noisy), patch(&clean));
    assert!(
        clean_spread < noisy_spread * 0.7,
        "defocused noise {noisy_spread} should drop, got {clean_spread}"
    );
    assert!(
        (clean_mean / noisy_mean - 1.0).abs() < 0.15,
        "mean {noisy_mean} against {clean_mean}"
    );
    assert!(clean.rgba.iter().all(|value| value.is_finite()));
}

#[test]
fn aov_passes_show_albedo_normals_and_depth() {
    let gpu = gpu_or_skip!();
    let (scene, camera) = showpiece();
    let pass = |pass| {
        render(
            &gpu,
            &scene,
            &camera,
            &Setup {
                samples: 4,
                pass,
                ..Setup::default()
            },
        )
    };
    let albedo = pass(RenderPass::Albedo);
    let normal = pass(RenderPass::Normal);
    let depth = pass(RenderPass::Depth);
    dump("pass-albedo", &albedo);
    assert!(albedo.display_ready);
    // The left cube is yellow (id 37): red and green well above blue, with no lighting in it.
    let [r, g, b] = rgb(&albedo, top_of(&camera, -4.5));
    assert!(r > b * 2.0 && g > b * 2.0, "albedo of the yellow cube: {r} {g} {b}");
    // Its top face points up, so the green channel (y) is 1.0 and x and z sit at 0.5.
    let [nx, ny, nz] = rgb(&normal, top_of(&camera, -4.5));
    assert!(
        ny > 0.99 && (nx - 0.5).abs() < 0.01 && (nz - 0.5).abs() < 0.01,
        "normal {nx} {ny} {nz}"
    );
    // The cube is nearer than the floor behind it, and the sky has no depth at all.
    let near = luminance(&depth, top_of(&camera, -4.5));
    let sky = luminance(&depth, (2, 2));
    assert!(near > sky + 0.1, "cube depth {near} against sky {sky}");
}

#[test]
fn switching_the_view_pass_keeps_the_accumulated_samples() {
    let gpu = gpu_or_skip!();
    let (scene, camera) = showpiece();
    for pass in [RenderPass::Albedo, RenderPass::Normal, RenderPass::Depth] {
        let direct = render(
            &gpu,
            &scene,
            &camera,
            &Setup {
                samples: 4,
                pass,
                ..Setup::default()
            },
        );
        let switched = render(
            &gpu,
            &scene,
            &camera,
            &Setup {
                samples: 4,
                switch_to: Some(pass),
                ..Setup::default()
            },
        );
        assert!(switched.display_ready);
        assert_eq!(switched.samples, 4);
        let (mean, _) = difference(&direct, &switched);
        assert!(
            mean < 1.0e-4,
            "{pass:?} after switching differs from a direct render by {mean}"
        );
    }
}

#[test]
fn offline_rendering_reaches_the_target_and_can_be_cancelled() {
    let gpu = gpu_or_skip!();
    let (scene, camera) = showpiece();
    let buffers = MaterialBuffers::new(&gpu.device);
    buffers.write_colors(&gpu.queue, scene.palette(), scene.material_graphs());
    let mut tracer = PathTracer::new(
        &gpu.device,
        &buffers,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        RayTracing::Software,
    );
    tracer
        .set_materials(&gpu.device, &gpu.queue, scene.material_graphs())
        .unwrap();
    tracer.upload_scene(&gpu.device, &gpu.queue, &scene);
    let frame = TraceFrame {
        inv_view_proj: camera.view_proj.inverse().to_cols_array_2d(),
        size: (SIZE, SIZE),
        samples: 10,
        bounces: 4,
        sun_turn_degrees: 135.0,
        sun_height_degrees: 45.0,
        sky: Sky::Clear,
        ground: Ground::Studio,
        transparent: false,
        region: None,
        running: true,
        frame_rect: [0.0, 0.0, SIZE as f32, SIZE as f32],
        exposure: EXPOSURE,
        tonemapper: rustium_render::Tonemapper::default(),
        white_balance_kelvin: rustium_render::NEUTRAL_KELVIN,
        bloom: 0.0,
        env_intensity: 1.0,
        env_rotation_degrees: 0.0,
        projection: rustium_render::Projection::default(),
        style: RenderStyle::Traced,
        denoise: true,
        lens: None,
        pass: RenderPass::Beauty,
    };
    let mut reported = Vec::new();
    let image = tracer
        .render_to_image(&gpu.device, &gpu.queue, &frame, |done| {
            reported.push(done);
            true
        })
        .unwrap()
        .unwrap();
    assert_eq!(image.samples, 10);
    assert_eq!(reported.last(), Some(&10));
    assert!(luminance(&image, (SIZE / 2, SIZE / 2)) > 0.0);
    let cancelled = tracer
        .render_to_image(&gpu.device, &gpu.queue, &frame, |done| done < 4)
        .unwrap();
    assert!(cancelled.is_none(), "returning false from progress cancels the render");
}

/// Standard deviation of the luminance at the centre pixel of every voxel of a floor patch seen from above.
fn voxel_spread(gpu: &Gpu, material: Option<SampleMaterial>) -> f32 {
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(-5, 0, -5), IVec3::new(4, 0, 4), id(3));
    if let Some(sample) = material {
        let graph = u32::try_from(scene.material_graphs().len()).unwrap();
        let add = Command::AddMaterial {
            graph: Box::new(sample.build()),
        };
        apply(&mut scene, &add).unwrap();
        apply(&mut scene, &Command::AssignGraph { id: id(3), graph }).unwrap();
    }
    let camera = Camera::looking_at(Vec3::new(0.0, 22.0, 0.01), Vec3::new(0.0, 0.0, 0.0));
    let setup = Setup {
        sky: Sky::Overcast,
        ground: Ground::None,
        sun_height: 70.0,
        samples: 200,
        ..Setup::default()
    };
    let image = render(gpu, &scene, &camera, &setup);
    dump(material.map_or("flat", SampleMaterial::label), &image);
    let mut values = Vec::new();
    for x in -4..4 {
        for z in -4..4 {
            values.push(luminance(
                &image,
                camera.pixel(Vec3::new(x as f32 + 0.5, 1.0, z as f32 + 0.5)),
            ));
        }
    }
    let mean = values.iter().sum::<f32>() / values.len() as f32;
    (values.iter().map(|value| (value - mean).powi(2)).sum::<f32>() / values.len() as f32).sqrt()
}

#[test]
fn a_per_voxel_noise_graph_varies_the_color_from_voxel_to_voxel() {
    let gpu = gpu_or_skip!();
    let flat = voxel_spread(&gpu, None);
    let slate = voxel_spread(&gpu, Some(SampleMaterial::RoofSlate));
    assert!(
        slate > flat * 1.4,
        "roof slate varies per voxel (spread {slate}), the default does not (spread {flat})"
    );
}

#[test]
fn a_gradient_graph_changes_the_color_along_its_axis() {
    let gpu = gpu_or_skip!();
    let mut scene = Scene::new();
    // A tall pillar seen from the side: the grass gradient lightens the colour towards its tip.
    fill(&mut scene, IVec3::new(-1, 0, -1), IVec3::new(1, 7, 1), id(3));
    let graph = u32::try_from(scene.material_graphs().len()).unwrap();
    let add = Command::AddMaterial {
        graph: Box::new(SampleMaterial::Grass.build()),
    };
    apply(&mut scene, &add).unwrap();
    apply(&mut scene, &Command::AssignGraph { id: id(3), graph }).unwrap();
    let camera = Camera::looking_at(Vec3::new(0.0, 4.0, 18.0), Vec3::new(0.0, 4.0, 0.0));
    let setup = Setup {
        sky: Sky::Overcast,
        ground: Ground::None,
        sun_height: 60.0,
        samples: 32,
        ..Setup::default()
    };
    let image = render(&gpu, &scene, &camera, &setup);
    dump("grass", &image);
    let low = rgb(&image, camera.pixel(Vec3::new(0.0, 0.5, 2.0)));
    let high = rgb(&image, camera.pixel(Vec3::new(0.0, 7.5, 2.0)));
    assert!(
        (high[1] / high[0].max(1e-3)) > (low[1] / low[0].max(1e-3)) * 1.05,
        "the tip is greener: low {low:?} high {high:?}"
    );
}

#[test]
fn a_model_space_gradient_moves_with_its_model() {
    let gpu = gpu_or_skip!();
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(-1, 0, -1), IVec3::new(1, 7, 1), id(3));
    let graph = u32::try_from(scene.material_graphs().len()).unwrap();
    let add = Command::AddMaterial {
        graph: Box::new(SampleMaterial::Grass.build()),
    };
    apply(&mut scene, &add).unwrap();
    apply(&mut scene, &Command::AssignGraph { id: id(3), graph }).unwrap();
    // The pillar stands 30 voxels higher: in World space the whole gradient would be past its end.
    let model = first_model(&scene);
    apply(
        &mut scene,
        &Command::SetTransform {
            node: model,
            transform: Transform {
                orientation: Orientation::default(),
                offset: IVec3::new(0, 30, 0),
            },
        },
    )
    .unwrap();
    let camera = Camera::looking_at(Vec3::new(0.0, 34.0, 18.0), Vec3::new(0.0, 34.0, 0.0));
    let setup = Setup {
        sky: Sky::Overcast,
        ground: Ground::None,
        sun_height: 60.0,
        samples: 32,
        ..Setup::default()
    };
    let image = render(&gpu, &scene, &camera, &setup);
    dump("model-space", &image);
    let low = rgb(&image, camera.pixel(Vec3::new(0.0, 30.5, 2.0)));
    let high = rgb(&image, camera.pixel(Vec3::new(0.0, 37.5, 2.0)));
    assert!(
        (high[1] / high[0].max(1e-3)) > (low[1] / low[0].max(1e-3)) * 1.05,
        "the tip is greener in the Model's own space: low {low:?} high {high:?}"
    );
}

/// A patch of Roof slate (its Noise Vector is linked from Voxel color's Position) seen from above, the Model moved by
/// `offset` and the camera with it; `space` is the Noise node's Space choice (0 Model, 1 World).
fn slate_patch(gpu: &Gpu, offset: IVec3, space: u32) -> TraceImage {
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(-5, 0, -5), IVec3::new(4, 0, 4), id(3));
    let graph = u32::try_from(scene.material_graphs().len()).unwrap();
    let mut slate = SampleMaterial::RoofSlate.build();
    let noise = slate
        .nodes()
        .iter()
        .find(|node| node.kind == GraphNodeKind::Noise)
        .unwrap()
        .id;
    slate
        .apply_edit(&GraphEdit::SetParam {
            node: noise,
            param: 3,
            value: ParamValue::Choice(space),
        })
        .unwrap();
    apply(&mut scene, &Command::AddMaterial { graph: Box::new(slate) }).unwrap();
    apply(&mut scene, &Command::AssignGraph { id: id(3), graph }).unwrap();
    let model = first_model(&scene);
    let transform = Transform {
        orientation: Orientation::default(),
        offset,
    };
    apply(&mut scene, &Command::SetTransform { node: model, transform }).unwrap();
    let shift = offset.as_vec3();
    let camera = Camera::looking_at(Vec3::new(0.0, 22.0, 0.01) + shift, shift);
    let setup = Setup {
        sky: Sky::Overcast,
        ground: Ground::None,
        sun_height: 70.0,
        samples: 64,
        ..Setup::default()
    };
    render(gpu, &scene, &camera, &setup)
}

#[test]
fn a_model_space_pattern_linked_to_the_voxel_position_moves_with_its_model() {
    let gpu = gpu_or_skip!();
    let home = slate_patch(&gpu, IVec3::ZERO, 0);
    let moved = slate_patch(&gpu, IVec3::new(13, 9, -7), 0);
    let (same, _) = difference(&home, &moved);
    let world = slate_patch(&gpu, IVec3::new(13, 9, -7), 1);
    let (changed, _) = difference(&home, &world);
    dump("slate-home", &home);
    dump("slate-moved", &moved);
    dump("slate-world", &world);
    assert!(
        same * 3.0 < changed,
        "in Model space the moved patch looks the same as at home ({same}); in World space it does not ({changed})"
    );
}

/// How far two images of the same scene are apart: the mean absolute difference per channel, and the share of pixels
/// that differ clearly (more than 0.25 in any channel).
fn difference(a: &TraceImage, b: &TraceImage) -> (f32, f32) {
    assert_eq!((a.width, a.height), (b.width, b.height));
    let mut total = 0.0;
    let mut off = 0_usize;
    for (left, right) in a.rgba.chunks(4).zip(b.rgba.chunks(4)) {
        let mut worst = 0.0_f32;
        for (x, y) in left.iter().zip(right) {
            total += (x - y).abs();
            worst = worst.max((x - y).abs());
        }
        off += usize::from(worst > 0.25);
    }
    (total / a.rgba.len() as f32, off as f32 / (a.rgba.len() / 4) as f32)
}

fn has_ray_query(gpu: &Gpu) -> bool {
    gpu.device.features().contains(wgpu::Features::EXPERIMENTAL_RAY_QUERY)
}

/// Renders `scene` with both traversals and checks that they agree. The random numbers are seeded per pixel and
/// sample, so only float rounding differs between the two. `before` is uploaded to the hardware tracer first, to
/// exercise rebuilding the structures. Skips without ray query.
fn assert_backends_agree(name: &str, gpu: &Gpu, scene: &Scene, camera: &Camera, setup: &Setup, before: Option<&Scene>) {
    if !has_ray_query(gpu) {
        eprintln!("no ray query on this adapter, skipping the hardware comparison");
        return;
    }
    let software = render_with(gpu, scene, camera, setup, RayTracing::Software, None);
    let hardware = render_with(gpu, scene, camera, setup, RayTracing::Hardware, before);
    dump(&format!("{name}-software"), &software);
    dump(&format!("{name}-hardware"), &hardware);
    assert!(hardware.rgba.iter().all(|value| value.is_finite()));
    let (mean, share) = difference(&software, &hardware);
    eprintln!("{name}: mean difference {mean:.5}, clearly different pixels {share:.4}");
    assert!(mean < 0.01, "{name}: mean difference {mean}");
    assert!(share < 0.01, "{name}: {share} of the pixels differ");
}

#[test]
fn the_engine_follows_the_preference_and_the_device() {
    let gpu = gpu_or_skip!();
    assert_eq!(RayTracing::Software.resolve(&gpu.device), TraceEngine::Software);
    let hardware = if has_ray_query(&gpu) {
        TraceEngine::Hardware
    } else {
        TraceEngine::Software
    };
    assert_eq!(RayTracing::Auto.resolve(&gpu.device), hardware);
    assert_eq!(RayTracing::Hardware.resolve(&gpu.device), hardware);
}

#[test]
fn hardware_matches_software_with_instances_mirrors_and_hidden_models() {
    let gpu = gpu_or_skip!();
    let (scene, camera) = instanced_scene();
    let setup = Setup {
        samples: 16,
        ..Setup::default()
    };
    assert_backends_agree("rq-instances", &gpu, &scene, &camera, &setup, None);
}

#[test]
fn hardware_matches_software_on_a_lit_scene_with_glass_and_metal() {
    let gpu = gpu_or_skip!();
    let mut scene = Scene::new();
    // A floor wider than one chunk, so rays cross chunk boundaries and chunks that are empty in between.
    fill(&mut scene, IVec3::new(-40, 0, -40), IVec3::new(40, 0, 40), id(8));
    fill(&mut scene, IVec3::new(-5, 1, -1), IVec3::new(-3, 3, 1), id(1));
    fill(&mut scene, IVec3::new(-1, 1, -1), IVec3::new(1, 3, 1), id(30));
    fill(&mut scene, IVec3::new(30, 1, 30), IVec3::new(33, 6, 33), id(37));
    shade(
        &mut scene,
        1,
        SurfaceConstants {
            transmission: 1.0,
            roughness: 0.0,
            ..SurfaceConstants::MATTE
        },
    );
    shade(
        &mut scene,
        30,
        SurfaceConstants {
            metallic: 1.0,
            roughness: 0.15,
            ..SurfaceConstants::MATTE
        },
    );
    let camera = Camera::looking_at(Vec3::new(2.0, 8.0, 16.0), Vec3::new(0.0, 1.5, 0.0));
    let setup = Setup {
        ground: Ground::Studio,
        samples: 32,
        ..Setup::default()
    };
    assert_backends_agree("rq-lit", &gpu, &scene, &camera, &setup, None);
}

#[test]
fn hardware_matches_software_in_the_styles() {
    let gpu = gpu_or_skip!();
    let (scene, camera) = showpiece();
    for (name, style) in [("toon", RenderStyle::Toon), ("wire", RenderStyle::Wire)] {
        let setup = Setup {
            ground: Ground::Studio,
            samples: 4,
            style,
            ..Setup::default()
        };
        assert_backends_agree(&format!("rq-{name}"), &gpu, &scene, &camera, &setup, None);
    }
}

#[test]
fn hardware_follows_the_scene_when_it_changes() {
    let gpu = gpu_or_skip!();
    let (before, camera) = showpiece();
    // A new chunk (a cube far from the others) and a Model that appears: the structures must be rebuilt.
    let (mut after, _) = showpiece();
    fill(&mut after, IVec3::new(40, 1, 40), IVec3::new(44, 5, 44), id(37));
    apply(
        &mut after,
        &Command::NewModel {
            parent: NodeId::ROOT,
            name: "Another".to_owned(),
        },
    )
    .unwrap();
    let another = after.node(NodeId::ROOT).unwrap().children()[0];
    fill_model(&mut after, another, IVec3::new(8, 1, -2), IVec3::new(10, 3, 0), id(8));
    let setup = Setup {
        ground: Ground::Studio,
        samples: 8,
        ..Setup::default()
    };
    assert_backends_agree("rq-rebuild", &gpu, &after, &camera, &setup, Some(&before));
}

/// `cargo test -p rustium-render --test pathtracer -- --ignored --nocapture benchmark`: times both traversals on a
/// larger scene (a field of towers over a wide floor) and prints milliseconds per sample.
#[test]
#[ignore = "benchmark, run on demand"]
fn benchmark_software_against_hardware() {
    let gpu = gpu_or_skip!();
    if !has_ray_query(&gpu) {
        eprintln!("no ray query on this adapter, skipping");
        return;
    }
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(-96, 0, -96), IVec3::new(96, 0, 96), id(8));
    for tower in 0..120_i32 {
        let x = (tower * 37) % 170 - 85;
        let z = (tower * 53) % 170 - 85;
        let height = 4 + (tower * 7) % 28;
        fill(
            &mut scene,
            IVec3::new(x, 1, z),
            IVec3::new(x + 2, height, z + 2),
            id(37),
        );
    }
    let camera = Camera::looking_at(Vec3::new(40.0, 50.0, 110.0), Vec3::new(0.0, 6.0, 0.0));
    let buffers = MaterialBuffers::new(&gpu.device);
    buffers.write_colors(&gpu.queue, scene.palette(), scene.material_graphs());
    let frame = TraceFrame {
        inv_view_proj: camera.view_proj.inverse().to_cols_array_2d(),
        size: (SIZE * 2, SIZE * 2),
        samples: 32,
        bounces: 5,
        sun_turn_degrees: 135.0,
        sun_height_degrees: 45.0,
        sky: Sky::Clear,
        ground: Ground::Studio,
        transparent: false,
        region: None,
        running: true,
        frame_rect: [0.0; 4],
        exposure: EXPOSURE,
        tonemapper: rustium_render::Tonemapper::default(),
        white_balance_kelvin: rustium_render::NEUTRAL_KELVIN,
        bloom: 0.0,
        env_intensity: 1.0,
        env_rotation_degrees: 0.0,
        projection: rustium_render::Projection::default(),
        style: RenderStyle::Traced,
        denoise: false,
        lens: None,
        pass: RenderPass::Beauty,
    };
    for (name, mode) in [("software", RayTracing::Software), ("hardware", RayTracing::Hardware)] {
        let mut tracer = PathTracer::new(&gpu.device, &buffers, wgpu::TextureFormat::Rgba8UnormSrgb, mode);
        tracer
            .set_materials(&gpu.device, &gpu.queue, scene.material_graphs())
            .unwrap();
        let started = std::time::Instant::now();
        tracer.upload_scene(&gpu.device, &gpu.queue, &scene);
        gpu.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let upload = started.elapsed().as_secs_f64() * 1000.0;
        // The first render compiles the pipeline's code on first use; time the second one.
        let _ = tracer
            .render_to_image(&gpu.device, &gpu.queue, &frame, |_| true)
            .unwrap();
        let started = std::time::Instant::now();
        let _ = tracer
            .render_to_image(&gpu.device, &gpu.queue, &frame, |_| true)
            .unwrap();
        let per_sample = started.elapsed().as_secs_f64() * 1000.0 / f64::from(frame.samples);
        eprintln!(
            "{name}: upload and build {upload:.1} ms, {per_sample:.1} ms per sample at {}x{}",
            SIZE * 2,
            SIZE * 2
        );
    }
}

/// Gives Color `color` a Material that is transparent haze: no reflection, `density` per voxel, `scattering` as albedo.
fn make_haze(scene: &mut Scene, color: u8, density: f32, scattering: [f32; 3]) -> u32 {
    shade(
        scene,
        color,
        SurfaceConstants {
            transmission: 1.0,
            roughness: 0.0,
            ior: 1.0,
            ..SurfaceConstants::MATTE
        },
    );
    let index = u32::try_from(scene.material_graphs().len()).unwrap() - 1;
    let add = Command::EditMaterial {
        index,
        edit: GraphEdit::AddNode {
            kind: GraphNodeKind::VolumeOutput,
            position: [0.0, 0.0],
        },
    };
    apply(scene, &add).unwrap();
    let node = scene.material_graphs()[index as usize].volume_output().unwrap().id;
    for (input, value) in [(0, InputValue::Float(density)), (1, InputValue::Color(scattering))] {
        let set = Command::EditMaterial {
            index,
            edit: GraphEdit::SetInput { node, input, value },
        };
        apply(scene, &set).unwrap();
    }
    index
}

/// Like [`make_haze`] with the Henyey-Greenstein asymmetry `anisotropy`.
fn make_haze_anisotropic(scene: &mut Scene, color: u8, density: f32, anisotropy: f32) {
    let index = make_haze(scene, color, density, [1.0, 1.0, 1.0]);
    let node = scene.material_graphs()[index as usize].volume_output().unwrap().id;
    let set = Command::EditMaterial {
        index,
        edit: GraphEdit::SetInput {
            node,
            input: 2,
            value: InputValue::Float(anisotropy),
        },
    };
    apply(scene, &set).unwrap();
}

fn bright_setup() -> Setup {
    Setup {
        sky: Sky::Clear,
        ground: Ground::None,
        sun_height: 45.0,
        samples: 48,
        ..Setup::default()
    }
}

fn box_camera() -> Camera {
    Camera::looking_at(Vec3::new(0.0, 4.0, 18.0), Vec3::new(0.0, 3.0, 0.0))
}

#[test]
fn a_glass_box_refracts_and_stays_plausibly_bright() {
    let gpu = gpu_or_skip!();
    let camera = box_camera();
    let setup = Setup {
        ground: Ground::Studio,
        ..bright_setup()
    };
    let build = |transmission: f32| {
        let mut scene = Scene::new();
        fill(&mut scene, IVec3::new(-3, 1, -3), IVec3::new(3, 6, 3), id(1));
        shade(
            &mut scene,
            1,
            SurfaceConstants {
                transmission,
                roughness: 0.0,
                ..SurfaceConstants::MATTE
            },
        );
        scene
    };
    let glass = render(&gpu, &build(1.0), &camera, &setup);
    dump("glass-box", &glass);
    let opaque = render(&gpu, &build(0.0), &camera, &setup);
    let empty = render(&gpu, &Scene::new(), &camera, &setup);
    let centre = camera.pixel(Vec3::new(0.0, 3.5, 3.5));
    let (through, solid, open) = (
        area_luminance(&glass, centre),
        area_luminance(&opaque, centre),
        area_luminance(&empty, centre),
    );
    assert!(
        (through - solid).abs() > 0.05 * open.max(solid),
        "glass {through} differs from opaque {solid}"
    );
    assert!(
        through > 0.05 * open && through < 3.0 * open.max(0.2),
        "glass {through} against open view {open}"
    );
    assert!(glass.rgba.iter().all(|value| value.is_finite()));
}

#[test]
fn glass_voxels_of_one_material_have_no_faces_between_them() {
    let gpu = gpu_or_skip!();
    let camera = box_camera();
    let setup = Setup {
        ground: Ground::Studio,
        ..bright_setup()
    };
    let build = |split: bool| {
        let mut scene = Scene::new();
        fill(&mut scene, IVec3::new(-3, 1, -3), IVec3::new(3, 6, 3), id(1));
        if split {
            fill(&mut scene, IVec3::new(-3, 1, -3), IVec3::new(3, 6, 0), id(2));
        }
        shade(
            &mut scene,
            1,
            SurfaceConstants {
                transmission: 1.0,
                roughness: 0.0,
                ..SurfaceConstants::MATTE
            },
        );
        let graph = u32::try_from(scene.material_graphs().len()).unwrap() - 1;
        apply(&mut scene, &Command::AssignGraph { id: id(2), graph }).unwrap();
        scene
    };
    let whole = render(&gpu, &build(false), &camera, &setup);
    let split = render(&gpu, &build(true), &camera, &setup);
    let centre = camera.pixel(Vec3::new(0.0, 3.5, 3.5));
    let (a, b) = (area_luminance(&whole, centre), area_luminance(&split, centre));
    // The two Colors have their own tints, so allow for that.
    assert!(b > a * 0.6 && b < a * 1.6, "split {b} against whole {a}");
}

#[test]
fn a_haze_box_dims_what_is_behind_it() {
    let gpu = gpu_or_skip!();
    let camera = box_camera();
    let setup = bright_setup();
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(-3, 1, -3), IVec3::new(3, 6, 3), id(1));
    // Pure absorption: the box takes light away and adds none.
    make_haze(&mut scene, 1, 0.5, [0.0, 0.0, 0.0]);
    let hazy = render(&gpu, &scene, &camera, &setup);
    dump("haze-box", &hazy);
    let clear = render(&gpu, &Scene::new(), &camera, &setup);
    let centre = camera.pixel(Vec3::new(0.0, 3.5, 0.0));
    let (dim, open) = (area_luminance(&hazy, centre), area_luminance(&clear, centre));
    // Seven voxels of density 0.5 transmit exp(-3.5), about 3 percent.
    assert!(dim < open * 0.25, "haze {dim} against open sky {open}");
    assert!(hazy.rgba.iter().all(|value| value.is_finite()));
}

#[test]
fn scattering_haze_changes_the_view_through_it() {
    let gpu = gpu_or_skip!();
    let camera = box_camera();
    let setup = Setup {
        ground: Ground::Studio,
        ..bright_setup()
    };
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(-3, 1, -3), IVec3::new(3, 6, 3), id(1));
    make_haze(&mut scene, 1, 0.4, [0.9, 0.95, 1.0]);
    let foggy = render(&gpu, &scene, &camera, &setup);
    dump("fog-box", &foggy);
    let empty = render(&gpu, &Scene::new(), &camera, &setup);
    let spot = camera.pixel(Vec3::new(0.0, 3.0, 0.0));
    let (in_fog, open) = (area_luminance(&foggy, spot), area_luminance(&empty, spot));
    assert!(
        (in_fog - open).abs() > 0.05 * open,
        "fog {in_fog} changes the view {open}"
    );
    assert!(foggy.rgba.iter().all(|value| value.is_finite()));
}

#[test]
fn a_material_that_does_not_cast_shadows_leaves_the_floor_lit() {
    let gpu = gpu_or_skip!();
    let camera = Camera::looking_at(Vec3::new(14.0, 14.0, 20.0), Vec3::new(0.0, 2.0, 0.0));
    let setup = Setup {
        ground: Ground::Studio,
        sun_height: 40.0,
        samples: 48,
        ..bright_setup()
    };
    let build = |casts: bool| {
        let mut scene = Scene::new();
        fill(&mut scene, IVec3::new(-12, 0, -12), IVec3::new(12, 0, 12), id(3));
        fill(&mut scene, IVec3::new(-2, 1, -2), IVec3::new(1, 4, 1), id(37));
        shade(&mut scene, 37, SurfaceConstants::MATTE);
        let index = u32::try_from(scene.material_graphs().len()).unwrap() - 1;
        let command = Command::SetCastsShadow {
            index,
            casts_shadow: casts,
        };
        apply(&mut scene, &command).unwrap();
        scene
    };
    let shadowed_spot = camera.pixel(Vec3::new(-4.0, 1.0, 3.0));
    let lit_spot = camera.pixel(Vec3::new(5.0, 1.0, 5.0));
    let with = render(&gpu, &build(true), &camera, &setup);
    let without = render(&gpu, &build(false), &camera, &setup);
    assert!(luminance(&with, shadowed_spot) * 1.5 < luminance(&with, lit_spot));
    dump("noshadow-with", &with);
    dump("noshadow-without", &without);
    let (dark, light) = (luminance(&without, shadowed_spot), luminance(&without, lit_spot));
    assert!(
        dark > light * 0.8,
        "without a shadow the floor stays lit: {dark} against {light}"
    );
}

#[test]
fn glass_lets_part_of_the_sun_through_to_the_floor() {
    let gpu = gpu_or_skip!();
    let camera = Camera::looking_at(Vec3::new(14.0, 14.0, 20.0), Vec3::new(0.0, 2.0, 0.0));
    let setup = Setup {
        ground: Ground::Studio,
        sun_height: 40.0,
        samples: 48,
        ..bright_setup()
    };
    let build = |transmission: f32| {
        let mut scene = Scene::new();
        fill(&mut scene, IVec3::new(-12, 0, -12), IVec3::new(12, 0, 12), id(3));
        fill(&mut scene, IVec3::new(-2, 1, -2), IVec3::new(1, 4, 1), id(37));
        shade(
            &mut scene,
            37,
            SurfaceConstants {
                transmission,
                roughness: 0.0,
                ..SurfaceConstants::MATTE
            },
        );
        scene
    };
    let shadowed_spot = camera.pixel(Vec3::new(-4.0, 1.0, 3.0));
    let lit_spot = camera.pixel(Vec3::new(5.0, 1.0, 5.0));
    let opaque = render(&gpu, &build(0.0), &camera, &setup);
    let glass = render(&gpu, &build(1.0), &camera, &setup);
    dump("glass-shadow", &glass);
    let (dark, light) = (luminance(&opaque, shadowed_spot), luminance(&opaque, lit_spot));
    assert!(
        dark * 1.5 < light,
        "an opaque block shadows the floor: {dark} against {light}"
    );
    let (dim, light) = (area_luminance(&glass, shadowed_spot), area_luminance(&glass, lit_spot));
    assert!(
        dim > light * 0.45 && dim > dark * 1.5,
        "the shadow of clear glass is light: {dim} against {light} (opaque {dark})"
    );
    assert_backends_agree("glass-shadow", &gpu, &build(1.0), &camera, &setup, None);
}

#[test]
fn an_opaque_material_with_an_empty_volume_output_still_casts_a_shadow() {
    let gpu = gpu_or_skip!();
    let camera = Camera::looking_at(Vec3::new(14.0, 14.0, 20.0), Vec3::new(0.0, 2.0, 0.0));
    let setup = Setup {
        ground: Ground::Studio,
        sun_height: 40.0,
        samples: 48,
        ..bright_setup()
    };
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(-12, 0, -12), IVec3::new(12, 0, 12), id(3));
    fill(&mut scene, IVec3::new(-2, 1, -2), IVec3::new(1, 4, 1), id(37));
    shade(&mut scene, 37, SurfaceConstants::MATTE);
    let index = u32::try_from(scene.material_graphs().len()).unwrap() - 1;
    let add = Command::EditMaterial {
        index,
        edit: GraphEdit::AddNode {
            kind: GraphNodeKind::VolumeOutput,
            position: [0.0, 0.0],
        },
    };
    apply(&mut scene, &add).unwrap();
    let image = render(&gpu, &scene, &camera, &setup);
    dump("volume-zero-shadow", &image);
    let shadowed_spot = camera.pixel(Vec3::new(-4.0, 1.0, 3.0));
    let lit_spot = camera.pixel(Vec3::new(5.0, 1.0, 5.0));
    assert!(
        luminance(&image, shadowed_spot) * 1.5 < luminance(&image, lit_spot),
        "an opaque voxel with a zero-density Volume output blocks the sun"
    );
}

#[test]
fn hardware_matches_software_with_haze_and_shadow_free_glass() {
    let gpu = gpu_or_skip!();
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(-40, 0, -40), IVec3::new(40, 0, 40), id(8));
    fill(&mut scene, IVec3::new(-3, 1, -3), IVec3::new(3, 5, 3), id(1));
    fill(&mut scene, IVec3::new(30, 1, 30), IVec3::new(33, 6, 33), id(2));
    make_haze(&mut scene, 1, 0.3, [0.9, 0.95, 1.0]);
    shade(
        &mut scene,
        2,
        SurfaceConstants {
            transmission: 1.0,
            roughness: 0.0,
            ..SurfaceConstants::MATTE
        },
    );
    let glass = u32::try_from(scene.material_graphs().len()).unwrap() - 1;
    let command = Command::SetCastsShadow {
        index: glass,
        casts_shadow: false,
    };
    apply(&mut scene, &command).unwrap();
    let camera = Camera::looking_at(Vec3::new(8.0, 9.0, 18.0), Vec3::new(0.0, 2.0, 0.0));
    let setup = Setup {
        ground: Ground::Studio,
        samples: 16,
        ..Setup::default()
    };
    assert_backends_agree("rq-haze", &gpu, &scene, &camera, &setup, None);
}

#[test]
fn glass_resting_on_the_ground_shows_the_studio_floor_through_it() {
    let gpu = gpu_or_skip!();
    // Looking down at a glass block that stands on the floor: the rays leave through the bottom face right at the
    // ground plane and must meet the floor there, not fall through to the sky below the horizon.
    let camera = Camera::looking_at(Vec3::new(0.0, 22.0, 9.0), Vec3::new(0.0, 0.0, 0.0));
    let setup = Setup {
        ground: Ground::Studio,
        sun_height: 60.0,
        samples: 64,
        ..bright_setup()
    };
    let build = |with_glass: bool| {
        let mut scene = Scene::new();
        // A far floor voxel keeps the Scene non-empty; the glass block stands on the ground plane.
        fill(&mut scene, IVec3::new(8, 0, 8), IVec3::new(8, 0, 8), id(3));
        if with_glass {
            fill(&mut scene, IVec3::new(-2, 0, -2), IVec3::new(1, 2, 1), id(1));
            shade(
                &mut scene,
                1,
                SurfaceConstants {
                    transmission: 1.0,
                    roughness: 0.0,
                    ..SurfaceConstants::MATTE
                },
            );
            let index = u32::try_from(scene.material_graphs().len()).unwrap() - 1;
            apply(
                &mut scene,
                &Command::SetCastsShadow {
                    index,
                    casts_shadow: false,
                },
            )
            .unwrap();
        }
        scene
    };
    let spot = camera.pixel(Vec3::new(0.0, 3.0, 0.0));
    let glass = render(&gpu, &build(true), &camera, &setup);
    let bare = render(&gpu, &build(false), &camera, &setup);
    dump("glass-on-ground", &glass);
    let (through, open) = (area_luminance(&glass, spot), area_luminance(&bare, spot));
    assert!(
        through > open * 0.6,
        "the floor seen through grounded glass ({through}) is about as bright as the bare floor ({open})"
    );
    // The sky below the horizon is blue; the studio floor is neutral.
    let [r, _, b] = rgb(&glass, spot);
    assert!(r > b * 0.9, "no blue sky shows through the floor: r {r}, b {b}");
}

/// A tracer with the showpiece Scene uploaded, and a target to draw into.
fn showpiece_tracer(gpu: &Gpu, size: (u32, u32)) -> (PathTracer, wgpu::TextureView, Camera) {
    let (scene, camera) = showpiece();
    let buffers = MaterialBuffers::new(&gpu.device);
    buffers.write_colors(&gpu.queue, scene.palette(), scene.material_graphs());
    let mut tracer = PathTracer::new(
        &gpu.device,
        &buffers,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        RayTracing::Software,
    );
    tracer
        .set_materials(&gpu.device, &gpu.queue, scene.material_graphs())
        .unwrap();
    tracer.upload_scene(&gpu.device, &gpu.queue, &scene);
    tracer.set_time_budget(false);
    let target = gpu
        .device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("test target"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default());
    (tracer, target, camera)
}

fn showpiece_frame(camera: &Camera, size: (u32, u32)) -> TraceFrame {
    TraceFrame {
        inv_view_proj: camera.view_proj.inverse().to_cols_array_2d(),
        size,
        samples: 8,
        bounces: 4,
        sun_turn_degrees: 135.0,
        sun_height_degrees: 45.0,
        sky: Sky::Clear,
        ground: Ground::Studio,
        transparent: false,
        region: None,
        running: true,
        frame_rect: [0.0, 0.0, size.0 as f32, size.1 as f32],
        exposure: EXPOSURE,
        tonemapper: rustium_render::Tonemapper::default(),
        white_balance_kelvin: rustium_render::NEUTRAL_KELVIN,
        bloom: 0.0,
        env_intensity: 1.0,
        env_rotation_degrees: 0.0,
        projection: rustium_render::Projection::default(),
        style: RenderStyle::Traced,
        denoise: false,
        lens: None,
        pass: RenderPass::Beauty,
    }
}

/// Encodes frames until the tracer has `frame.samples` samples and reads the picture back.
fn run_to_target(gpu: &Gpu, tracer: &mut PathTracer, target: &wgpu::TextureView, frame: &TraceFrame) -> TraceImage {
    for _ in 0..1000 {
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("test") });
        tracer.encode(&gpu.device, &gpu.queue, &mut encoder, target, frame);
        gpu.queue.submit(std::iter::once(encoder.finish()));
        if tracer.progress().samples >= frame.samples {
            break;
        }
    }
    tracer.read_image(&gpu.device, &gpu.queue).unwrap()
}

#[test]
fn the_render_region_keeps_the_picture_outside_it() {
    let gpu = gpu_or_skip!();
    let (mut tracer, target, camera) = showpiece_tracer(&gpu, (SIZE, SIZE));
    let frame = showpiece_frame(&camera, (SIZE, SIZE));
    let (left, right) = ((SIZE / 4, SIZE / 2), (SIZE * 3 / 4, SIZE / 2));
    // A new picture rendered in the left half only: the right half has nothing yet.
    let left_half = TraceFrame {
        region: Some([0, 0, SIZE / 2, SIZE]),
        ..frame
    };
    let first = run_to_target(&gpu, &mut tracer, &target, &left_half);
    dump("region-left", &first);
    assert!(luminance(&first, left) > 0.0);
    assert!(luminance(&first, right) < 1e-6, "nothing was traced outside the region");
    // Moving only the region to the right half keeps the left half and traces the right half.
    let right_half = TraceFrame {
        region: Some([SIZE / 2, 0, SIZE, SIZE]),
        ..frame
    };
    let second = run_to_target(&gpu, &mut tracer, &target, &right_half);
    dump("region-right", &second);
    assert_eq!(
        rgb(&first, left),
        rgb(&second, left),
        "pixels outside the region keep the earlier picture"
    );
    assert!(luminance(&second, right) > 0.0, "the new region is traced");
    // Changing the view restarts only the region too: what lies outside stays on screen, dimmed by the interface.
    let moved = TraceFrame {
        sun_height_degrees: 20.0,
        ..right_half
    };
    let third = run_to_target(&gpu, &mut tracer, &target, &moved);
    assert_eq!(
        rgb(&second, left),
        rgb(&third, left),
        "outside the region nothing is touched"
    );
    assert!(
        (luminance(&second, right) - luminance(&third, right)).abs() > 1e-4,
        "the region follows the new sun"
    );
}

#[test]
fn a_banded_sweep_covers_every_row() {
    let gpu = gpu_or_skip!();
    // 300 rows do not fit the first band, so one sample takes several frames.
    let (mut tracer, target, camera) = showpiece_tracer(&gpu, (64, 300));
    tracer.set_time_budget(true);
    let frame = TraceFrame {
        samples: 1,
        ..showpiece_frame(&camera, (64, 300))
    };
    let mut frames = 0;
    while tracer.progress().samples < 1 {
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("test") });
        tracer.encode(&gpu.device, &gpu.queue, &mut encoder, &target, &frame);
        gpu.queue.submit(std::iter::once(encoder.finish()));
        frames += 1;
        assert!(frames < 100, "the sweep ends");
    }
    assert!(frames >= 2, "took {frames} frames");
    let image = tracer.read_image(&gpu.device, &gpu.queue).unwrap();
    assert!(luminance(&image, (32, 2)) > 0.0 && luminance(&image, (32, 297)) > 0.0);
    assert!(image.rgba.iter().all(|value| value.is_finite()));
}

#[test]
fn an_image_bigger_than_the_budget_is_refused() {
    let gpu = gpu_or_skip!();
    assert!(rustium_render::check_image_size(&gpu.device, (1920, 1080)).is_ok());
    let error = rustium_render::check_image_size(&gpu.device, (u32::MAX, 16)).unwrap_err();
    assert!(matches!(error, rustium_render::Error::ImageTooLarge { .. }));
    let (_, max_bytes) = rustium_render::trace_image_limits(&gpu.device);
    let side = u32::try_from((max_bytes / 112).isqrt() + 64).unwrap();
    assert!(rustium_render::trace_image_bytes((side, side)) > max_bytes);
    assert!(rustium_render::check_image_size(&gpu.device, (side, side)).is_err());
}

#[test]
fn clay_draws_glass_as_a_solid_that_casts_a_shadow() {
    let gpu = gpu_or_skip!();
    let camera = Camera::looking_at(Vec3::new(14.0, 14.0, 20.0), Vec3::new(0.0, 2.0, 0.0));
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(-12, 0, -12), IVec3::new(12, 0, 12), id(3));
    fill(&mut scene, IVec3::new(-2, 1, -2), IVec3::new(1, 4, 1), id(1));
    shade(
        &mut scene,
        1,
        SurfaceConstants {
            transmission: 1.0,
            roughness: 0.0,
            ..SurfaceConstants::MATTE
        },
    );
    let index = u32::try_from(scene.material_graphs().len()).unwrap() - 1;
    apply(
        &mut scene,
        &Command::SetCastsShadow {
            index,
            casts_shadow: false,
        },
    )
    .unwrap();
    let shadowed_spot = camera.pixel(Vec3::new(-4.0, 1.0, 3.0));
    let lit_spot = camera.pixel(Vec3::new(5.0, 1.0, 5.0));
    let setup = Setup {
        ground: Ground::Studio,
        sun_height: 40.0,
        samples: 48,
        ..bright_setup()
    };
    let traced = render(&gpu, &scene, &camera, &setup);
    let clay = render(
        &gpu,
        &scene,
        &camera,
        &Setup {
            style: RenderStyle::Clay,
            ..setup
        },
    );
    dump("clay-glass-shadow", &clay);
    assert!(
        luminance(&traced, shadowed_spot) > luminance(&traced, lit_spot) * 0.8,
        "traced glass that casts no shadow leaves the floor lit"
    );
    assert!(
        luminance(&clay, shadowed_spot) * 1.5 < luminance(&clay, lit_spot),
        "clay makes the glass solid, so it shades the floor like any other block"
    );
}

#[test]
fn the_depth_pass_spans_the_models_from_near_to_far() {
    let gpu = gpu_or_skip!();
    let (scene, camera) = showpiece();
    let depth = render(
        &gpu,
        &scene,
        &camera,
        &Setup {
            samples: 6,
            pass: RenderPass::Depth,
            ground: Ground::Studio,
            ..Setup::default()
        },
    );
    let near = luminance(&depth, camera.pixel(Vec3::new(9.0, 0.0, 9.0)));
    let far = luminance(&depth, camera.pixel(Vec3::new(-9.0, 0.0, -9.0)));
    assert!((0.0..=1.0).contains(&near) && (0.0..=1.0).contains(&far));
    assert!(
        near > far + 0.3,
        "the near floor corner ({near}) is much brighter than the far one ({far}): the range spans the Models"
    );
}

/// Size of the images of the interactive preview tests: taller than the first band of a sweep, so a changed view
/// cannot be traced in one frame.
const PREVIEW_SIZE: u32 = 256;

fn preview_frame(camera: &Camera, samples: u32) -> TraceFrame {
    TraceFrame {
        inv_view_proj: camera.view_proj.inverse().to_cols_array_2d(),
        size: (PREVIEW_SIZE, PREVIEW_SIZE),
        samples,
        bounces: 3,
        sun_turn_degrees: 135.0,
        sun_height_degrees: 45.0,
        sky: Sky::Clear,
        ground: Ground::None,
        transparent: false,
        region: None,
        running: true,
        frame_rect: [0.0, 0.0, PREVIEW_SIZE as f32, PREVIEW_SIZE as f32],
        exposure: EXPOSURE,
        tonemapper: rustium_render::Tonemapper::default(),
        white_balance_kelvin: rustium_render::NEUTRAL_KELVIN,
        bloom: 0.0,
        env_intensity: 1.0,
        env_rotation_degrees: 0.0,
        projection: rustium_render::Projection::default(),
        style: RenderStyle::Traced,
        denoise: true,
        lens: None,
        pass: RenderPass::Beauty,
    }
}

/// The display brightness of every pixel the tracer drew into `target`.
fn picture_of(gpu: &Gpu, target: &wgpu::Texture) -> Vec<f32> {
    let row_bytes = PREVIEW_SIZE * 4;
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test readback"),
        size: u64::from(row_bytes * PREVIEW_SIZE),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("test") });
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row_bytes),
                rows_per_image: Some(PREVIEW_SIZE),
            },
        },
        wgpu::Extent3d {
            width: PREVIEW_SIZE,
            height: PREVIEW_SIZE,
            depth_or_array_layers: 1,
        },
    );
    gpu.queue.submit(std::iter::once(encoder.finish()));
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| result.unwrap());
    gpu.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = slice.get_mapped_range().unwrap();
    let mut picture = Vec::new();
    for pixel in data.as_chunks::<4>().0 {
        picture.push((f32::from(pixel[0]) + f32::from(pixel[1]) + f32::from(pixel[2])) / (3.0 * 255.0));
    }
    picture
}

/// Mean absolute difference of two pictures within one horizontal third.
fn third_distance(a: &[f32], b: &[f32], third: usize) -> f32 {
    let size = (PREVIEW_SIZE * PREVIEW_SIZE) as usize;
    let range = third * size / 3..(third + 1) * size / 3;
    let total: f32 = a[range.clone()]
        .iter()
        .zip(&b[range.clone()])
        .map(|(a, b)| (a - b).abs())
        .sum();
    total / range.len() as f32
}

fn preview_target(gpu: &Gpu) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test target"),
        size: wgpu::Extent3d {
            width: PREVIEW_SIZE,
            height: PREVIEW_SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

fn encode_frame(gpu: &Gpu, tracer: &mut PathTracer, target: &wgpu::Texture, frame: &TraceFrame) {
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("test") });
    tracer.encode(&gpu.device, &gpu.queue, &mut encoder, &view, frame);
    gpu.queue.submit(std::iter::once(encoder.finish()));
}

#[test]
fn a_changed_view_never_shows_the_old_one_in_part_of_the_picture() {
    let Some(gpu) = gpu() else {
        eprintln!("no GPU adapter: skipped");
        return;
    };
    let (scene, _) = showpiece();
    // Looking down at the floor, then at the sky: every third of the picture differs clearly from the view of the cubes
    // and the floor.
    let camera_a = Camera::looking_at(Vec3::new(0.0, 30.0, 2.0), Vec3::new(0.0, 0.0, 0.0));
    let camera_b = Camera::looking_at(Vec3::new(14.0, 14.0, 20.0), Vec3::new(14.0, 60.0, -30.0));
    let buffers = MaterialBuffers::new(&gpu.device);
    buffers.write_colors(&gpu.queue, scene.palette(), scene.material_graphs());
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let new_tracer = || {
        let mut tracer = PathTracer::new(&gpu.device, &buffers, format, RayTracing::Software);
        tracer
            .set_materials(&gpu.device, &gpu.queue, scene.material_graphs())
            .unwrap();
        tracer.upload_scene(&gpu.device, &gpu.queue, &scene);
        tracer
    };

    // What the view B looks like when the whole picture is traced at once.
    let mut reference = new_tracer();
    reference.set_time_budget(false);
    let target = preview_target(&gpu);
    encode_frame(&gpu, &mut reference, &target, &preview_frame(&camera_b, 1));
    let wanted = picture_of(&gpu, &target);

    let mut tracer = new_tracer();
    let frame_a = preview_frame(&camera_a, 4);
    for _ in 0..40 {
        encode_frame(&gpu, &mut tracer, &target, &frame_a);
        if tracer.progress().samples >= 1 {
            break;
        }
    }
    let old = picture_of(&gpu, &target);
    for third in 0..3 {
        assert!(
            third_distance(&old, &wanted, third) > 0.05,
            "the two views must differ in third {third}"
        );
    }

    // Every frame after the camera moved, until the first sample of the new view is complete, shows view B all over.
    let frame_b = preview_frame(&camera_b, 4);
    for step in 0..40 {
        encode_frame(&gpu, &mut tracer, &target, &frame_b);
        let shown = picture_of(&gpu, &target);
        for third in 0..3 {
            assert!(
                third_distance(&shown, &wanted, third) < third_distance(&shown, &old, third),
                "frame {step}: third {third} still shows the old view"
            );
        }
        if tracer.progress().samples >= 1 {
            break;
        }
    }
    assert!(
        tracer.progress().samples >= 1,
        "the first sample of the new view completes"
    );
}

/// Save image, the Shot queue and turntables trace with a snapshot of the material buffers; the copy must be valid.
#[test]
fn snapshotting_the_material_buffers_raises_no_validation_error() {
    let Some(gpu) = gpu() else {
        eprintln!("no GPU adapter; skipped");
        return;
    };
    let buffers = MaterialBuffers::new(&gpu.device);
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let _copy = buffers.snapshot(&gpu.device, &gpu.queue);
    let error = pollster::block_on(scope.pop());
    assert!(error.is_none(), "{error:?}");
}

/// Root-mean-square difference of two renders of the same size, over the clamped linear RGB.
fn rmse(a: &TraceImage, b: &TraceImage) -> f64 {
    assert_eq!(
        (a.width, a.height),
        (b.width, b.height),
        "images must have the same size"
    );
    let sum: f64 = a
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.rgba.as_chunks::<4>().0.iter())
        .flat_map(|(x, y)| (0..3).map(move |c| f64::from(x[c].clamp(0.0, 8.0) - y[c].clamp(0.0, 8.0))))
        .map(|d| d * d)
        .sum();
    (sum / (f64::from(a.width) * f64::from(a.height) * 3.0)).sqrt()
}

#[test]
fn rmse_is_zero_for_equal_images_and_grows_with_the_difference() {
    let image = |value: f32| TraceImage {
        width: 2,
        height: 2,
        samples: 1,
        rgba: vec![value; 16],
        display_ready: false,
        tonemapper: rustium_render::Tonemapper::default(),
        white_balance_kelvin: rustium_render::NEUTRAL_KELVIN,
        bloom: 0.0,
    };
    assert_eq!(rmse(&image(0.5), &image(0.5)), 0.0);
    assert!((rmse(&image(0.5), &image(0.75)) - 0.25).abs() < 1e-6);
    assert!(rmse(&image(0.0), &image(1.0)) > rmse(&image(0.0), &image(0.5)));
}

/// The harness the renderer work is measured with: the error against a long reference run shrinks as samples grow.
/// Prints the numbers (`cargo test -p rustium-render --test pathtracer convergence -- --nocapture`).
#[test]
fn convergence_error_shrinks_with_samples() {
    let gpu = gpu_or_skip!();
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(-12, 0, -12), IVec3::new(12, 0, 12), id(3));
    fill(&mut scene, IVec3::new(-2, 1, -2), IVec3::new(1, 4, 1), id(37));
    let camera = Camera::looking_at(Vec3::new(14.0, 14.0, 20.0), Vec3::new(0.0, 2.0, 0.0));
    let setup = |samples| Setup {
        sky: Sky::Clear,
        ground: Ground::Studio,
        sun_height: 40.0,
        samples,
        ..Setup::default()
    };
    let reference = render(&gpu, &scene, &camera, &setup(1024));
    let mut previous = f64::INFINITY;
    for samples in [4, 16, 64] {
        let error = rmse(&render(&gpu, &scene, &camera, &setup(samples)), &reference);
        eprintln!("{samples:>4} spp: rmse {error:.5}");
        assert!(
            error < previous,
            "{samples} spp is not closer to the reference ({error} >= {previous})"
        );
        previous = error;
    }
}

/// A dark box 90° to the right of a camera that looks down -Z, in an otherwise empty (sky-lit) scene.
fn panorama_scene() -> (Scene, Camera, Vec3) {
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(5, 5, -3), IVec3::new(8, 10, 4), id(37));
    let eye = Vec3::new(0.5, 7.5, 0.5);
    (scene, Camera::looking_at(eye, eye + Vec3::NEG_Z), eye)
}

fn column_luminance(image: &TraceImage, fraction: f32) -> f32 {
    let x = ((image.width as f32 * fraction) as u32).min(image.width - 1);
    area_luminance(image, (x, image.height / 2))
}

#[test]
fn panorama_lenses_show_the_world_all_the_way_round() {
    let gpu = gpu_or_skip!();
    let (scene, camera, _) = panorama_scene();
    for projection in [
        rustium_render::Projection::Equirectangular,
        rustium_render::Projection::Cylindrical,
    ] {
        let image = render(
            &gpu,
            &scene,
            &camera,
            &Setup {
                projection,
                samples: 8,
                ..Setup::default()
            },
        );
        dump(&format!("panorama-{projection:?}"), &image);
        // The centre looks forward (down -Z: empty sky). A quarter of the way across, to the right, is the box.
        let forward = column_luminance(&image, 0.5);
        let right = column_luminance(&image, 0.75);
        let left = column_luminance(&image, 0.25);
        let behind = column_luminance(&image, 0.02);
        assert!(
            (right - forward).abs() > 0.05 * forward.max(0.01),
            "{projection:?}: the box at 90 degrees right changes the picture ({right} against {forward})"
        );
        assert!(
            (left - forward).abs() < 0.2 * forward.max(0.01),
            "{projection:?}: the left side is open sky like the front ({left} against {forward})"
        );
        assert!(
            (behind - forward).abs() < 0.3 * forward.max(0.01),
            "{projection:?}: straight behind is open sky too ({behind} against {forward})"
        );
    }
}

#[test]
fn polygonal_apertures_blur_like_round_ones_but_not_identically() {
    let gpu = gpu_or_skip!();
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(-8, 0, 0), IVec3::new(-3, 19, 0), id(37));
    fill(&mut scene, IVec3::new(3, 0, -30), IVec3::new(8, 19, -30), id(37));
    let eye = Vec3::new(0.0, 8.0, 30.0);
    let camera = Camera::looking_at(eye, Vec3::new(0.0, 8.0, 0.0));
    let shot = |blades| {
        render(
            &gpu,
            &scene,
            &camera,
            &Setup {
                samples: 64,
                lens: Some(ThinLens {
                    eye: eye.to_array(),
                    radius: 3.0,
                    focus_distance: 30.0,
                    blades,
                }),
                ..Setup::default()
            },
        )
    };
    let round = shot(0);
    let triangle = shot(3);
    let mean = |image: &TraceImage| {
        let total: f32 = (0..SIZE)
            .flat_map(|y| (0..SIZE).map(move |x| (x, y)))
            .map(|p| luminance(image, p))
            .sum();
        total / (SIZE * SIZE) as f32
    };
    let (a, b) = (mean(&round), mean(&triangle));
    assert!(
        (a - b).abs() < 0.1 * a,
        "the same light reaches the film: {a} against {b}"
    );
    let difference: f32 = (0..SIZE)
        .flat_map(|y| (0..SIZE).map(move |x| (x, y)))
        .map(|p| (luminance(&round, p) - luminance(&triangle, p)).abs())
        .sum();
    assert!(
        difference > 0.5,
        "a triangular opening blurs differently from a round one ({difference})"
    );
}

/// Pixel integration alone: a box edge against the sky has no path noise, so the error against a long run comes from
/// how well the samples cover each pixel. Prints the numbers (`... edge_antialiasing -- --nocapture`).
#[test]
fn edge_antialiasing_error_shrinks_with_samples() {
    let gpu = gpu_or_skip!();
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(-3, 4, -3), IVec3::new(3, 10, 3), id(37));
    let camera = Camera::looking_at(Vec3::new(9.0, 11.0, 15.0), Vec3::new(0.0, 6.0, 0.0));
    let setup = |samples| Setup {
        samples,
        ..Setup::default()
    };
    let reference = render(&gpu, &scene, &camera, &setup(1024));
    let mut previous = f64::INFINITY;
    for samples in [4, 16, 64] {
        let error = rmse(&render(&gpu, &scene, &camera, &setup(samples)), &reference);
        eprintln!("{samples:>4} spp: edge rmse {error:.6}");
        assert!(error < previous, "{samples} spp is not closer ({error} >= {previous})");
        // PCG measured 0.0092 here at 16 spp; Owen-Sobol 0.0070.
        if samples == 16 {
            assert!(
                error < 0.0082,
                "the stratified sampler keeps its edge over random jitter ({error})"
            );
        }
        previous = error;
    }
}

/// A white metal slab under the open sky (sun below the horizon), seen at 45 degrees, for each roughness. A white
/// metal absorbs nothing, so rough metal must show about as much light as a mirror: single-scattering GGX alone lost
/// up to 59% at full roughness (and the first blurred-mirror version gained 32%); with the multiple-scattering
/// compensation the energy stays within the little the sky's own gradient explains (a wide lobe sees more horizon).
/// Prints the numbers (`... rough_metal -- --nocapture`).
#[test]
fn rough_metal_keeps_the_energy_of_a_mirror() {
    let gpu = gpu_or_skip!();
    let slab = |roughness: f32| {
        let mut scene = Scene::new();
        fill(&mut scene, IVec3::new(-10, 0, -10), IVec3::new(10, 0, 10), id(30));
        apply(
            &mut scene,
            &Command::SetColor {
                id: id(30),
                color: [255, 255, 255],
            },
        )
        .unwrap();
        shade(
            &mut scene,
            30,
            SurfaceConstants {
                metallic: 1.0,
                roughness,
                ..SurfaceConstants::MATTE
            },
        );
        let camera = Camera::looking_at(Vec3::new(0.0, 10.0, 10.0), Vec3::new(0.0, 0.0, 0.0));
        let image = render(
            &gpu,
            &scene,
            &camera,
            &Setup {
                sky: Sky::Clear,
                sun_height: -40.0,
                samples: 128,
                ..Setup::default()
            },
        );
        assert!(image.rgba.iter().all(|value| value.is_finite()));
        area_luminance(&image, camera.pixel(Vec3::new(0.0, 1.0, 0.0)))
    };
    let mirror = slab(0.0);
    for roughness in [0.1, 0.3, 0.5, 0.8, 1.0] {
        let rough = slab(roughness);
        eprintln!(
            "roughness {roughness}: {rough:.4} (mirror {mirror:.4}, ratio {:.3})",
            rough / mirror
        );
        assert!(
            rough < 1.2 * mirror,
            "roughness {roughness} gains light: {rough} against {mirror}"
        );
        assert!(
            rough > 0.9 * mirror,
            "roughness {roughness} loses light: {rough} against {mirror}"
        );
    }
}

/// Glossy metal lit by a small sun is the case MIS exists for: the sun glint is found by next-event estimation and by
/// the reflection ray, each weighted where it is the better strategy. Measured as the pixel-to-pixel noise of a patch
/// of slab (relative standard deviation) at 32 spp. Prints the numbers (`... glossy_metal -- --nocapture`).
#[test]
fn glossy_metal_in_the_sun_is_not_noisy() {
    let gpu = gpu_or_skip!();
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(-10, 0, -10), IVec3::new(10, 0, 10), id(30));
    shade(
        &mut scene,
        30,
        SurfaceConstants {
            metallic: 1.0,
            roughness: 0.4,
            ..SurfaceConstants::MATTE
        },
    );
    let camera = Camera::looking_at(Vec3::new(0.0, 10.0, 10.0), Vec3::new(0.0, 0.0, 0.0));
    let image = render(
        &gpu,
        &scene,
        &camera,
        &Setup {
            sky: Sky::Clear,
            sun_height: 40.0,
            samples: 32,
            ..Setup::default()
        },
    );
    let (cx, cy) = camera.pixel(Vec3::new(0.0, 1.0, 0.0));
    let mut values = Vec::new();
    for y in cy.saturating_sub(12)..cy + 12 {
        for x in cx.saturating_sub(12)..cx + 12 {
            values.push(luminance(&image, (x, y)));
        }
    }
    let mean = values.iter().sum::<f32>() / values.len() as f32;
    let variance = values.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / values.len() as f32;
    let noise = variance.sqrt() / mean.max(1e-4);
    eprintln!("glossy metal patch: mean {mean:.4}, relative noise {noise:.4}");
    assert!(image.rgba.iter().all(|value| value.is_finite()));
    // Reflection rays alone measured 1.45 here, with the sun glint mostly clamped away (mean 0.058); with
    // next-event estimation and MIS the noise is 0.19 and the glint's energy is kept (mean 0.130).
    assert!(
        noise < 0.5,
        "the sun glint is estimated smoothly (relative noise {noise})"
    );
    assert!(mean > 0.09, "the glint's energy is not clamped away (mean {mean})");
}

/// A small emissive cube lighting a diffuse floor is hard for a path that has to hit it by chance. Measured as the
/// noise of a floor patch beside the light at 16 spp, and its mean against a long run of the same renderer.
/// Prints the numbers (`... small_light -- --nocapture`).
#[test]
fn a_small_light_lights_the_floor_smoothly() {
    let gpu = gpu_or_skip!();
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(-10, 0, -10), IVec3::new(10, 0, 10), id(3));
    fill(&mut scene, IVec3::new(0, 4, 0), IVec3::new(0, 4, 0), id(60));
    shade(
        &mut scene,
        60,
        SurfaceConstants {
            emission_color: [255, 220, 160],
            emission_strength: 40.0,
            ..SurfaceConstants::MATTE
        },
    );
    let camera = Camera::looking_at(Vec3::new(0.0, 12.0, 14.0), Vec3::new(0.0, 0.0, 0.0));
    let setup = |samples| Setup {
        sky: Sky::Night,
        ground: Ground::None,
        sun_height: -30.0,
        samples,
        ..Setup::default()
    };
    let patch = |image: &TraceImage| {
        let (cx, cy) = camera.pixel(Vec3::new(2.5, 1.0, 1.5));
        let mut values = Vec::new();
        for y in cy.saturating_sub(10)..cy + 10 {
            for x in cx.saturating_sub(10)..cx + 10 {
                values.push(luminance(image, (x, y)));
            }
        }
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        let variance = values.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / values.len() as f32;
        (mean, variance.sqrt() / mean.max(1e-4))
    };
    let (mean, noise) = patch(&render(&gpu, &scene, &camera, &setup(16)));
    let (reference, _) = patch(&render(&gpu, &scene, &camera, &setup(1024)));
    eprintln!("small light: mean {mean:.4} (long run {reference:.4}), relative noise {noise:.4}");
    assert!(mean.is_finite() && noise.is_finite());
    // Without light sampling this measured noise 1.75 and a long-run mean of 0.2523; sampling the light must not
    // change the answer (the means agree) but makes the 16 spp picture far smoother (0.47).
    assert!(
        (reference - 0.2523).abs() < 0.08 * 0.2523,
        "the converged brightness is unchanged ({reference})"
    );
    assert!(
        (mean - reference).abs() < 0.08 * reference,
        "16 spp is already near the long run ({mean} against {reference})"
    );
    assert!(noise < 0.9, "the light is sampled directly (relative noise {noise})");
}

/// A small, very bright light in a dark scene is the case bloom is for: the halo must brighten the pixels around
/// it, fall off with distance, leave the far corners alone, and cost nothing when switched off.
#[test]
fn bloom_spreads_a_bright_light_into_its_surroundings() {
    let gpu = gpu_or_skip!();
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(0, 4, 0), IVec3::new(0, 4, 0), id(60));
    shade(
        &mut scene,
        60,
        SurfaceConstants {
            emission_color: [255, 240, 200],
            emission_strength: 400.0,
            ..SurfaceConstants::MATTE
        },
    );
    let camera = Camera::looking_at(Vec3::new(0.5, 4.5, 24.0), Vec3::new(0.5, 4.5, 0.5));
    let buffers = MaterialBuffers::new(&gpu.device);
    buffers.write_colors(&gpu.queue, scene.palette(), scene.material_graphs());
    let shown = |bloom: f32| {
        let mut tracer = PathTracer::new(
            &gpu.device,
            &buffers,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            RayTracing::Software,
        );
        tracer.set_time_budget(false);
        tracer
            .set_materials(&gpu.device, &gpu.queue, scene.material_graphs())
            .unwrap();
        tracer.upload_scene(&gpu.device, &gpu.queue, &scene);
        let target = preview_target(&gpu);
        let frame = TraceFrame {
            sky: Sky::Night,
            sun_height_degrees: -30.0,
            bloom,
            denoise: false,
            ..preview_frame(&camera, 1)
        };
        encode_frame(&gpu, &mut tracer, &target, &frame);
        assert_eq!(tracer.progress().samples, 1);
        picture_of(&gpu, &target)
    };
    let sharp = shown(0.0);
    let glowing = shown(0.3);
    let at = |picture: &[f32], dx: i32, dy: i32| {
        let size = i32::try_from(PREVIEW_SIZE).unwrap();
        picture[((size / 2 + dy) * size + size / 2 + dx) as usize]
    };
    let ring = |picture: &[f32], radius: i32| {
        (at(picture, radius, 0) + at(picture, -radius, 0) + at(picture, 0, radius) + at(picture, 0, -radius)) / 4.0
    };
    for radius in [24, 40] {
        eprintln!(
            "bloom radius {radius}: {:.4} -> {:.4}",
            ring(&sharp, radius),
            ring(&glowing, radius)
        );
    }
    assert!(
        ring(&glowing, 24) > ring(&sharp, 24) + 0.03,
        "the halo brightens the pixels near the light ({} against {})",
        ring(&glowing, 24),
        ring(&sharp, 24)
    );
    assert!(
        ring(&glowing, 24) - ring(&sharp, 24) > ring(&glowing, 40) - ring(&sharp, 40),
        "the halo fades with distance"
    );
    assert!(
        (at(&glowing, 120, 120) - at(&sharp, 120, 120)).abs() < 0.02,
        "far corners stay as they were"
    );
    assert_eq!(
        sharp,
        shown(0.0),
        "with the bloom off the picture is exactly what it was"
    );
}

/// Renders the preview-sized picture of `scene` lit by `environment` with `samples` samples and returns the radiance.
fn render_environment(
    gpu: &Gpu,
    scene: &Scene,
    camera: &Camera,
    environment: &rustium_render::Environment,
    intensity: f32,
    rotation_degrees: f32,
    samples: u32,
) -> TraceImage {
    let buffers = MaterialBuffers::new(&gpu.device);
    buffers.write_colors(&gpu.queue, scene.palette(), scene.material_graphs());
    let mut tracer = PathTracer::new(
        &gpu.device,
        &buffers,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        RayTracing::Software,
    );
    tracer.set_time_budget(false);
    tracer
        .set_materials(&gpu.device, &gpu.queue, scene.material_graphs())
        .unwrap();
    tracer.upload_scene(&gpu.device, &gpu.queue, scene);
    tracer.set_environment(&gpu.device, &gpu.queue, Some(environment.clone()));
    assert!(tracer.has_environment());
    let target = preview_target(gpu);
    let frame = TraceFrame {
        env_intensity: intensity,
        env_rotation_degrees: rotation_degrees,
        denoise: false,
        ..preview_frame(camera, samples)
    };
    for _ in 0..samples {
        encode_frame(gpu, &mut tracer, &target, &frame);
    }
    assert_eq!(tracer.progress().samples, samples);
    tracer.read_image(&gpu.device, &gpu.queue).unwrap()
}

fn pixel_of(camera: &Camera, point: Vec3) -> (u32, u32) {
    let clip = camera.view_proj.project_point3(point);
    let size = PREVIEW_SIZE as f32;
    (
        ((clip.x * 0.5 + 0.5) * size).clamp(0.0, size - 1.0) as u32,
        ((0.5 - clip.y * 0.5) * size).clamp(0.0, size - 1.0) as u32,
    )
}

/// A uniform environment shows as exactly itself behind the scene, scaled by the intensity, and a diffuse floor under
/// it returns its albedo times that radiance.
#[test]
fn a_uniform_environment_is_the_background_and_lights_the_floor_by_its_albedo() {
    let gpu = gpu_or_skip!();
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(-10, 0, -10), IVec3::new(10, 0, 10), id(3));
    let camera = Camera::looking_at(Vec3::new(0.0, 14.0, 22.0), Vec3::new(0.0, 0.0, 0.0));
    let radiance = 0.8;
    let environment = rustium_render::Environment::from_rgb(16, 8, &[radiance; 16 * 8 * 3]).unwrap();
    let image = render_environment(&gpu, &scene, &camera, &environment, 1.5, 0.0, 64);
    let sky = luminance(&image, (128, 4));
    let floor = luminance(&image, pixel_of(&camera, Vec3::new(0.0, 1.0, 0.0)));
    eprintln!(
        "environment: sky {sky:.4} (wanted {:.4}), floor {floor:.4}",
        radiance * 1.5
    );
    assert!(
        (sky - radiance * 1.5).abs() < 0.01,
        "the background is the image times the intensity ({sky})"
    );
    // The floor sees the whole upper hemisphere of the same radiance, so it returns albedo * radiance.
    let albedo = floor / (radiance * 1.5);
    assert!(
        (0.05..0.95).contains(&albedo),
        "an albedo between black and white ({albedo})"
    );
}

/// A small bright patch (a sun in the image) is the case sampling the image by luminance is for: the converged answer
/// must not depend on the strategy (16 spp agrees with a long run) and 16 spp is smooth, not speckled.
#[test]
fn a_bright_patch_in_the_environment_lights_the_floor_smoothly() {
    let gpu = gpu_or_skip!();
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(-10, 0, -10), IVec3::new(10, 0, 10), id(3));
    fill(&mut scene, IVec3::new(-1, 1, -1), IVec3::new(1, 3, 1), id(2));
    let camera = Camera::looking_at(Vec3::new(0.0, 14.0, 22.0), Vec3::new(0.0, 0.0, 0.0));
    let (width, height) = (64_usize, 32_usize);
    let mut rgb = vec![0.05_f32; width * height * 3];
    // Eight by four texels near the upper right, 400 times the background.
    for y in 4..8 {
        for x in 40..48 {
            rgb[(y * width + x) * 3..(y * width + x) * 3 + 3].fill(20.0);
        }
    }
    let environment = rustium_render::Environment::from_rgb(width as u32, height as u32, &rgb).unwrap();
    let patch = |image: &TraceImage| {
        let (cx, cy) = pixel_of(&camera, Vec3::new(5.0, 1.0, 4.0));
        let mut values = Vec::new();
        for y in cy.saturating_sub(10)..cy + 10 {
            for x in cx.saturating_sub(10)..cx + 10 {
                values.push(luminance(image, (x, y)));
            }
        }
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        let variance = values.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / values.len() as f32;
        (mean, variance.sqrt() / mean.max(1e-4))
    };
    let (mean, noise) = patch(&render_environment(&gpu, &scene, &camera, &environment, 1.0, 0.0, 16));
    let (reference, _) = patch(&render_environment(&gpu, &scene, &camera, &environment, 1.0, 0.0, 1024));
    eprintln!("environment patch: mean {mean:.4} (long run {reference:.4}), relative noise {noise:.4}");
    assert!(mean.is_finite() && reference > 0.0);
    assert!(
        (mean - reference).abs() < 0.1 * reference,
        "16 spp is near the long run ({mean} against {reference})"
    );
    assert!(
        noise < 0.9,
        "the bright patch is sampled directly (relative noise {noise})"
    );
}

/// Haze under an environment must be lit by the image, not only by the sun: a slab of haze in a uniform white world
/// gets brighter than the empty world beside it only through scattering, and the two sampling strategies must agree
/// (16 spp against a long run).
#[test]
fn haze_scatters_the_environment() {
    let gpu = gpu_or_skip!();
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(-3, 0, -3), IVec3::new(3, 4, 3), id(61));
    make_haze(&mut scene, 61, 0.6, [1.0, 1.0, 1.0]);
    let camera = Camera::looking_at(Vec3::new(0.0, 6.0, 24.0), Vec3::new(0.0, 2.0, 0.0));
    let (width, height) = (32_usize, 16_usize);
    let mut rgb = vec![0.3_f32; width * height * 3];
    for y in 1..4 {
        for x in 8..12 {
            rgb[(y * width + x) * 3..(y * width + x) * 3 + 3].fill(30.0);
        }
    }
    let environment = rustium_render::Environment::from_rgb(width as u32, height as u32, &rgb).unwrap();
    let mean_in_haze = |image: &TraceImage| {
        let (cx, cy) = pixel_of(&camera, Vec3::new(0.0, 2.0, 0.0));
        let mut total = 0.0;
        for y in cy - 6..cy + 6 {
            for x in cx - 6..cx + 6 {
                total += luminance(image, (x, y));
            }
        }
        total / 144.0
    };
    let short = mean_in_haze(&render_environment(&gpu, &scene, &camera, &environment, 1.0, 0.0, 32));
    let long = mean_in_haze(&render_environment(&gpu, &scene, &camera, &environment, 1.0, 0.0, 512));
    eprintln!("haze under an environment: 32 spp {short:.4}, 512 spp {long:.4}");
    assert!(long.is_finite() && long > 0.2, "the haze is lit ({long})");
    assert!(
        (short - long).abs() < 0.1 * long,
        "sampling strategies agree ({short} against {long})"
    );
}

/// Looking into a bright light through haze, forward scattering (g > 0) sends much more of it to the eye than back
/// scattering (g < 0).
#[test]
fn haze_anisotropy_decides_how_much_light_is_scattered_toward_the_eye() {
    let gpu = gpu_or_skip!();
    let camera = Camera::looking_at(Vec3::new(0.0, 6.0, 24.0), Vec3::new(0.0, 2.0, 0.0));
    let (width, height) = (32_usize, 16_usize);
    let mut rgb = vec![0.1_f32; width * height * 3];
    // Straight ahead of the camera, which looks along -z: longitude -90 degrees, near the horizon.
    for y in 6..10 {
        for x in 6..10 {
            rgb[(y * width + x) * 3..(y * width + x) * 3 + 3].fill(40.0);
        }
    }
    let environment = rustium_render::Environment::from_rgb(width as u32, height as u32, &rgb).unwrap();
    let seen = |anisotropy: f32| {
        let mut scene = Scene::new();
        fill(&mut scene, IVec3::new(-3, 0, -3), IVec3::new(3, 4, 3), id(61));
        make_haze_anisotropic(&mut scene, 61, 0.5, anisotropy);
        let image = render_environment(&gpu, &scene, &camera, &environment, 1.0, 0.0, 64);
        let (cx, cy) = pixel_of(&camera, Vec3::new(0.0, 2.0, 0.0));
        let mut total = 0.0;
        for y in cy - 4..cy + 4 {
            for x in cx - 4..cx + 4 {
                total += luminance(&image, (x, y));
            }
        }
        total / 64.0
    };
    let forward = seen(0.9);
    let backward = seen(-0.9);
    eprintln!("haze anisotropy: forward {forward:.4}, backward {backward:.4}");
    assert!(forward.is_finite() && backward.is_finite());
    assert!(
        forward > backward * 1.3,
        "forward scattering is brighter looking into the light ({forward} against {backward})"
    );
}

/// Error of the denoised low-sample picture against a long run of the same scene, at 2, 4 and 8 samples. Prints the
/// numbers (`... denoiser_error -- --nocapture`). With the colour term loosened as 2.5 / sqrt(samples) the denoised
/// picture was *worse* than the raw one from 4 samples on (0.0493 against 0.0396 at 4 spp, 0.0452 against 0.0278 at 8):
/// it smeared more than it cleaned. With 0.8 / sqrt(samples) it measured 0.0360 / 0.0293 / 0.0250 at 2 / 4 / 8 spp
/// (raw 0.0573 / 0.0396 / 0.0278). With the first diffuse bounce on Owen-Sobol points the raw picture is better
/// (0.0549 / 0.0365 / 0.0245) and 0.6 / sqrt(samples) gives 0.0368 / 0.0291 / 0.0222, 0.0057 on a converged picture.
#[test]
fn denoiser_error_against_a_long_run() {
    let gpu = gpu_or_skip!();
    let (scene, camera) = showpiece();
    let base = Setup {
        ground: Ground::Studio,
        ..Setup::default()
    };
    let reference = render(&gpu, &scene, &camera, &Setup { samples: 1024, ..base });
    let filtered_reference = render(
        &gpu,
        &scene,
        &camera,
        &Setup {
            samples: 1024,
            denoise: true,
            ..base
        },
    );
    let bias = rmse(&filtered_reference, &reference);
    eprintln!("denoiser bias (filter alone, 1024 spp): {bias:.4}");
    let mut errors = Vec::new();
    for samples in [2, 4, 8] {
        let raw = rmse(&render(&gpu, &scene, &camera, &Setup { samples, ..base }), &reference);
        let clean = rmse(
            &render(
                &gpu,
                &scene,
                &camera,
                &Setup {
                    samples,
                    denoise: true,
                    ..base
                },
            ),
            &reference,
        );
        eprintln!("denoiser error at {samples} spp: raw {raw:.4}, denoised {clean:.4}");
        errors.push((raw, clean));
    }
    assert!(
        errors.iter().all(|(raw, clean)| clean < raw),
        "denoising lowers the error ({errors:?})"
    );
    assert!(
        errors[1].1 < 0.036,
        "4 spp denoised stays well below the old 0.049 ({errors:?})"
    );
    assert!(
        bias < 0.012,
        "the filter alone barely changes a converged picture ({bias})"
    );
}

/// Renders `first_samples` samples of the view `before`, then moves to the view `camera` and renders `samples` there,
/// all in one tracer, as the viewport does while the camera is dragged.
fn render_after_move(
    gpu: &Gpu,
    scene: &Scene,
    before: &Camera,
    camera: &Camera,
    first_samples: u32,
    samples: u32,
    temporal: bool,
) -> TraceImage {
    let buffers = MaterialBuffers::new(&gpu.device);
    buffers.write_colors(&gpu.queue, scene.palette(), scene.material_graphs());
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut tracer = PathTracer::new(&gpu.device, &buffers, format, RayTracing::Software);
    tracer.set_time_budget(false);
    tracer.set_temporal_history(temporal);
    tracer
        .set_materials(&gpu.device, &gpu.queue, scene.material_graphs())
        .unwrap();
    tracer.upload_scene(&gpu.device, &gpu.queue, scene);
    let target = gpu
        .device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("test target"),
            size: wgpu::Extent3d {
                width: SIZE,
                height: SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default());
    let frame_for = |camera: &Camera, samples: u32| TraceFrame {
        inv_view_proj: camera.view_proj.inverse().to_cols_array_2d(),
        size: (SIZE, SIZE),
        samples,
        bounces: 5,
        sun_turn_degrees: 135.0,
        sun_height_degrees: 45.0,
        sky: Sky::Clear,
        ground: Ground::Studio,
        transparent: false,
        region: None,
        running: true,
        frame_rect: [0.0, 0.0, SIZE as f32, SIZE as f32],
        exposure: EXPOSURE,
        tonemapper: rustium_render::Tonemapper::default(),
        white_balance_kelvin: rustium_render::NEUTRAL_KELVIN,
        bloom: 0.0,
        env_intensity: 1.0,
        env_rotation_degrees: 0.0,
        projection: rustium_render::Projection::View,
        style: RenderStyle::Traced,
        denoise: false,
        lens: None,
        pass: RenderPass::Beauty,
    };
    for (camera, samples) in [(before, first_samples), (camera, samples)] {
        let frame = frame_for(camera, samples);
        for _ in 0..samples {
            let mut encoder = gpu
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("test") });
            tracer.encode(&gpu.device, &gpu.queue, &mut encoder, &target, &frame);
            gpu.queue.submit(std::iter::once(encoder.finish()));
        }
    }
    tracer.read_image(&gpu.device, &gpu.queue).unwrap()
}

/// When the camera only moves, the picture of the view before, reprojected onto what each pixel sees now, seeds the new
/// one: after two samples the error against a long run is lower than from scratch, and the history is off unless asked
/// for (saved images must not carry anything over).
#[test]
fn a_moved_camera_keeps_the_reprojected_picture_as_history() {
    let gpu = gpu_or_skip!();
    let (scene, before) = showpiece();
    let after = Camera::looking_at(Vec3::new(14.4, 14.0, 19.7), Vec3::new(0.0, 2.0, 0.0));
    let reference = render_after_move(&gpu, &scene, &after, &after, 1, 512, false);
    let cold = render_after_move(&gpu, &scene, &before, &after, 64, 2, false);
    let warm = render_after_move(&gpu, &scene, &before, &after, 64, 2, true);
    let (cold_error, warm_error) = (rmse(&cold, &reference), rmse(&warm, &reference));
    eprintln!("2 spp after a small move: from scratch {cold_error:.4}, with history {warm_error:.4}");
    assert!(
        warm_error < cold_error * 0.9,
        "history lowers the error after a small move ({cold_error} vs {warm_error})"
    );
}

/// The clear coat of a glossy dielectric is a GGX lobe of the surface's roughness, no longer a mirror: a floor at
/// roughness 0.5 stays finite and keeps about the brightness of the same floor at 0.0 (the lobe spreads the reflection,
/// it does not remove or invent light), and the picture is not blotchy.
#[test]
fn a_rough_clear_coat_spreads_the_reflection_without_changing_the_energy() {
    let gpu = gpu_or_skip!();
    let camera = Camera::looking_at(Vec3::new(0.0, 12.0, 14.0), Vec3::new(0.0, 0.0, 0.0));
    let floor = |roughness: f32| {
        let mut scene = Scene::new();
        fill(&mut scene, IVec3::new(-10, 0, -10), IVec3::new(10, 0, 10), id(60));
        shade(
            &mut scene,
            60,
            SurfaceConstants {
                roughness,
                ..SurfaceConstants::MATTE
            },
        );
        let image = render(
            &gpu,
            &scene,
            &camera,
            &Setup {
                sky: Sky::Clear,
                samples: 48,
                ..Setup::default()
            },
        );
        assert!(image.rgba.iter().all(|value| value.is_finite()), "no NaN or infinity");
        let mean = image
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| (p[0] + p[1] + p[2]) / 3.0)
            .sum::<f32>()
            / (image.rgba.len() / 4) as f32;
        eprintln!("coat floor roughness {roughness}: mean {mean:.4}");
        mean
    };
    let polished = floor(0.05);
    let rough = floor(0.5);
    assert!(
        (rough - polished).abs() < 0.25 * polished,
        "roughness moves the coat's reflection, not the total light ({polished} vs {rough})"
    );
}

/// Intel Open Image Denoise on a finished render, when its library is installed (`RUSTIUM_OIDN_LIB` names it): the
/// error of 4 spp against a long run is far below the raw picture's.
#[cfg(feature = "oidn")]
#[test]
fn open_image_denoise_cleans_a_finished_render() {
    let Some(oidn) = rustium_render::Oidn::load() else {
        eprintln!("skipped: the Open Image Denoise library is not installed");
        return;
    };
    let gpu = gpu_or_skip!();
    let (scene, camera) = showpiece();
    let base = Setup {
        ground: Ground::Studio,
        ..Setup::default()
    };
    let reference = render(&gpu, &scene, &camera, &Setup { samples: 1024, ..base });
    let raw = render(&gpu, &scene, &camera, &Setup { samples: 4, ..base });
    let builtin = render(
        &gpu,
        &scene,
        &camera,
        &Setup {
            samples: 4,
            denoise: true,
            ..base
        },
    );
    let cleaned = oidn.denoise(&raw, None, None).unwrap();
    let (raw_error, builtin_error, oidn_error) = (
        rmse(&raw, &reference),
        rmse(&builtin, &reference),
        rmse(&cleaned, &reference),
    );
    eprintln!(
        "4 spp against 1024 spp: raw {raw_error:.4}, built-in {builtin_error:.4}, Open Image Denoise {oidn_error:.4}"
    );
    assert!(
        oidn_error < raw_error * 0.6,
        "OIDN removes most of the noise ({oidn_error} vs {raw_error})"
    );
}

/// A light whose strength comes through a link (a procedural pattern) must be sampled like a constant one: the same
/// scene as the small light above, with the strength fed from a Value node, lights the floor as smoothly and to the
/// same brightness. Before such voxels were listed as lights this was as noisy as an unsampled light (1.75).
#[test]
fn a_linked_emission_strength_is_sampled_as_a_light() {
    let gpu = gpu_or_skip!();
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(-10, 0, -10), IVec3::new(10, 0, 10), id(3));
    fill(&mut scene, IVec3::new(0, 4, 0), IVec3::new(0, 4, 0), id(60));
    shade(
        &mut scene,
        60,
        SurfaceConstants {
            emission_color: [255, 220, 160],
            emission_strength: 0.0,
            ..SurfaceConstants::MATTE
        },
    );
    let index = u32::try_from(scene.material_graphs().len()).unwrap() - 1;
    let value = scene.material_graphs()[index as usize].next_node_id();
    let surface = scene.material_graphs()[index as usize].surface_output().unwrap().id;
    for edit in [
        GraphEdit::AddNode {
            kind: GraphNodeKind::Value,
            position: [0.0, 0.0],
        },
        GraphEdit::SetParam {
            node: value,
            param: 0,
            value: ParamValue::Float(40.0),
        },
        GraphEdit::Connect {
            from: rustium_core::OutputRef { node: value, socket: 0 },
            to: rustium_core::InputRef {
                node: surface,
                socket: 5,
            },
        },
    ] {
        apply(&mut scene, &Command::EditMaterial { index, edit }).unwrap();
    }
    assert!(scene.material_graphs()[index as usize].emits_light());
    let camera = Camera::looking_at(Vec3::new(0.0, 12.0, 14.0), Vec3::new(0.0, 0.0, 0.0));
    let setup = |samples| Setup {
        sky: Sky::Night,
        ground: Ground::None,
        sun_height: -30.0,
        samples,
        ..Setup::default()
    };
    let patch = |image: &TraceImage| {
        let (cx, cy) = camera.pixel(Vec3::new(2.5, 1.0, 1.5));
        let mut values = Vec::new();
        for y in cy.saturating_sub(10)..cy + 10 {
            for x in cx.saturating_sub(10)..cx + 10 {
                values.push(luminance(image, (x, y)));
            }
        }
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        let variance = values.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / values.len() as f32;
        (mean, variance.sqrt() / mean.max(1e-4))
    };
    let (mean, noise) = patch(&render(&gpu, &scene, &camera, &setup(16)));
    let (reference, _) = patch(&render(&gpu, &scene, &camera, &setup(1024)));
    eprintln!("linked light: mean {mean:.4} (long run {reference:.4}), relative noise {noise:.4}");
    assert!(
        (reference - 0.2523).abs() < 0.08 * 0.2523,
        "the same brightness as the constant light ({reference})"
    );
    assert!(
        noise < 0.9,
        "the linked light is sampled directly (relative noise {noise})"
    );
}

/// With one bright light among many dim ones, picking lights by power puts the samples where the light is: the floor
/// under the bright one is as smooth as if the dim ones were not there, and the mean does not move.
#[test]
fn lights_are_picked_by_power() {
    let gpu = gpu_or_skip!();
    let build = |dim: bool| {
        let mut scene = Scene::new();
        fill(&mut scene, IVec3::new(-10, 0, -10), IVec3::new(10, 0, 10), id(3));
        fill(&mut scene, IVec3::new(0, 4, 0), IVec3::new(0, 4, 0), id(60));
        shade(
            &mut scene,
            60,
            SurfaceConstants {
                emission_color: [255, 220, 160],
                emission_strength: 40.0,
                ..SurfaceConstants::MATTE
            },
        );
        if dim {
            for x in -9..=9 {
                fill(&mut scene, IVec3::new(x, 3, 9), IVec3::new(x, 3, 9), id(61));
            }
            shade(
                &mut scene,
                61,
                SurfaceConstants {
                    emission_color: [255, 255, 255],
                    emission_strength: 0.05,
                    ..SurfaceConstants::MATTE
                },
            );
        }
        scene
    };
    let camera = Camera::looking_at(Vec3::new(0.0, 12.0, 14.0), Vec3::new(0.0, 0.0, 0.0));
    let setup = |samples| Setup {
        sky: Sky::Night,
        ground: Ground::None,
        sun_height: -30.0,
        samples,
        ..Setup::default()
    };
    let patch = |image: &TraceImage| {
        let (cx, cy) = camera.pixel(Vec3::new(2.5, 1.0, 1.5));
        let mut values = Vec::new();
        for y in cy.saturating_sub(10)..cy + 10 {
            for x in cx.saturating_sub(10)..cx + 10 {
                values.push(luminance(image, (x, y)));
            }
        }
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        let variance = values.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / values.len() as f32;
        (mean, variance.sqrt() / mean.max(1e-4))
    };
    let alone = build(false);
    let crowd = build(true);
    let (alone_mean, alone_noise) = patch(&render(&gpu, &alone, &camera, &setup(16)));
    let (mean, noise) = patch(&render(&gpu, &crowd, &camera, &setup(16)));
    let (reference, _) = patch(&render(&gpu, &crowd, &camera, &setup(1024)));
    eprintln!(
        "alone: mean {alone_mean:.4} noise {alone_noise:.4}; with 19 dim lights: mean {mean:.4} (long run {reference:.4}) noise {noise:.4}"
    );
    assert!(
        (reference - alone_mean).abs() < 0.1 * alone_mean,
        "dim lights barely change the floor under the bright one ({reference} vs {alone_mean})"
    );
    assert!(
        noise < alone_noise * 1.6,
        "the bright light is still sampled almost as often (noise {noise} vs {alone_noise})"
    );
}

/// A brushed metal floor under an image with a small bright patch: the highlight is found by sampling the image at the
/// metal vertex, so 16 spp is smooth and agrees with a long run, which a ray that must hit the patch by chance does
/// not.
#[test]
fn a_metal_floor_reflects_a_bright_patch_of_the_environment_smoothly() {
    let gpu = gpu_or_skip!();
    let mut scene = Scene::new();
    fill(&mut scene, IVec3::new(-10, 0, -10), IVec3::new(10, 0, 10), id(61));
    shade(
        &mut scene,
        61,
        SurfaceConstants {
            metallic: 1.0,
            roughness: 0.35,
            ..SurfaceConstants::MATTE
        },
    );
    let camera = Camera::looking_at(Vec3::new(0.0, 14.0, 22.0), Vec3::new(0.0, 0.0, 0.0));
    let (width, height) = (64_usize, 32_usize);
    let mut rgb = vec![0.05_f32; width * height * 3];
    for y in 4..8 {
        for x in 40..48 {
            rgb[(y * width + x) * 3..(y * width + x) * 3 + 3].fill(20.0);
        }
    }
    let environment = rustium_render::Environment::from_rgb(width as u32, height as u32, &rgb).unwrap();
    let patch = |image: &TraceImage| {
        let (cx, cy) = pixel_of(&camera, Vec3::new(0.0, 0.0, 0.0));
        let mut values = Vec::new();
        for y in cy.saturating_sub(12)..cy + 12 {
            for x in cx.saturating_sub(12)..cx + 12 {
                values.push(luminance(image, (x, y)));
            }
        }
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        let variance = values.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / values.len() as f32;
        (mean, variance.sqrt() / mean.max(1e-4))
    };
    let (mean, noise) = patch(&render_environment(&gpu, &scene, &camera, &environment, 1.0, 0.0, 16));
    let (reference, _) = patch(&render_environment(&gpu, &scene, &camera, &environment, 1.0, 0.0, 2048));
    eprintln!("metal under the environment: mean {mean:.4} (long run {reference:.4}), relative noise {noise:.4}");
    assert!(mean.is_finite() && reference > 0.0);
    assert!(
        (mean - reference).abs() < 0.2 * reference,
        "16 spp is near the long run ({mean} against {reference})"
    );
    assert!(
        noise < 1.0,
        "the highlight is sampled directly (relative noise {noise})"
    );
}

/// Haze whose density comes through a link is sampled by delta tracking against the Max density input: a Value node
/// of 0.5 gives the picture of a plain density of 0.5, and a Value above the bound is clipped to it.
#[test]
fn a_linked_haze_density_is_sampled_by_delta_tracking_up_to_its_bound() {
    let gpu = gpu_or_skip!();
    let camera = Camera::looking_at(Vec3::new(0.0, 6.0, 24.0), Vec3::new(0.0, 2.0, 0.0));
    let (width, height) = (32_usize, 16_usize);
    let mut rgb = vec![0.1_f32; width * height * 3];
    for y in 6..10 {
        for x in 6..10 {
            rgb[(y * width + x) * 3..(y * width + x) * 3 + 3].fill(40.0);
        }
    }
    let environment = rustium_render::Environment::from_rgb(width as u32, height as u32, &rgb).unwrap();
    // `link` is the Value fed to the density and the bound, or `None` for a plain density.
    let seen = |density: f32, link: Option<(f32, f32)>| {
        let mut scene = Scene::new();
        fill(&mut scene, IVec3::new(-3, 0, -3), IVec3::new(3, 4, 3), id(61));
        let index = make_haze(&mut scene, 61, density, [1.0, 1.0, 1.0]);
        if let Some((value, bound)) = link {
            let graph = &scene.material_graphs()[index as usize];
            let volume = graph.volume_output().unwrap().id;
            let node = graph.next_node_id();
            for edit in [
                GraphEdit::AddNode {
                    kind: GraphNodeKind::Value,
                    position: [0.0, 0.0],
                },
                GraphEdit::SetParam {
                    node,
                    param: 0,
                    value: ParamValue::Float(value),
                },
                GraphEdit::Connect {
                    from: rustium_core::OutputRef { node, socket: 0 },
                    to: rustium_core::InputRef {
                        node: volume,
                        socket: 0,
                    },
                },
                GraphEdit::SetInput {
                    node: volume,
                    input: 3,
                    value: InputValue::Float(bound),
                },
            ] {
                apply(&mut scene, &Command::EditMaterial { index, edit }).unwrap();
            }
        }
        let image = render_environment(&gpu, &scene, &camera, &environment, 1.0, 0.0, 128);
        let (cx, cy) = pixel_of(&camera, Vec3::new(0.0, 2.0, 0.0));
        let mut total = 0.0;
        for y in cy - 4..cy + 4 {
            for x in cx - 4..cx + 4 {
                total += luminance(&image, (x, y));
            }
        }
        total / 64.0
    };
    let plain = seen(0.5, None);
    let tracked = seen(0.0, Some((0.5, 8.0)));
    let clipped = seen(0.0, Some((20.0, 2.0)));
    let plain_two = seen(2.0, None);
    eprintln!(
        "haze: plain 0.5 {plain:.4}, tracked 0.5 under bound 8 {tracked:.4}; plain 2 {plain_two:.4}, clipped {clipped:.4}"
    );
    assert!(
        (tracked - plain).abs() < 0.08 * plain,
        "a linked density equals the plain one ({tracked} against {plain})"
    );
    assert!(
        (clipped - plain_two).abs() < 0.08 * plain_two,
        "a density above the bound is clipped to it ({clipped} against {plain_two})"
    );
}
