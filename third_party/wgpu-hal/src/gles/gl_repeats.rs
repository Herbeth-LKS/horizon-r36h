//! Skipping GL state that is already set (`WGPU_GLES_SKIP_REPEATS=1`, or `2` for more of it).
//!
//! The encoder writes a pipeline's and a bind group's whole state each time they are set, and the
//! Mali blob does the work of each call, and of the next draw that validates it, even when
//! nothing changed. This remembers the last command of each piece of state within one command
//! buffer, where only the queue touches GL (it holds the context), and says when a command would
//! set it to what it is. Any command not known to leave this state alone forgets all of it.
//!
//! With 1, a pipeline's vertex attributes are such a command, so each change of pipeline forgot
//! everything. With 2 they are remembered too, as are the index buffer and the mip range each
//! texture was last given, the commands that touch none of this are known, and a pass takes off
//! the framebuffer only what the pass before it left there (`detaches_only_attached`).

use super::Command as C;

const SLOTS: usize = 32;
/// Pieces of state with one value: program, primitive, depth, bias, depth and stencil tests,
/// viewport, scissor, blend constant, color target, index buffer.
const SINGLE: usize = 10;
/// Textures whose mip range is remembered.
const RANGES: usize = 16;

type Last<'a, const N: usize> = [Option<&'a C>; N];

/// `WGPU_GLES_SKIP_REPEATS`: 0 (off), 1 or 2.
fn level() -> u8 {
    static LEVEL: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *LEVEL.get_or_init(|| {
        let level = match std::env::var("WGPU_GLES_SKIP_REPEATS").as_deref() {
            Ok("1") => 1,
            Ok("2") => 2,
            _ => 0,
        };
        if level > 0 {
            log::info!("GL: state that is already set is skipped (level {level})");
        }
        level
    })
}

/// Whether a pass takes off the framebuffer only what was attached to it, not every slot.
pub(super) fn detaches_only_attached() -> bool {
    level() >= 2
}

pub(super) struct Repeats<'a> {
    level: u8,
    single: Last<'a, SINGLE>,
    textures: Last<'a, SLOTS>,
    samplers: Last<'a, SLOTS>,
    buffers: Last<'a, SLOTS>,
    vertex_buffers: Last<'a, SLOTS>,
    attributes: Last<'a, SLOTS>,
    /// The last binding of each of the last textures bound, wherever it was.
    ranges: Last<'a, RANGES>,
    next_range: usize,
}

/// What is left to do of a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Left {
    All,
    Nothing,
    /// A vertex buffer moved, with the same step mode: no need to set its divisor.
    VertexBufferOnly,
    /// A texture bound with the mip range it already has.
    TextureOnly,
}

impl<'a> Repeats<'a> {
    pub(super) fn new() -> Self {
        Self::with(level())
    }

    fn with(level: u8) -> Self {
        Self {
            level,
            single: [None; SINGLE],
            textures: [None; SLOTS],
            samplers: [None; SLOTS],
            buffers: [None; SLOTS],
            vertex_buffers: [None; SLOTS],
            attributes: [None; SLOTS],
            ranges: [None; RANGES],
            next_range: 0,
        }
    }

    pub(super) fn left(&mut self, command: &'a C) -> Left {
        if self.level == 0 {
            return Left::All;
        }
        if self.level >= 2 {
            match *command {
                // None of these touches what is remembered here.
                C::PushDebugGroup(_)
                | C::PopDebugGroup
                | C::InsertDebugMarker(_)
                | C::GpuTimeBegin(_)
                | C::GpuTimeEnd
                | C::SetAlphaToCoverage(_)
                | C::SetDrawColorBuffers(_)
                | C::BindAttachment { .. }
                | C::InvalidateAttachments(_)
                | C::ClearColorU(..)
                | C::ClearColorI(..)
                | C::ClearDepth(_)
                | C::ClearStencil(_)
                | C::ClearDepthAndStencil(..) => return Left::All,
                // The Mesa workaround clears with a shader, a program and tests of its own.
                C::ClearColorF { .. } => {
                    self.single = [None; SINGLE];
                    return Left::All;
                }
                // A new pass: masks and tests are reset, and the textures it samples, maybe just
                // drawn to, are bound again.
                C::ResetFramebuffer { .. } => {
                    self.single = [None; SINGLE];
                    self.textures = [None; SLOTS];
                    return Left::All;
                }
                _ => {}
            }
        }
        let last = match *command {
            C::Draw { .. }
            | C::DrawIndexed { .. }
            | C::SetImmediates { .. }
            | C::SetStencilFunc { .. }
            | C::SetStencilOps { .. } => return Left::All,
            C::SetIndexBuffer(_) if self.level == 1 => return Left::All,
            C::SetIndexBuffer(_) => Some(&mut self.single[9]),
            C::SetVertexAttribute {
                buffer: None,
                attribute_desc: ref vat,
                ..
            } if self.level >= 2 => self.attributes.get_mut(vat.location as usize),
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
            *self = Self::with(self.level);
            return Left::All;
        };
        let left = match last.replace(command) {
            Some(before) => compare(before, command),
            None => Left::All,
        };
        if self.level >= 2 && left == Left::All && self.has_range(command) {
            return Left::TextureOnly;
        }
        left
    }

