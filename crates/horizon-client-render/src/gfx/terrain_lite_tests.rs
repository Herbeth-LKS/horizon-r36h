use super::*;
use glam::Vec3;
use wgpu::util::DeviceExt;

const SIZE: u32 = 256;
const SPRITES: u32 = 4;

/// A quad of one block's side: its corners, sprite and light.
fn quad(out: &mut Vec<TerrainVertex>, at: Vec3, right: Vec3, up: Vec3, layer: u16, shade: u32) {
    for (u, v) in [(0.0, 1.0), (1.0, 1.0), (1.0, 0.0), (0.0, 0.0)] {
        let pos = at + right * u + up * (1.0 - v);
        out.push(TerrainVertex {
            pos: pos.to_array(),
            uv: [(u * 32768.0) as u16, (v * 32768.0) as u16],
            layer,
            light: 0x40 + (shade as u16 % 12) * 16 + (shade as u16 % 5 * 48) * 256,
            color: 0xff00_0000 | (0x0050_5050 + (shade % 7) * 0x0011_0b07),
        });
    }
}

/// Ground, walls and crossed plants, some of them with holes, out past the fog's end.
fn scene() -> Vec<TerrainVertex> {
    let mut out = Vec::new();
    for x in -20..20 {
        for z in -40..0 {
            let (at, n) = (Vec3::new(x as f32, -1.6, z as f32), (x * 7 + z * 3) as u32);
            let opaque = crate::mesher::OPAQUE_LAYER;
            quad(&mut out, at + Vec3::Z, Vec3::X, -Vec3::Z, opaque, n);
            if n % 5 == 0 {
                quad(&mut out, at, Vec3::X, Vec3::Y * 2.0, 1 | opaque, n);
            }
            if n % 3 == 0 {
                quad(&mut out, at, Vec3::new(1.0, 0.0, 0.7), Vec3::Y, 2, n);
            }
        }
    }
    out
}

/// What a frame of `passes` (a vertex and a fragment entry each) leaves of the scene.
fn draw(
    gpu: (&wgpu::Device, &wgpu::Queue),
    passes: &[(&str, &str)],
    visibility: f32,
    mips: u32,
) -> Vec<u8> {
    let scene = scene();
    draw_scene(gpu, &scene, scene.len() as u32 / 8, passes, visibility, mips)
}

