//! Writing into a large buffer the GPU is still reading (`WGPU_GLES_BUSY_COPY`).
//!
//! With frames shown behind fences (`gbm_kms::fenced`) the GPU is rarely idle, and the Mali blob
//! serves `glCopyBufferSubData` into a buffer a queued frame reads by giving the buffer new memory
//! and copying all of it there. For the terrain's vertex arena, tens of megabytes, that takes
//! some 150 ms for each section that arrives. Two ways around it, for those buffers alone
//! (`STREAMED`):
//!
//! - `compute`: a compute shader copies the range. A write by the GPU is ordered after the reads
//!   queued before it, so the buffer needs no second copy and nobody waits.
//! - `finish`: waits for the GPU before the first such copy of a submission.

use super::Buffer;
use alloc::string::String;
use glow::HasContext as _;
use std::sync::{Mutex, OnceLock};

/// Labels of the buffers written in pieces while frames draw from them.
const STREAMED: &[&str] = &["Section buffer arena"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Off,
    Finish,
    Compute,
}

fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = match std::env::var("WGPU_GLES_BUSY_COPY").as_deref() {
            Ok("finish") => Mode::Finish,
            Ok("compute") => Mode::Compute,
            _ => Mode::Off,
        };
        if mode != Mode::Off {
            log::info!("GL: copies into terrain buffers: {mode:?}");
        }
        mode
    })
}

pub(super) fn is_streamed(label: Option<&str>) -> bool {
    mode() != Mode::Off && label.is_some_and(|l| STREAMED.contains(&l))
}

const GROUP: u32 = 64;
/// Words one dispatch copies: within the 65535 groups every driver takes.
const WORDS: u32 = GROUP * 32768;

const SHADER: &str = "
layout(local_size_x = 64) in;
layout(std430, binding = 0) readonly buffer Src { uint src[]; };
layout(std430, binding = 1) writeonly buffer Dst { uint dst[]; };
uniform uint from;
uniform uint to;
uniform uint count;
void main() {
    uint i = gl_GlobalInvocationID.x;
    if (i < count) {
        dst[to + i] = src[from + i];
    }
}
";

#[derive(Debug)]
struct Program {
    raw: glow::Program,
    from: Option<glow::UniformLocation>,
    to: Option<glow::UniformLocation>,
    count: Option<glow::UniformLocation>,
    /// `GL_SHADER_STORAGE_BUFFER_OFFSET_ALIGNMENT`.
    alignment: u64,
}

/// What the queue keeps for these copies.
#[derive(Debug, Default)]
pub(super) struct BusyCopy {
    /// `Some(None)`: the program could not be made, and copies wait for the GPU instead.
    program: Mutex<Option<Option<Program>>>,
}

impl BusyCopy {
    /// Copies between two GL buffers when the destination is a streamed one; false when the plain
    /// copy is to be made (after the wait `finish` asks for). `waited`: this submission already
    /// waited for the GPU, and drew nothing since.
    ///
    /// # Safety
    /// The context is current, and the ranges are within the buffers.
    pub(super) unsafe fn copy(
        &self,
        gl: &glow::Context,
        src: &Buffer,
        dst: &Buffer,
        copy: &crate::BufferCopy,
        waited: &mut bool,
    ) -> bool {
        if !dst.streamed {
            return false;
        }
        if mode() == Mode::Compute {
            let mut program = self.program.lock().unwrap_or_else(|e| e.into_inner());
            let program = program.get_or_insert_with(|| {
                unsafe { make(gl) }
                    .inspect_err(|e| log::warn!("GL: no compute copies ({e}); waiting instead"))
                    .ok()
            });
            if let (Some(program), Some(src), Some(dst)) = (program, src.raw, dst.raw) {
                unsafe { dispatch(gl, program, src, dst, copy) };
                return true;
            }
        }
        if !core::mem::replace(waited, true) {
            let _part = super::gl_stats::time(super::gl_stats::Part::Finish);
            unsafe { gl.finish() };
        }
        false
    }

