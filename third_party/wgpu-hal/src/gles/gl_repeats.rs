//! Skipping GL state that is already set (`WGPU_GLES_SKIP_REPEATS=1`).
//!
//! The encoder writes a pipeline's and a bind group's whole state each time they are set, and the
//! Mali blob does the work of each call, and of the next draw that validates it, even when
//! nothing changed. This remembers the last command of each piece of state within one command
//! buffer, where only the queue touches GL (it holds the context), and says when a command would
//! set it to what it is. Any command not known to leave this state alone forgets all of it.

use super::Command as C;

const SLOTS: usize = 32;
/// Pieces of state with one value: program, primitive, depth, bias, depth and stencil tests,
/// viewport, scissor, blend constant, color target.
const SINGLE: usize = 9;

type Last<'a, const N: usize> = [Option<&'a C>; N];

pub(super) struct Repeats<'a> {
    on: bool,
    single: Last<'a, SINGLE>,
    textures: Last<'a, SLOTS>,
    samplers: Last<'a, SLOTS>,
    buffers: Last<'a, SLOTS>,
    vertex_buffers: Last<'a, SLOTS>,
}

/// What is left to do of a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Left {
    All,
    Nothing,
    /// A vertex buffer moved, with the same step mode: no need to set its divisor.
    VertexBufferOnly,
}

impl<'a> Repeats<'a> {
    pub(super) fn new() -> Self {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        Self::with(*ON.get_or_init(|| {
            let on = std::env::var("WGPU_GLES_SKIP_REPEATS").is_ok_and(|v| v == "1");
            if on {
                log::info!("GL: state that is already set is skipped");
            }
            on
        }))
    }

    fn with(on: bool) -> Self {
        Self {
            on,
            single: [None; SINGLE],
            textures: [None; SLOTS],
            samplers: [None; SLOTS],
            buffers: [None; SLOTS],
            vertex_buffers: [None; SLOTS],
        }
    }

    pub(super) fn left(&mut self, command: &'a C) -> Left {
        if !self.on {
            return Left::All;
        }
        let last = match *command {
            C::Draw { .. }
            | C::DrawIndexed { .. }
            | C::SetIndexBuffer(_)
            | C::SetImmediates { .. }
            | C::SetStencilFunc { .. }
            | C::SetStencilOps { .. } => return Left::All,
            C::SetProgram(_) => Some(&mut self.single[0]),
            C::SetPrimitive(_) => Some(&mut self.single[1]),
            C::SetDepth(_) => Some(&mut self.single[2]),
            C::SetDepthBias(_) => Some(&mut self.single[3]),
            C::ConfigureDepthStencil(_) => Some(&mut self.single[4]),
            C::SetViewport { .. } => Some(&mut self.single[5]),
            C::SetScissor(_) => Some(&mut self.single[6]),
            C::SetBlendConstant(_) => Some(&mut self.single[7]),
            C::SetColorTarget {
                draw_buffer_index: None,
                ..
            } => Some(&mut self.single[8]),
            C::BindSampler(slot, _) => self.samplers.get_mut(slot as usize),
            C::BindBuffer {
                target: glow::UNIFORM_BUFFER,
                slot,
                ..
            } => self.buffers.get_mut(slot as usize),
            C::SetVertexBuffer { index, .. } => self.vertex_buffers.get_mut(index as usize),
            C::BindTexture { slot, texture, .. } => {
                // The mip range is the texture's, not the slot's: another slot's binding of the
                // same texture may be changing it.
                for (i, other) in self.textures.iter_mut().enumerate() {
                    if i != slot as usize
                        && matches!(other, Some(C::BindTexture { texture: t, .. }) if *t == texture)
                    {
                        *other = None;
                    }
                }
                self.textures.get_mut(slot as usize)
            }
            _ => None,
        };
        let Some(last) = last else {
            *self = Self::with(true);
            return Left::All;
        };
        match last.replace(command) {
            Some(before) => compare(before, command),
            None => Left::All,
        }
    }
}

fn rect(r: &crate::Rect<i32>) -> [i32; 4] {
    [r.x, r.y, r.w, r.h]
}