/// `draw` of `scene`, its first `half` quads in the first section, the rest in the second.
fn draw_scene(
    (device, queue): (&wgpu::Device, &wgpu::Queue),
    scene: &[TerrainVertex],
    half: u32,
    passes: &[(&str, &str)],
    visibility: f32,
    mips: u32,
) -> Vec<u8> {
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(terrain_shader().into()),
    });
    let bindings = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &native_material::terrain_entries(),
    });
    let texture = |size: [u32; 3], mips: u32, data: &[u8]| {
        device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: size[2],
                },
                mip_level_count: mips,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            data,
        )
    };
    let mut sprites = Vec::new();
    for layer in 0..SPRITES {
        for mip in 0..mips {
            let width = 16 >> mip;
            for at in 0..width * width {
                let n = (at * 37 + layer * 91 + mip * 13) % 256;
                let hole = layer == 2 && (at + at / width) % 3 == 0;
                sprites.extend([n as u8, (n * 3 % 256) as u8, (255 - n) as u8]);
                sprites.push(if hole { 0 } else { 255 });
            }
        }
    }
    let sprites = texture([16, 16, SPRITES], mips, &sprites);
    let lights: Vec<u8> = (0..256u32)
        .flat_map(|i| [(i % 16 * 10 + 90) as u8, (i / 16 * 15 + 20) as u8, 150, 255])
        .collect();
    let lights = texture([16, 16, 1], 1, &lights);
    let array = sprites.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    let lights = lights.create_view(&Default::default());
    let mut globals: Globals = bytemuck::Zeroable::zeroed();
    globals.view_proj =
        (world_projection(70.0, 1.0, 256.0) * crate::camera::view_matrix(200.0, 14.0))
            .to_cols_array_2d();
    globals.fog_color = [0.6, 0.7, 0.9, 1.0];
    globals.fog = [12.0, 60.0, 20.0, 32.0];
    globals.filtering = [0.0, 16.0, 0.0, 4.0];
    let globals = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::bytes_of(&globals),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let filtered = device.create_sampler(&sprite_sampler_descriptor(1));
    let entries: Vec<_> = native_material::terrain_entries()
        .iter()
        .map(|entry| wgpu::BindGroupEntry {
            binding: entry.binding,
            resource: match entry.binding {
                0 => globals.as_entire_binding(),
                2 | 4 => wgpu::BindingResource::Sampler(&filtered),
                3 | 12 => wgpu::BindingResource::TextureView(&lights),
                _ => wgpu::BindingResource::TextureView(&array),
            },
        })
        .collect();
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &bindings,
        entries: &entries,
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&bindings)],
        ..Default::default()
    });
    let quads = scene.len() as u32 / 4;
    let indices: Vec<u32> = (0..quads)
        .flat_map(|q| [0, 1, 2, 2, 3, 0].map(|i| q * 4 + i))
        .collect();
    // Two sections, the ones of the list's 4th and 6th origins: the second half of the scene
    // is drawn 3 blocks up.
    let mut origins = vec![[f32::NAN; 4]; 1024];
    origins[3] = section_instance([0.0; 3], 0, visibility);
    origins[5] = section_instance([0.0, 3.0, 0.0], 0, visibility);
    let buffer = |contents: &[u8], usage| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents,
            usage,
        })
    };
    let vertices = buffer(bytemuck::cast_slice(scene), wgpu::BufferUsages::VERTEX);
    let indices = buffer(bytemuck::cast_slice(&indices), wgpu::BufferUsages::INDEX);
    let origins = buffer(
        bytemuck::cast_slice(&origins),
        wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::UNIFORM,
    );
    let by_index = uniform_origins::bind_group_layout(device);
    let by_index_group = uniform_origins::bind_group(device, &by_index, &origins);
    let by_index_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&bindings), Some(&by_index)],
        ..Default::default()
    });
    let target = |format| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: SIZE,
                height: SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    };
    let color = target(format);
    let depth = target(wgpu::TextureFormat::Depth32Float);
    let (color_view, depth_view) = (
        color.create_view(&Default::default()),
        depth.create_view(&Default::default()),
    );
    let instance_attributes = wgpu::vertex_attr_array![5=>Float32x4];
    let pipelines: Vec<_> = passes
        .iter()
        .map(|(vertex, fragment)| {
            let by_index = vertex.ends_with("_indexed");
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: None,
                layout: Some(if by_index { &by_index_layout } else { &layout }),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vertex),
                    compilation_options: Default::default(),
                    buffers: &[
                        Some(wgpu::VertexBufferLayout {
                            array_stride: std::mem::size_of::<TerrainVertex>() as u64,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &TERRAIN_ATTRIBUTES,
                        }),
                        Some(wgpu::VertexBufferLayout {
                            array_stride: 16,
                            step_mode: wgpu::VertexStepMode::Instance,
                            attributes: &instance_attributes,
                        }),
                    ][..if by_index { 1 } else { 2 }],
                },
                primitive: Default::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    compilation_options: wgpu::PipelineCompilationOptions {
                        constants: if fragment.contains("lite") || *fragment == "fs_translucent" {
                            &[]
                        } else {
                            &[("HDR_LIGHTING", 0.0)]
                        },
                        ..Default::default()
                    },
                    targets: &[Some(format.into())],
                }),
                multiview_mask: None,
                cache: None,
            })
        })
        .collect();
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &color_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_bind_group(0, &group, &[]);
        pass.set_vertex_buffer(0, vertices.slice(..));
        pass.set_vertex_buffer(1, origins.slice(..));
        pass.set_bind_group(1, &by_index_group, &[]);
        pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
        for pipeline in &pipelines {
            pass.set_pipeline(pipeline);
            pass.draw_indexed(0..half * 6, 0, 3..4);
            pass.draw_indexed(0..(quads - half) * 6, half as i32 * 4, 5..6);
        }
    }
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(SIZE * SIZE * 4),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        color.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIZE * 4),
                rows_per_image: None,
            },
        },
        color.size(),
    );
    queue.submit([encoder.finish()]);
    readback.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    readback.slice(..).get_mapped_range().unwrap().to_vec()
}

