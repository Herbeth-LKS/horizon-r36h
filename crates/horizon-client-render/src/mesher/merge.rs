//! Merging a section's whole-block solid faces into larger quads (`HORIZON_TERRAIN_MERGE=1`).
//!
//! A run of faces that look the same (one sprite, colour, light and tint on every corner, the
//! same UV orientation) and lie side by side on one plane becomes one quad, its UVs counting
//! blocks from the corner: the terrain shaders take the sprite again per block (`tile_uv`), as
//! the separate faces did. The picture is the same; the GPU walks fewer vertices, the cost the
//! Mali-G31 pays most for on the R36H (memory traffic per vertex, not pixels).
//!
//! UVs past one block don't fit `UV_STEPS` fixed point, so a merged quad writes them as whole
//! blocks above it: `1` is `UV_STEPS` as before, `n >= 2` is `UV_STEPS - 1 + n` (`merged_uv`),
//! and `terrain.wgsl`'s `terrain_uv` reads them back. No other face has a UV past 1 (the
//! shaders would wrap it already).
//!
//! Faces sharing their place on a plane with another (a grass block's side and its overlay)
//! stay as they are: drawn over one another, merged pieces of the two would round depth apart.

use std::sync::OnceLock;

use super::{TerrainVertex, UV_STEPS};

/// Whether section meshes merge their faces (`HORIZON_TERRAIN_MERGE=1`).
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("HORIZON_TERRAIN_MERGE").is_ok_and(|v| v == "1");
        if on {
            log::info!("Horizon mesher: whole-block faces merged into larger quads");
        }
        on
    })
}

const ONE: u16 = UV_STEPS as u16;

/// The most blocks a merged quad spans each way. The fog and the fade in are worked out at a
/// quad's corners and interpolated between: over 8 blocks they stay within a step or two of a
/// face per block, while a flat run still draws with 1/64 of the vertices.
pub const MOST: u8 = 8;

/// A UV of `n` blocks as a merged quad writes it.
pub fn merged_uv(n: u32) -> u16 {
    match n {
        0 => 0,
        1 => ONE,
        n => (u32::from(ONE) - 1 + n).min(u32::from(u16::MAX)) as u16,
    }
}

/// What faces must share to merge, and the shape of each: the plane, the look, and which
/// corner of the block's face each vertex is at, with its UV there.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    axis: u8,
    plane: u32,
    layer: u16,
    color: u32,
    light: u16,
    tint: u32,
    /// Bits `2k` and `2k + 1`: vertex `k`'s corner along the plane's first and second axes.
    corners: u8,
    /// Bits `2k` and `2k + 1`: vertex `k`'s UV, 0 or one sprite, in u and v.
    uvs: u8,
}

/// A face that may merge: its key and the block it covers on its plane.
struct Face {
    key: Key,
    a: u8,
    b: u8,
}

/// The plane axes after `axis`.
fn plane_axes(axis: usize) -> (usize, usize) {
    ((axis + 1) % 3, (axis + 2) % 3)
}

/// Where `q` lies, if on a plane across an axis with a corner on the block grid: the axis,
/// the plane, and that corner (its least along the plane's two axes).
fn place(q: &[TerrainVertex]) -> Option<(u8, u32, u8, u8)> {
    let v0 = q[0];
    let axis = (0..3).find(|&i| q.iter().all(|v| v.pos[i] == v0.pos[i]))?;
    let (ia, ib) = plane_axes(axis);
    let min = |i: usize| q.iter().map(|v| v.pos[i]).fold(f32::INFINITY, f32::min);
    let (a0, b0) = (min(ia), min(ib));
    let on_grid = |c: f32| c.fract() == 0.0 && (0.0..16.0).contains(&c);
    (on_grid(a0) && on_grid(b0)).then_some((axis as u8, v0.pos[axis].to_bits(), a0 as u8, b0 as u8))
}

/// `q` as a face that may merge: a whole block's face, flat-lit, its UVs the whole sprite.
fn face(q: &[TerrainVertex], tint: u32) -> Option<Face> {
    let v0 = q[0];
    if q.iter().any(|v| v.layer != v0.layer || v.color != v0.color || v.light != v0.light) {
        return None;
    }
    let (axis, plane, a, b) = place(q)?;
    let axis = usize::from(axis);
    let (ia, ib) = plane_axes(axis);
    let (a0, b0) = (f32::from(a), f32::from(b));
    let (mut corners, mut uvs, mut seen) = (0u8, 0u8, 0u8);
    for (k, v) in q.iter().enumerate() {
        let da = v.pos[ia] - a0;
        let db = v.pos[ib] - b0;
        if !(da == 0.0 || da == 1.0) || !(db == 0.0 || db == 1.0) {
            return None;
        }
        let corner = u8::from(da == 1.0) | u8::from(db == 1.0) << 1;
        seen |= 1 << corner;
        corners |= corner << (2 * k);
        let bit = |uv: u16| match uv {
            0 => Some(0u8),
            ONE => Some(1),
            _ => None,
        };
        uvs |= (bit(v.uv[0])? | bit(v.uv[1])? << 1) << (2 * k);
    }
    if seen != 0b1111 {
        return None;
    }
    // Each UV must follow one plane axis (either way), the two UVs different ones: the
    // sprite laid once over the block, turned or mirrored.
    let follows = |uv: u8| {
        let value = |k: usize| uvs >> (2 * k + usize::from(uv)) & 1;
        let corner = |k: usize| corners >> (2 * k) & 3;
        (0..2).find(|&axis| {
            let along = |k: usize| corner(k) >> axis & 1;
            (0..4).all(|k| value(k) == along(k)) || (0..4).all(|k| value(k) != along(k))
        })
    };
    let (u, v) = (follows(0)?, follows(1)?);
    if u == v {
        return None;
    }
    Some(Face {
        key: Key {
            axis: axis as u8,
            plane,
            layer: v0.layer,
            color: v0.color,
            light: v0.light,
            tint,
            corners,
            uvs,
        },
        a,
        b,
    })
}

