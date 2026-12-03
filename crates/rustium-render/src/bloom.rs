//! The bloom pass: a mip chain of blurred highlights the present pass adds to the image (see `shaders/bloom.wgsl`).

#![expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::many_single_char_names,
    reason = "image sizes and texel positions are small and clamped before they become indices; the tap names follow the published kernel"
)]

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// Levels of the chain; the first is half the image, each next half of the one before.
pub(crate) const LEVELS: usize = 5;

/// The pipelines and the sampler, shared by every chain.
#[derive(Debug)]
pub(crate) struct BloomPipelines {
    first_layout: wgpu::BindGroupLayout,
    chain_layout: wgpu::BindGroupLayout,
    first: wgpu::RenderPipeline,
    down: wgpu::RenderPipeline,
    up: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
}

impl BloomPipelines {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let source = format!(
            "{}\n{}",
            include_str!("shaders/fullscreen.wgsl"),
            include_str!("shaders/bloom.wgsl")
        );
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("bloom shader"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let first_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("bloom first level layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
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
            ],
        });
        let chain_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("bloom chain layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let first_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("bloom first pipeline layout"),
            bind_group_layouts: &[Some(&first_layout)],
            immediate_size: 0,
        });
        let chain_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("bloom chain pipeline layout"),
            bind_group_layouts: &[None, Some(&chain_layout)],
            immediate_size: 0,
        });
        let pipeline = |label, layout, entry, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_fullscreen"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: FORMAT,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let additive = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::REPLACE,
        };
        Self {
            first: pipeline("bloom first", &first_pipeline_layout, "fs_first", None),
            down: pipeline("bloom down", &chain_pipeline_layout, "fs_down", None),
            up: pipeline("bloom up", &chain_pipeline_layout, "fs_up", Some(additive)),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("bloom sampler"),
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            first_layout,
            chain_layout,
        }
    }

    pub(crate) fn sampler(&self) -> &wgpu::Sampler {
        &self.sampler
    }
}

/// The mip chain of one image size.
#[derive(Debug)]
pub(crate) struct BloomChain {
    views: Vec<wgpu::TextureView>,
    first_group: wgpu::BindGroup,
    /// `down_groups[i]` reads level `i` and feeds level `i + 1`.
    down_groups: Vec<wgpu::BindGroup>,
    /// `up_groups[i]` reads level `i + 1` and is added into level `i`.
    up_groups: Vec<wgpu::BindGroup>,
}

/// Size of level `level` of a chain for an image of `size`.
pub(crate) fn level_size(size: (u32, u32), level: usize) -> (u32, u32) {
    let shrink = level as u32 + 1;
    ((size.0 >> shrink).max(1), (size.1 >> shrink).max(1))
}

impl BloomChain {
    pub(crate) fn new(
        device: &wgpu::Device,
        pipelines: &BloomPipelines,
        size: (u32, u32),
        present_buffer: &wgpu::Buffer,
        resolved: &wgpu::TextureView,
    ) -> Self {
        let views: Vec<wgpu::TextureView> = (0..LEVELS)
            .map(|level| {
                let (width, height) = level_size(size, level);
                device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some("bloom level"),
                        size: wgpu::Extent3d {
                            width,
                            height,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: FORMAT,
                        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
                        view_formats: &[],
                    })
                    .create_view(&wgpu::TextureViewDescriptor::default())
            })
            .collect();
        let first_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bloom first group"),
            layout: &pipelines.first_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: present_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(resolved),
                },
            ],
        });
        let reading = |view: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("bloom chain group"),
                layout: &pipelines.chain_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Sampler(&pipelines.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(view),
                    },
                ],
            })
        };
        let down_groups = views[..LEVELS - 1].iter().map(reading).collect();
        let up_groups = views[1..].iter().map(reading).collect();
        Self {
            views,
            first_group,
            down_groups,
            up_groups,
        }
    }

    /// The finished blur, the first level.
    pub(crate) fn result(&self) -> &wgpu::TextureView {
        &self.views[0]
    }

    /// Records the passes that turn the resolved image into the blur.
    pub(crate) fn encode(&self, pipelines: &BloomPipelines, encoder: &mut wgpu::CommandEncoder) {
        let draw = |encoder: &mut wgpu::CommandEncoder,
                    target: &wgpu::TextureView,
                    pipeline: &wgpu::RenderPipeline,
                    slot: u32,
                    group: &wgpu::BindGroup,
                    load: wgpu::LoadOp<wgpu::Color>| {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("bloom pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                })
                .forget_lifetime();
            pass.set_pipeline(pipeline);
            pass.set_bind_group(slot, group, &[]);
            pass.draw(0..3, 0..1);
        };
        let clear = wgpu::LoadOp::Clear(wgpu::Color::BLACK);
        draw(encoder, &self.views[0], &pipelines.first, 0, &self.first_group, clear);
        for level in 1..LEVELS {
            draw(
                encoder,
                &self.views[level],
                &pipelines.down,
                1,
                &self.down_groups[level - 1],
                clear,
            );
        }
        for level in (0..LEVELS - 1).rev() {
            draw(
                encoder,
                &self.views[level],
                &pipelines.up,
                1,
                &self.up_groups[level],
                wgpu::LoadOp::Load,
            );
        }
    }
}