/// The lightest terrain shaders (`lite_entries`) draw the picture the full ones do: the fog is
/// interpolated from a block's corners, so a pixel may be a few steps off, no more; and their
/// two passes are exactly their one.
#[test]
fn the_lightest_terrain_shaders_draw_the_same_picture() {
    let _gpu = test_gpu::lock();
    let Some((adapter, device, queue)) = test_gpu::optional_device() else {
        return;
    };
    eprintln!("on {:?}", adapter.get_info());
    let gpu = (&device, &queue);
    let full = [("vs_terrain", "fs_solid")];
    let split = [
        ("vs_terrain_opaque", "fs_opaque"),
        ("vs_terrain_cutout", "fs_solid"),
    ];
    let lite = |passes: &[(&'static str, &'static str)]| {
        passes
            .iter()
            .map(|(vertex, fragment)| lite_entries(vertex, fragment).unwrap())
            .collect::<Vec<_>>()
    };
    for (visibility, mips) in [(1.0, 1), (1.0, 5), (0.4, 1)] {
        let wanted = draw(gpu, &full, visibility, mips);
        let drawn = draw(gpu, &lite(&full), visibility, mips);
        let off: Vec<u32> = wanted
            .iter()
            .zip(&drawn)
            .map(|(a, b)| u32::from(a.abs_diff(*b)))
            .collect();
        let mean = off.iter().sum::<u32>() as f32 / off.len() as f32;
        let far = off.iter().filter(|&&d| d > 8).count() as f32 / off.len() as f32;
        eprintln!(
            "visibility {visibility}, {mips} mips: mean {mean:.3}, max {}, over 8: {:.3}%",
            off.iter().max().unwrap(),
            far * 100.0
        );
        // The scene fills the picture with many colours: a blank one can't pass.
        let colours: std::collections::HashSet<_> = wanted.as_chunks::<4>().0.iter().collect();
        assert!(colours.len() > 2000, "{} colours", colours.len());
        assert!(mean < 0.5 && far < 0.001);
        assert!(draw(gpu, &lite(&split), visibility, mips) == drawn);
        let by_index = [uniform_origins::OPAQUE, uniform_origins::CUTOUT];
        assert!(draw(gpu, &by_index, visibility, mips) == drawn);
    }
}

/// Ground in patches of one look each (turned sprites among them, cutout ones with holes) and
/// a wall, out past the fog's end, in whole blocks a section's mesher would merge.
fn blocky_scene() -> Vec<TerrainVertex> {
    let mut out = Vec::new();
    let opaque = crate::mesher::OPAQUE_LAYER;
    let mut block = |at: Vec3, right: Vec3, up: Vec3, layer: u16, patch: u32| {
        let start = out.len();
        quad(&mut out, at, right, up, layer, 0);
        for v in &mut out[start..] {
            v.light = 0x40 + (patch % 12) as u16 * 16 + (patch % 5 * 48) as u16 * 256;
            v.color = 0xff00_0000 | (0x0050_5050 + (patch % 7) * 0x0011_0b07);
            if patch % 4 == 1 {
                v.uv = [v.uv[1], 32768 - v.uv[0]];
            }
        }
    };
    for x in -32i32..32 {
        for z in -48i32..0 {
            let patch = (x.div_euclid(5) * 7 + z.div_euclid(3) * 3).rem_euclid(97) as u32;
            let layer = match patch % 6 {
                0 => 2,
                n => (n % 2) as u16 | opaque,
            };
            let at = Vec3::new(x as f32, -2.0, z as f32);
            block(at + Vec3::Z, Vec3::X, -Vec3::Z, layer, patch);
        }
    }
    for x in -6i32..6 {
        for y in -2..3 {
            let at = Vec3::new(x as f32, y as f32 + 1.0, -20.0);
            block(at, Vec3::X, Vec3::Y, 3 | opaque, (x.div_euclid(4) + 1) as u32);
        }
    }
    out
}