/// What `now` changes, after `before` set the same piece of state.
fn compare(before: &C, now: &C) -> Left {
    let same = match (before, now) {
        (C::SetProgram(a), C::SetProgram(b)) => a == b,
        (C::SetPrimitive(a), C::SetPrimitive(b)) => a == b,
        (C::SetDepth(a), C::SetDepth(b)) => a.function == b.function && a.mask == b.mask,
        (C::SetDepthBias(a), C::SetDepthBias(b)) => a == b,
        (C::ConfigureDepthStencil(a), C::ConfigureDepthStencil(b)) => a == b,
        (
            C::SetViewport { rect: a, depth: d },
            C::SetViewport { rect: b, depth: e },
        ) => rect(a) == rect(b) && d == e,
        (C::SetScissor(a), C::SetScissor(b)) => rect(a) == rect(b),
        (C::SetBlendConstant(a), C::SetBlendConstant(b)) => a == b,
        (C::SetColorTarget { desc: a, .. }, C::SetColorTarget { desc: b, .. }) => a == b,
        (C::BindSampler(_, a), C::BindSampler(_, b)) => a == b,
        (
            C::BindBuffer {
                buffer: a,
                offset: o,
                size: s,
                ..
            },
            C::BindBuffer {
                buffer: b,
                offset: p,
                size: t,
                ..
            },
        ) => a == b && o == p && s == t,
        (
            C::BindTexture {
                texture: a,
                target: t,
                aspects: x,
                mip_levels: m,
                ..
            },
            C::BindTexture {
                texture: b,
                target: u,
                aspects: y,
                mip_levels: n,
                ..
            },
        ) => a == b && t == u && x == y && m == n,
        (
            C::SetVertexBuffer {
                buffer: a,
                buffer_desc: d,
                ..
            },
            C::SetVertexBuffer {
                buffer: b,
                buffer_desc: e,
                ..
            },
        ) => {
            if d.step != e.step {
                return Left::All;
            }
            if a.raw != b.raw || a.offset != b.offset || d.stride != e.stride {
                return Left::VertexBufferOnly;
            }
            true
        }
        _ => false,
    };
    if same { Left::Nothing } else { Left::All }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;
    use core::num::NonZeroU32;

    fn texture(slot: u32, name: u32, levels: core::ops::Range<u32>) -> C {
        C::BindTexture {
            slot,
            texture: glow::NativeTexture(NonZeroU32::new(name).unwrap()),
            target: glow::TEXTURE_2D,
            aspects: crate::FormatAspects::COLOR,
            mip_levels: levels,
        }
    }

    fn vertices(offset: u64, step: wgt::VertexStepMode) -> C {
        C::SetVertexBuffer {
            index: 1,
            buffer: super::super::BufferBinding {
                raw: glow::NativeBuffer(NonZeroU32::new(7).unwrap()),
                offset,
            },
            buffer_desc: super::super::VertexBufferDesc { step, stride: 16 },
        }
    }

    fn run(commands: &[C]) -> Vec<Left> {
        let mut repeats = Repeats::with(true);
        commands.iter().map(|c| repeats.left(c)).collect()
    }

    #[test]
    fn only_what_is_already_set_is_skipped() {
        use Left::*;
        let program = |n| C::SetProgram(glow::NativeProgram(NonZeroU32::new(n).unwrap()));
        assert_eq!(
            run(&[program(1), program(1), program(2), program(1)]),
            [All, Nothing, All, All]
        );
        let instance = wgt::VertexStepMode::Instance;
        assert_eq!(
            run(&[
                vertices(0, instance),
                vertices(16, instance),
                vertices(16, instance),
                vertices(16, wgt::VertexStepMode::Vertex),
            ]),
            [All, VertexBufferOnly, Nothing, All]
        );
    }

    #[test]
    fn a_texture_bound_elsewhere_with_other_mips_is_bound_again() {
        use Left::*;
        assert_eq!(
            run(&[
                texture(0, 5, 0..1),
                texture(0, 5, 0..1),
                texture(1, 5, 0..4),
                texture(0, 5, 0..1),
            ]),
            [All, Nothing, All, All]
        );
    }

    #[test]
    fn a_command_that_may_touch_the_state_forgets_it() {
        use Left::*;
        assert_eq!(
            run(&[
                texture(0, 5, 0..1),
                C::ResetFramebuffer { is_default: false },
                texture(0, 5, 0..1),
            ]),
            [All, All, All]
        );
    }
}