/// One level of the chain on the CPU: width, height and linear colours.
struct Level {
    size: (u32, u32),
    pixels: Vec<[f32; 3]>,
}

impl Level {
    fn texel(&self, x: i64, y: i64) -> [f32; 3] {
        let x = x.clamp(0, i64::from(self.size.0) - 1) as usize;
        let y = y.clamp(0, i64::from(self.size.1) - 1) as usize;
        self.pixels[y * self.size.0 as usize + x]
    }

    /// Bilinear fetch at `position`, in texels of this level (a texel centre is at +0.5), clamped at the edges.
    fn sample(&self, position: [f32; 2]) -> [f32; 3] {
        let (x, y) = (position[0] - 0.5, position[1] - 0.5);
        let (base_x, base_y) = (x.floor(), y.floor());
        let (blend_x, blend_y) = (x - base_x, y - base_y);
        let (base_x, base_y) = (base_x as i64, base_y as i64);
        let lerp = |a: [f32; 3], b: [f32; 3], t: f32| [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t);
        let top = lerp(self.texel(base_x, base_y), self.texel(base_x + 1, base_y), blend_x);
        let bottom = lerp(
            self.texel(base_x, base_y + 1),
            self.texel(base_x + 1, base_y + 1),
            blend_x,
        );
        lerp(top, bottom, blend_y)
    }
}

fn karis(color: [f32; 3]) -> f32 {
    1.0 / (1.0 + 0.2126 * color[0] + 0.7152 * color[1] + 0.0722 * color[2])
}