/// `scene` with each section's faces merged (`mesher::merge`), as the meshing workers would.
fn merged(scene: &[TerrainVertex]) -> Vec<TerrainVertex> {
    let base = |q: &[TerrainVertex]| {
        let lo = |i: usize| q.iter().map(|v| v.pos[i]).fold(f32::INFINITY, f32::min);
        [0, 1, 2].map(|i| (lo(i) / 16.0).floor() as i32 * 16)
    };
    let mut sections: std::collections::BTreeMap<[i32; 3], Vec<TerrainVertex>> = Default::default();
    for q in scene.chunks_exact(4) {
        let at = base(q);
        sections.entry(at).or_default().extend(q.iter().map(|v| TerrainVertex {
            pos: [0, 1, 2].map(|i| v.pos[i] - at[i] as f32),
            ..*v
        }));
    }
    let mut out = Vec::new();
    for (at, mut solid) in sections {
        crate::mesher::merge::merge_solid(&mut solid, &mut Vec::new());
        out.extend(solid.iter().map(|v| TerrainVertex {
            pos: [0, 1, 2].map(|i| v.pos[i] + at[i] as f32),
            ..*v
        }));
    }
    out
}

/// A section's merged faces (`HORIZON_TERRAIN_MERGE`) draw the picture its faces per block do,
/// in the lightest shaders and the full ones: the fog is interpolated over larger quads, so a
/// pixel may be a few steps off, no more.
#[test]
fn merged_faces_draw_the_same_picture() {
    let _gpu = test_gpu::lock();
    let Some((adapter, device, queue)) = test_gpu::optional_device() else {
        return;
    };
    eprintln!("on {:?}", adapter.get_info());
    let gpu = (&device, &queue);
    let scene = blocky_scene();
    let merged = merged(&scene);
    eprintln!("{} quads merged into {}", scene.len() / 4, merged.len() / 4);
    assert!(merged.len() * 8 < scene.len());
    let lite = [
        lite_entries("vs_terrain_opaque", "fs_opaque").unwrap(),
        lite_entries("vs_terrain_cutout", "fs_solid").unwrap(),
    ];
    let full = [("vs_terrain", "fs_solid")];
    for passes in [&lite[..], &full[..]] {
        for (visibility, mips) in [(1.0, 1), (1.0, 5), (0.4, 1)] {
            // All in the first section: the second is drawn 3 blocks up.
            let wanted = draw_scene(gpu, &scene, scene.len() as u32 / 4, passes, visibility, mips);
            let drawn = draw_scene(gpu, &merged, merged.len() as u32 / 4, passes, visibility, mips);
            let off: Vec<u32> = wanted
                .iter()
                .zip(&drawn)
                .map(|(a, b)| u32::from(a.abs_diff(*b)))
                .collect();
            let mean = off.iter().sum::<u32>() as f32 / off.len() as f32;
            let far = off.iter().filter(|&&d| d > 8).count() as f32 / off.len() as f32;
            eprintln!(
                "{passes:?} visibility {visibility}, {mips} mips: mean {mean:.3}, max {}, over 8: {:.3}%",
                off.iter().max().unwrap(),
                far * 100.0
            );
            let colours: std::collections::HashSet<_> = wanted.as_chunks::<4>().0.iter().collect();
            assert!(colours.len() > 500, "{} colours", colours.len());
            assert!(mean < 0.5 && far < 0.002);
        }
    }
}