    pub(super) unsafe fn destroy(&self, gl: &glow::Context) {
        let mut program = self.program.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(Some(program)) = program.take() {
            unsafe { gl.delete_program(program.raw) };
        }
    }
}

unsafe fn make(gl: &glow::Context) -> Result<Program, String> {
    let version = if gl.version().is_embedded {
        "#version 310 es\nprecision highp int;"
    } else {
        "#version 430"
    };
    unsafe {
        let shader = gl.create_shader(glow::COMPUTE_SHADER)?;
        gl.shader_source(shader, &format!("{version}\n{SHADER}"));
        gl.compile_shader(shader);
        if !gl.get_shader_compile_status(shader) {
            let log = gl.get_shader_info_log(shader);
            gl.delete_shader(shader);
            return Err(log);
        }
        let raw = gl.create_program()?;
        gl.attach_shader(raw, shader);
        gl.link_program(raw);
        gl.delete_shader(shader);
        if !gl.get_program_link_status(raw) {
            let log = gl.get_program_info_log(raw);
            gl.delete_program(raw);
            return Err(log);
        }
        let alignment = gl.get_parameter_i32(glow::SHADER_STORAGE_BUFFER_OFFSET_ALIGNMENT);
        Ok(Program {
            raw,
            from: gl.get_uniform_location(raw, "from"),
            to: gl.get_uniform_location(raw, "to"),
            count: gl.get_uniform_location(raw, "count"),
            alignment: alignment.max(4) as u64,
        })
    }
}

/// Where a range of `words` from byte `offset` is bound: the binding's offset, aligned, its size,
/// and the range's first word within it.
fn window(offset: u64, words: u32, alignment: u64) -> (u64, u64, u32) {
    let start = offset / alignment * alignment;
    let within = offset - start;
    (start, within + u64::from(words) * 4, (within / 4) as u32)
}

unsafe fn dispatch(
    gl: &glow::Context,
    program: &Program,
    src: glow::Buffer,
    dst: glow::Buffer,
    copy: &crate::BufferCopy,
) {
    unsafe {
        // The source was written by the CPU or by a copy before.
        gl.memory_barrier(glow::SHADER_STORAGE_BARRIER_BIT | glow::BUFFER_UPDATE_BARRIER_BIT);
        gl.use_program(Some(program.raw));
        let mut left = (copy.size.get() / 4) as u32;
        let (mut from, mut to) = (copy.src_offset, copy.dst_offset);
        while left > 0 {
            let words = left.min(WORDS);
            for (slot, raw, offset, uniform) in
                [(0, src, from, &program.from), (1, dst, to, &program.to)]
            {
                let (start, size, first) = window(offset, words, program.alignment);
                gl.bind_buffer_range(
                    glow::SHADER_STORAGE_BUFFER,
                    slot,
                    Some(raw),
                    start as i32,
                    size as i32,
                );
                gl.uniform_1_u32(uniform.as_ref(), first);
            }
            gl.uniform_1_u32(program.count.as_ref(), words);
            gl.dispatch_compute(words.div_ceil(GROUP), 1, 1);
            left -= words;
            from += u64::from(words) * 4;
            to += u64::from(words) * 4;
        }
        for slot in [0, 1] {
            gl.bind_buffer_base(glow::SHADER_STORAGE_BUFFER, slot, None);
        }
        gl.use_program(None);
        gl.memory_barrier(
            glow::VERTEX_ATTRIB_ARRAY_BARRIER_BIT
                | glow::ELEMENT_ARRAY_BARRIER_BIT
                | glow::BUFFER_UPDATE_BARRIER_BIT
                | glow::SHADER_STORAGE_BARRIER_BIT,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::window;

    #[test]
    fn a_range_is_bound_from_the_aligned_offset_before_it() {
        assert_eq!(window(0, 10, 256), (0, 40, 0));
        assert_eq!(window(512, 10, 256), (512, 40, 0));
        assert_eq!(window(520, 10, 256), (512, 48, 2));
        assert_eq!(window(252, 1, 256), (0, 256, 63));
    }
}