/// The bloom of `rgba` (premultiplied linear radiance, `width * height * 4` floats) as the shader adds it: the blurred
/// highlights per pixel, already scaled by `strength`, for an image shown with `exposure` and the white-balance `gain`.
/// Used to save an image the way the viewport showed it. Keep in step with `shaders/bloom.wgsl`.
#[must_use]
pub fn glow(rgba: &[f32], size: (u32, u32), exposure: f32, gain: [f32; 3], strength: f32) -> Vec<[f32; 3]> {
    let count = size.0 as usize * size.1 as usize;
    if strength <= 0.0 || count == 0 || rgba.len() < count * 4 {
        return vec![[0.0; 3]; count];
    }
    let source = Level {
        size,
        pixels: rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|texel| [0, 1, 2].map(|i| texel[i] * exposure * gain[i]))
            .collect(),
    };
    let mut levels: Vec<Level> = Vec::with_capacity(LEVELS);
    for level in 0..LEVELS {
        let level_size = level_size(size, level);
        let mut pixels = Vec::with_capacity(level_size.0 as usize * level_size.1 as usize);
        for y in 0..level_size.1 {
            for x in 0..level_size.0 {
                let color = if level == 0 {
                    let centre = [x as f32 * 2.0 + 1.0, y as f32 * 2.0 + 1.0];
                    let at = |dx: f32, dy: f32| source.sample([centre[0] + dx, centre[1] + dy]);
                    let mean =
                        |colors: [[f32; 3]; 4]| [0, 1, 2].map(|i| colors.iter().map(|c| c[i]).sum::<f32>() * 0.25);
                    let groups = [
                        (
                            mean([at(-2.0, -2.0), at(0.0, -2.0), at(-2.0, 0.0), at(0.0, 0.0)]),
                            0.125,
                        ),
                        (mean([at(0.0, -2.0), at(2.0, -2.0), at(0.0, 0.0), at(2.0, 0.0)]), 0.125),
                        (mean([at(-2.0, 0.0), at(0.0, 0.0), at(-2.0, 2.0), at(0.0, 2.0)]), 0.125),
                        (mean([at(0.0, 0.0), at(2.0, 0.0), at(0.0, 2.0), at(2.0, 2.0)]), 0.125),
                        (mean([at(-1.0, -1.0), at(1.0, -1.0), at(-1.0, 1.0), at(1.0, 1.0)]), 0.5),
                    ];
                    let mut sum = [0.0; 3];
                    let mut total = 0.0;
                    for (color, weight) in groups {
                        let weight = weight * karis(color);
                        total += weight;
                        for i in 0..3 {
                            sum[i] += color[i] * weight;
                        }
                    }
                    sum.map(|value| value / total)
                } else {
                    let previous: &Level = &levels[level - 1];
                    let scale = [
                        (x as f32 + 0.5) / level_size.0 as f32 * previous.size.0 as f32,
                        (y as f32 + 0.5) / level_size.1 as f32 * previous.size.1 as f32,
                    ];
                    let at = |dx: f32, dy: f32| previous.sample([scale[0] + dx, scale[1] + dy]);
                    let (a, b, c, d, e) = (
                        at(-2.0, -2.0),
                        at(0.0, -2.0),
                        at(2.0, -2.0),
                        at(-2.0, 0.0),
                        at(0.0, 0.0),
                    );
                    let (f, g, h, i) = (at(2.0, 0.0), at(-2.0, 2.0), at(0.0, 2.0), at(2.0, 2.0));
                    let (j, k, l, m) = (at(-1.0, -1.0), at(1.0, -1.0), at(-1.0, 1.0), at(1.0, 1.0));
                    [0, 1, 2].map(|n| {
                        e[n] * 0.125
                            + (a[n] + c[n] + g[n] + i[n]) * 0.03125
                            + (b[n] + d[n] + f[n] + h[n]) * 0.0625
                            + (j[n] + k[n] + l[n] + m[n]) * 0.125
                    })
                };
                pixels.push(color);
            }
        }
        levels.push(Level {
            size: level_size,
            pixels,
        });
    }
    for level in (0..LEVELS - 1).rev() {
        let (upper, lower) = levels.split_at_mut(level + 1);
        let target = &mut upper[level];
        let source = &lower[0];
        for y in 0..target.size.1 {
            for x in 0..target.size.0 {
                let scale = [
                    (x as f32 + 0.5) / target.size.0 as f32 * source.size.0 as f32,
                    (y as f32 + 0.5) / target.size.1 as f32 * source.size.1 as f32,
                ];
                let at = |dx: f32, dy: f32| source.sample([scale[0] + dx, scale[1] + dy]);
                let taps = [
                    (at(0.0, 0.0), 4.0),
                    (at(-1.0, 0.0), 2.0),
                    (at(1.0, 0.0), 2.0),
                    (at(0.0, -1.0), 2.0),
                    (at(0.0, 1.0), 2.0),
                    (at(-1.0, -1.0), 1.0),
                    (at(1.0, -1.0), 1.0),
                    (at(-1.0, 1.0), 1.0),
                    (at(1.0, 1.0), 1.0),
                ];
                let pixel = &mut target.pixels[y as usize * target.size.0 as usize + x as usize];
                for i in 0..3 {
                    pixel[i] += taps.iter().map(|(color, weight)| color[i] * weight).sum::<f32>() / 16.0;
                }
            }
        }
    }
    let scale = strength / LEVELS as f32;
    let top = &levels[0];
    let mut out = Vec::with_capacity(count);
    for y in 0..size.1 {
        for x in 0..size.0 {
            let position = [
                (x as f32 + 0.5) / size.0 as f32 * top.size.0 as f32,
                (y as f32 + 0.5) / size.1 as f32 * top.size.1 as f32,
            ];
            out.push(top.sample(position).map(|value| value * scale));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dot(size: u32, value: f32) -> Vec<f32> {
        let mut rgba = vec![0.0; (size * size * 4) as usize];
        let centre = (size / 2 * size + size / 2) as usize * 4;
        rgba[centre..centre + 3].fill(value);
        rgba
    }

    #[test]
    fn a_hot_pixel_glows_around_itself_and_fades() {
        let size = 128;
        let glow = glow(&dot(size, 50.0), (size, size), 1.0, [1.0; 3], 0.3);
        let at = |dx: u32, dy: u32| glow[((size / 2 + dy) * size + size / 2 + dx) as usize][0];
        assert!(
            at(0, 0) > at(8, 0) && at(8, 0) > at(30, 0),
            "{} {} {}",
            at(0, 0),
            at(8, 0),
            at(30, 0)
        );
        assert!(at(8, 0) > 1e-4, "the halo reaches beyond the pixel ({})", at(8, 0));
        assert!(glow[0][0] < at(30, 0), "the far corner gets the least");
    }

    #[test]
    fn no_strength_adds_nothing_and_the_glow_is_finite() {
        let size = 64;
        let image = dot(size, 5.0);
        assert!(
            glow(&image, (size, size), 1.0, [1.0; 3], 0.0)
                .iter()
                .all(|p| p.iter().all(|v| v.abs() < f32::EPSILON))
        );
        assert!(
            glow(&image, (size, size), 1.0, [1.0; 3], 0.5)
                .iter()
                .flatten()
                .all(|v| v.is_finite() && *v >= 0.0)
        );
    }

    #[test]
    fn the_glow_keeps_about_the_energy_it_is_given() {
        // Each level carries the image's energy once and the sum is divided by the number of levels, so a strength of
        // 1 adds back about as much light as the highlights held (the Karis weight takes a little off).
        let size = 128;
        let strength = 0.5;
        let glow = glow(&dot(size, 2.0), (size, size), 1.0, [1.0; 3], strength);
        let total: f32 = glow.iter().map(|p| p[0]).sum();
        let expected = 2.0 * strength;
        assert!(
            total > expected * 0.5 && total < expected * 1.5,
            "{total} against {expected}"
        );
    }
}