/// The quad covering `w` by `h` blocks from `(a, b)` on `key`'s plane.
fn quad(key: &Key, a: u8, b: u8, w: u8, h: u8) -> [TerrainVertex; 4] {
    let axis = usize::from(key.axis);
    let (ia, ib) = plane_axes(axis);
    let plane = f32::from_bits(key.plane);
    // The UV along the axis it follows counts that axis's blocks.
    let corner = |k: usize| key.corners >> (2 * k) & 3;
    let extent = |uv: usize| {
        let value = |k: usize| key.uvs >> (2 * k + uv) & 1;
        let follows_a = (0..4).all(|k| value(k) == corner(k) & 1)
            || (0..4).all(|k| value(k) != corner(k) & 1);
        u32::from(if follows_a { w } else { h })
    };
    let (eu, ev) = (extent(0), extent(1));
    std::array::from_fn(|k| {
        let c = corner(k);
        let mut pos = [0.0; 3];
        pos[axis] = plane;
        pos[ia] = f32::from(a + (c & 1) * w);
        pos[ib] = f32::from(b + (c >> 1) * h);
        let uv = |i: usize, extent: u32| merged_uv(u32::from(key.uvs >> (2 * k + i) & 1) * extent);
        TerrainVertex {
            pos,
            uv: [uv(0, eu), uv(1, ev)],
            layer: key.layer,
            light: key.light,
            color: key.color,
        }
    })
}

/// Merges `solid`'s faces that can (see the module), keeping `tints` (one per quad, or empty)
/// in step. The faces that stay keep their order; merged ones follow.
pub fn merge_solid(solid: &mut Vec<TerrainVertex>, tints: &mut Vec<u32>) {
    let quads = solid.len() / 4;
    if quads < 2 {
        return;
    }
    if !tints.is_empty() {
        tints.resize(quads, super::packed::UNKNOWN_TINT);
    }
    let tinted = tints.len() == quads;
    let tint_of = |i: usize| if tinted { tints[i] } else { 0 };
    let mut faces: Vec<(Face, usize)> = solid
        .chunks_exact(4)
        .enumerate()
        .filter_map(|(i, q)| face(q, tint_of(i)).map(|f| (f, i)))
        .collect();
    if faces.len() < 2 {
        return;
    }
    // Faces sharing a block's place on a plane with another quad (whatever its look) stay.
    let mut places: Vec<(u8, u32, u8, u8)> = solid.chunks_exact(4).filter_map(place).collect();
    places.sort_unstable();
    let shared = |p: (u8, u32, u8, u8)| {
        let at = places.partition_point(|&q| q < p);
        places.get(at + 1) == Some(&p)
    };
    faces.retain(|(f, _)| !shared((f.key.axis, f.key.plane, f.a, f.b)));
    faces.sort_unstable_by_key(|(f, _)| f.key);
    let mut merged: Vec<[TerrainVertex; 4]> = Vec::new();
    let mut merged_tints: Vec<u32> = Vec::new();
    let mut gone = vec![false; quads];
    let mut start = 0;
    while start < faces.len() {
        let key = faces[start].0.key;
        let end = start + faces[start..].iter().take_while(|(f, _)| f.key == key).count();
        if end - start >= 2 {
            let mut rows = [0u16; 16];
            for (f, i) in &faces[start..end] {
                rows[usize::from(f.b)] |= 1 << f.a;
                gone[*i] = true;
            }
            for b in 0..16u8 {
                while rows[usize::from(b)] != 0 {
                    let row = rows[usize::from(b)];
                    let a = row.trailing_zeros() as u8;
                    let w = ((row >> a).trailing_ones() as u8).min(MOST);
                    let span = (((1u32 << w) - 1) << a) as u16;
                    let mut h = 1u8;
                    while h < MOST && b + h < 16 && rows[usize::from(b + h)] & span == span {
                        h += 1;
                    }
                    for r in b..b + h {
                        rows[usize::from(r)] &= !span;
                    }
                    merged.push(quad(&key, a, b, w, h));
                    merged_tints.push(key.tint);
                }
            }
        }
        start = end;
    }
    if merged.is_empty() {
        return;
    }
    let mut at = 0;
    let mut tint_at = 0;
    for i in 0..quads {
        if !gone[i] {
            solid.copy_within(i * 4..i * 4 + 4, at * 4);
            if tinted {
                tints[tint_at] = tints[i];
                tint_at += 1;
            }
            at += 1;
        }
    }
    solid.truncate(at * 4);
    solid.extend(merged.into_iter().flatten());
    if tinted {
        tints.truncate(tint_at);
        tints.extend(merged_tints);
    }
}
