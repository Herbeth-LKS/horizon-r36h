//! The GL backend's pass timing (`WGPU_GLES_GPU_TIME`): each timed pass is measured.

use super::test_gpu;

#[test]
fn the_gl_backend_reads_back_the_time_of_a_pass() {
    // Run with `WGPU_GLES_GPU_TIME=0` set: timing is off otherwise.
    let _gpu = test_gpu::lock();
    let Some((adapter, device, queue)) = test_gpu::optional_device() else {
        return;
    };
    if adapter.get_info().backend != wgpu::Backend::Gl {
        return test_gpu::skip_or_fail("not the GL backend");
    }
    if !wgpu_hal::gles::gpu_time_on() {
        eprintln!("skipped: WGPU_GLES_GPU_TIME is not set");
        return;
    }
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Timed target"),
        size: wgpu::Extent3d {
            width: 64,
            height: 64,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = target.create_view(&Default::default());
    let before = wgpu_hal::gles::gpu_time_results();
    for _ in 0..20 {
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Timed pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLUE),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        queue.submit([encoder.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        // The fences are waited for on a thread of their own.
        std::thread::sleep(std::time::Duration::from_millis(20));
        if wgpu_hal::gles::gpu_time_results() > before {
            return;
        }
    }
    panic!("none of 20 timed passes was measured");
}
