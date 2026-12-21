//! R36H port: the solid terrain's lightest pipelines (terrain.wgsl's `vs_lite_*`) with each
//! section's origin read from a uniform array by instance index (`HORIZON_TERRAIN_UBO=1`).
//!
//! Without base-instance draws, as on OpenGL ES, the origins' vertex buffer is bound again at an
//! offset of its own before each section's draw, and the driver checks the whole vertex state
//! again with it. Read from a uniform array, all that changes between two draws is one integer.

use super::*;

/// The origins the array holds: 16 KB, the uniform binding every device takes.
const MAX: u64 = 1024;
const BINDING: u32 = 20;

/// The entries of terrain.wgsl for the opaque pass and the cutout one.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) const OPAQUE: (&str, &str) = ("vs_lite_opaque_indexed", "fs_lite_opaque");
#[cfg_attr(not(test), allow(dead_code))]
pub(super) const CUTOUT: (&str, &str) = ("vs_lite_cutout_indexed", "fs_lite");

pub(super) struct UniformOrigins {
    pub opaque: wgpu::RenderPipeline,
    pub cutout: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    /// The origins' buffer as the group binds it; the buffer may be replaced as it grows.
    group: Option<(wgpu::Buffer, wgpu::BindGroup)>,
}

pub(super) fn wanted() -> bool {
    asked_for("HORIZON_TERRAIN_UBO")
}

pub(super) fn bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Section origins by index"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: BINDING,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    })
}

pub(super) fn bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    origins: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Section origins by index"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: BINDING,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: origins,
                offset: 0,
                size: wgpu::BufferSize::new(MAX * 16),
            }),
        }],
    })
}

impl UniformOrigins {
    /// `pipeline(layout, label, vertex entry, fragment entry)` builds a solid terrain pipeline
    /// without the origins' vertex buffer.
    pub fn new(
        device: &wgpu::Device,
        terrain: &wgpu::BindGroupLayout,
        pipeline: impl Fn(&wgpu::PipelineLayout, &str, &str, &str) -> wgpu::RenderPipeline,
    ) -> Self {
        let layout = bind_group_layout(device);
        let pipelines = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Horizon terrain layout (origins by index)"),
            bind_group_layouts: &[Some(terrain), Some(&layout)],
            ..Default::default()
        });
        log::info!("Horizon renderer: section origins from a uniform array");
        Self {
            opaque: pipeline(
                &pipelines,
                "Terrain solid opaque (origins by index)",
                OPAQUE.0,
                OPAQUE.1,
            ),
            cutout: pipeline(
                &pipelines,
                "Terrain solid cutout (origins by index)",
                CUTOUT.0,
                CUTOUT.1,
            ),
            layout,
            group: None,
        }
    }

    /// Binds `origins` from now on.
    pub fn bind(&mut self, device: &wgpu::Device, origins: &wgpu::Buffer) {
        if self.group.as_ref().is_none_or(|(bound, _)| bound != origins) {
            let group = bind_group(device, &self.layout, origins);
            self.group = Some((origins.clone(), group));
        }
    }

    /// The group to draw with, where the array holds every one of `count` origins.
    pub fn group(&self, count: usize) -> Option<&wgpu::BindGroup> {
        (count as u64 <= MAX).then_some(&self.group.as_ref()?.1)
    }
}

/// The quads a run of a section's quads may draw needlessly to become one draw call with the
/// next (`HORIZON_TERRAIN_BRIDGE=<quads>`, off at 0): what lies between two runs faces away from
/// the eye or belongs to the other solid pass, which the GPU drops, and a few dozen quads cost it
/// far less than another draw costs the CPU of a handheld.
pub(super) fn bridge() -> u32 {
    static QUADS: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *QUADS.get_or_init(|| {
        let quads = std::env::var("HORIZON_TERRAIN_BRIDGE")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        if quads > 0 {
            log::info!("Horizon renderer: runs of quads up to {quads} apart draw as one");
        }
        quads
    })
}

/// Joins a run of `quads` quads from vertex `base` to `last`, the same section's and pass's draw
/// before it (`DrawIndexedIndirectArgs`), when at most `bridge` quads lie between them.
pub(super) fn join(last: &mut [u32; 5], base: u32, quads: u32, bridge: u32) -> bool {
    let end = last[3] + last[0] / 6 * 4;
    if base < end || (base - end) / 4 > bridge {
        return false;
    }
    last[0] += (base - end) / 4 * 6 + quads * 6;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A joined draw covers both runs and what lies between them; a farther run stays apart.
    #[test]
    fn near_runs_join() {
        // Quads 10..14 of a mesh at vertex 100.
        let mut draw = [24, 1, 0, 100 + 40, 7];
        // Quad 20: 6 quads after the end.
        assert!(!join(&mut draw, 100 + 80, 3, 5));
        assert_eq!(draw, [24, 1, 0, 140, 7]);
        assert!(join(&mut draw, 100 + 80, 3, 6));
        // Quads 10..23.
        assert_eq!(draw, [13 * 6, 1, 0, 140, 7]);
        // The next run, right after it.
        assert!(join(&mut draw, 100 + 92, 1, 0));
        assert_eq!(draw[0], 14 * 6);
    }
}