    /// Whether `command` binds a texture with the mip range it already has; remembers its range.
    fn has_range(&mut self, command: &'a C) -> bool {
        let C::BindTexture { texture, .. } = *command else {
            return false;
        };
        for last in self.ranges.iter_mut().flatten() {
            if matches!(**last, C::BindTexture { texture: t, .. } if t == texture) {
                return compare(core::mem::replace(last, command), command) == Left::Nothing;
            }
        }
        self.ranges[self.next_range] = Some(command);
        self.next_range = (self.next_range + 1) % RANGES;
        false
    }
}

fn rect(r: &crate::Rect<i32>) -> [i32; 4] {
    [r.x, r.y, r.w, r.h]
}

/// What `now` changes, after `before` set the same piece of state.
fn compare(before: &C, now: &C) -> Left {
    let same = match (before, now) {
        (C::SetProgram(a), C::SetProgram(b)) => a == b,
        (C::SetIndexBuffer(a), C::SetIndexBuffer(b)) => a == b,
        (
            C::SetVertexAttribute {
                attribute_desc: a, ..
            },
            C::SetVertexAttribute {
                attribute_desc: b, ..
            },
        ) => a == b,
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
        run_at(1, commands)
    }

    fn run_at(level: u8, commands: &[C]) -> Vec<Left> {
        let mut repeats = Repeats::with(level);
        commands.iter().map(|c| repeats.left(c)).collect()
    }

    fn attribute(location: u32, offset: u32) -> C {
        C::SetVertexAttribute {
            buffer: None,
            buffer_desc: Default::default(),
            attribute_desc: super::super::AttributeDesc {
                location,
                offset,
                ..Default::default()
            },
        }
    }

    #[test]
    fn a_change_of_pipeline_forgets_nothing_at_level_2() {
        use Left::*;
        let commands = [
            texture(0, 5, 0..1),
            attribute(0, 0),
            attribute(1, 12),
            texture(0, 5, 0..1),
            attribute(0, 0),
            attribute(1, 16),
        ];
        assert_eq!(run_at(1, &commands), [All; 6]);
        assert_eq!(
            run_at(2, &commands),
            [All, All, All, Nothing, Nothing, All]
        );
    }

    #[test]
    fn a_texture_keeps_its_mips_wherever_it_is_bound() {
        use Left::*;
        assert_eq!(
            run_at(
                2,
                &[
                    texture(0, 5, 0..1),
                    texture(0, 6, 0..1),
                    texture(0, 5, 0..1),
                    texture(1, 5, 0..4),
                    texture(0, 5, 0..4),
                    texture(0, 5, 0..1),
                    texture(1, 5, 0..1),
                ]
            ),
            [All, All, TextureOnly, All, TextureOnly, All, TextureOnly]
        );
    }

    #[test]
    fn a_new_pass_sets_its_tests_and_textures_again_and_a_copy_everything() {
        use Left::*;
        let index = || C::SetIndexBuffer(glow::NativeBuffer(NonZeroU32::new(3).unwrap()));
        let program = || C::SetProgram(glow::NativeProgram(NonZeroU32::new(3).unwrap()));
        assert_eq!(
            run_at(
                2,
                &[
                    program(),
                    index(),
                    index(),
                    attribute(0, 0),
                    texture(0, 5, 0..1),
                    C::ResetFramebuffer { is_default: false },
                    program(),
                    index(),
                    attribute(0, 0),
                    texture(0, 5, 0..1),
                    C::TextureBarrier(wgt::TextureUses::RESOURCE),
                    attribute(0, 0),
                    texture(0, 5, 0..1),
                ]
            ),
            [
                All, All, Nothing, All, All, All, All, All, Nothing, TextureOnly, All, All, All
            ]
        );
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
