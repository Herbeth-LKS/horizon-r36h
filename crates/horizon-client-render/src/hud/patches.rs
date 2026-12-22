//! What the larger atlas patches left in the shared atlas texture, so the same picture is not
//! written there again. The world, server and Realms lists ask for each row's icon every frame.
use crate::font::Patch;
use std::hash::{Hash, Hasher};

/// Patches of fewer texels (glyphs) are written each time: they come once each.
const LEAST: u64 = 32 * 32;
/// Past this many the record starts over.
const MOST: usize = 256;

struct Entry {
    rect: [u32; 4],
    hash: u64,
}

#[derive(Default)]
pub(super) struct Held {
    texture: Option<wgpu::Texture>,
    entries: Vec<Entry>,
}

impl Held {
    /// Patches go into `texture` from here on; another texture holds none of them yet.
    pub fn of(&mut self, texture: &wgpu::Texture) {
        if self.texture.as_ref() != Some(texture) {
            self.entries.clear();
            self.texture = Some(texture.clone());
        }
    }

    pub fn forget(&mut self) {
        self.entries.clear();
    }

    /// Whether `patch` has to be written: not where the texture already holds these texels.
    pub fn takes(&mut self, patch: &Patch) -> bool {
        let rect = [patch.x, patch.y, patch.width, patch.height];
        let large = u64::from(patch.width) * u64::from(patch.height) >= LEAST;
        let hash = if large {
            let mut hasher = std::hash::DefaultHasher::new();
            patch.rgba.hash(&mut hasher);
            hasher.finish()
        } else {
            0
        };
        if large
            && (self.entries.iter()).any(|entry| entry.rect == rect && entry.hash == hash)
        {
            return false;
        }
        self.entries.retain(|entry| !overlap(entry.rect, rect));
        if large {
            if self.entries.len() >= MOST {
                self.entries.clear();
            }
            self.entries.push(Entry { rect, hash });
        }
        true
    }
}

fn overlap(a: [u32; 4], b: [u32; 4]) -> bool {
    a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patch(x: u32, side: u32, value: u8) -> Patch {
        Patch {
            x,
            y: 0,
            width: side,
            height: side,
            rgba: vec![value; (side * side * 4) as usize],
        }
    }

    #[test]
    fn a_picture_already_there_is_not_written_again() {
        let mut held = Held::default();
        assert!(held.takes(&patch(0, 64, 1)));
        assert!(held.takes(&patch(64, 64, 1)));
        assert!(!held.takes(&patch(0, 64, 1)));
        assert!(!held.takes(&patch(64, 64, 1)));
        // Another picture in the slot, then the first one back.
        assert!(held.takes(&patch(0, 64, 2)));
        assert!(held.takes(&patch(0, 64, 1)));
        assert!(!held.takes(&patch(64, 64, 1)));
    }

    #[test]
    fn a_small_patch_over_a_picture_makes_it_go_up_again() {
        let mut held = Held::default();
        assert!(held.takes(&patch(0, 64, 1)));
        assert!(held.takes(&patch(10, 8, 3)));
        assert!(held.takes(&patch(10, 8, 3)));
        assert!(held.takes(&patch(0, 64, 1)));
    }

    #[test]
    fn a_lost_frame_writes_its_patches_again() {
        let mut held = Held::default();
        assert!(held.takes(&patch(0, 64, 1)));
        held.forget();
        assert!(held.takes(&patch(0, 64, 1)));
    }
}
