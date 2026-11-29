//! Ships as voxel models (MagicaVoxel `.vox`), drawn top-down. A model is
//! read once into a sprite per owner: its top voxels, lit a little by height,
//! with the grey hull tinted in the owner's colour and the coloured details
//! (lights, cannons) kept, only nudged toward it. Forward is the model's +y
//! (its bow); a sprite is turned to the ship's heading when drawn.

use std::sync::OnceLock;

use super::dominion::{INDEPENDENT_COLOR, Owner, SIDE_COLORS};
use crate::voronoi::Vec2;
use crate::voronoi::raster::{Canvas, Rgb};

const MOTHERSHIP_VOX: &[u8] = include_bytes!("../../assets/voxel/mothership.vox");
const SHIP_VOX: &[u8] = include_bytes!("../../assets/voxel/ship.vox");

/// A model's voxels, from its first model: the size, the cells (x, y, z,
/// palette index), and the palette (entry `i` is index `i + 1`).
struct Model {
    size: [u32; 3],
    cells: Vec<(u32, u32, u32, u8)>,
    palette: Vec<[u8; 4]>,
}

fn u32_at(b: &[u8], p: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(p..p + 4)?.try_into().ok()?))
}

/// Reads the chunks between `start` and `end`: MAIN and PACK hold children;
/// SIZE and XYZI are taken from the first model only.
fn walk(b: &[u8], start: usize, end: usize, m: &mut Model) -> Option<()> {
    let mut p = start;
    while p + 12 <= end {
        let id = b.get(p..p + 4)?;
        let content = u32_at(b, p + 4)? as usize;
        let children = u32_at(b, p + 8)? as usize;
        let body = p + 12;
        match id {
            b"SIZE" if m.cells.is_empty() => m.size = [u32_at(b, body)?, u32_at(b, body + 4)?, u32_at(b, body + 8)?],
            b"XYZI" if m.cells.is_empty() => {
                let n = u32_at(b, body)? as usize;
                for k in 0..n {
                    let q = body + 4 + 4 * k;
                    m.cells.push((*b.get(q)? as u32, *b.get(q + 1)? as u32, *b.get(q + 2)? as u32, *b.get(q + 3)?));
                }
            }
            b"RGBA" => {
                m.palette = (0..256).map(|k| -> Option<[u8; 4]> { b.get(body + 4 * k..body + 4 * k + 4)?.try_into().ok() }).collect::<Option<Vec<_>>>()?;
            }
            b"MAIN" | b"PACK" => walk(b, body + content, body + content + children, m)?,
            _ => {}
        }
        p = body + content + children;
    }
    Some(())
}

fn read(bytes: &[u8]) -> Option<Model> {
    if bytes.get(0..4)? != b"VOX " {
        return None;
    }
    let mut m = Model { size: [0; 3], cells: Vec::new(), palette: Vec::new() };
    walk(bytes, 8, bytes.len(), &mut m)?;
    (!m.cells.is_empty() && m.palette.len() == 256).then_some(m)
}

/// A top-down picture of a ship: `len` texels along its bow (model y) and
/// `wid` across it (model x). `None` is empty space.
pub struct Sprite {
    pub len: usize,
    pub wid: usize,
    pub px: Vec<Option<Rgb>>,
}

impl Sprite {
    fn at(&self, u: usize, v: usize) -> Option<Rgb> {
        self.px[u * self.wid + v]
    }
}

/// The team colour a hull takes: grey hull shaded by its brightness; the
/// coloured details are nudged toward it.
fn tint(c: Rgb, team: Rgb) -> Rgb {
    let (r, g, b) = (c[0] as f32, c[1] as f32, c[2] as f32);
    let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
    if hi - lo < 40.0 {
        let k = 0.35 + 0.65 * (hi / 255.0);
        [0, 1, 2].map(|i| (team[i] as f32 * k).round().min(255.0) as u8)
    } else {
        [0, 1, 2].map(|i| (c[i] as f32 * 0.7 + team[i] as f32 * 0.3).round() as u8)
    }
}

fn sprite(m: &Model, team: Rgb) -> Sprite {
    let [sx, sy, sz] = m.size.map(|v| v as usize);
    let mut top: Vec<Option<(u32, u8)>> = vec![None; sx * sy];
    for &(x, y, z, i) in &m.cells {
        let slot = &mut top[y as usize * sx + x as usize];
        if slot.is_none_or(|(hz, _)| z > hz) {
            *slot = Some((z, i));
        }
    }
    let mut px = vec![None; sx * sy];
    for u in 0..sy {
        for v in 0..sx {
            // Lateral: the sprite's v is the model's x, so starboard is on
            // the same side as the model's +x (a mirror-free turn).
            if let Some((z, i)) = top[u * sx + v] {
                let base = m.palette[i as usize - 1];
                let lit = 0.72 + 0.28 * (z as f32 / sz.max(1) as f32);
                let c = [0, 1, 2].map(|k| (base[k] as f32 * lit).round() as u8);
                px[u * sx + v] = Some(tint(c, team));
            }
        }
    }
    Sprite { len: sy, wid: sx, px }
}

/// The owner's sprites: a ship and a mothership.
pub struct Art {
    pub ship: [Sprite; 3],
    pub mothership: [Sprite; 3],
}

/// Which of the three owner slots an owner draws in: Blue, Red, Independent.
pub fn slot(o: Owner) -> usize {
    match o {
        Owner::Side(s) => s.min(1),
        Owner::Independent => 2,
    }
}

fn team(slot: usize) -> Rgb {
    match slot {
        0 | 1 => SIDE_COLORS[slot],
        _ => INDEPENDENT_COLOR,
    }
}

static ART: OnceLock<Art> = OnceLock::new();

/// The sprites, read from the models the first time.
pub fn art() -> &'static Art {
    ART.get_or_init(|| {
        let ship = read(SHIP_VOX).expect("assets/voxel/ship.vox is a MagicaVoxel model");
        let mothership = read(MOTHERSHIP_VOX).expect("assets/voxel/mothership.vox is a MagicaVoxel model");
        Art {
            ship: [0, 1, 2].map(|s| sprite(&ship, team(s))),
            mothership: [0, 1, 2].map(|s| sprite(&mothership, team(s))),
        }
    })
}

/// Draws `sprite` centred on `centre`, its bow at `heading` (radians, the
/// same as a ship's facing), `length` pixels long.
pub fn draw(c: &mut Canvas, sprite: &Sprite, centre: Vec2, heading: f32, length: f32) {
    let (fx, fy) = (heading.cos(), heading.sin());
    // Lateral: the facing turned a quarter turn (the sprite's v runs along it).
    let (px_, py_) = (-fy, fx);
    let texel = length / sprite.len as f32;
    let half = (length.max(sprite.wid as f32 * texel)) * 0.5 + 1.0;
    let (x0, x1) = ((centre.x - half).floor() as i32, (centre.x + half).ceil() as i32);
    let (y0, y1) = ((centre.y - half).floor() as i32, (centre.y + half).ceil() as i32);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let (dx, dy) = (x as f32 + 0.5 - centre.x, y as f32 + 0.5 - centre.y);
            let u = (dx * fx + dy * fy) / texel + sprite.len as f32 * 0.5;
            let v = (dx * px_ + dy * py_) / texel + sprite.wid as f32 * 0.5;
            if u < 0.0 || v < 0.0 {
                continue;
            }
            let (u, v) = (u as usize, v as usize);
            if u >= sprite.len || v >= sprite.wid {
                continue;
            }
            if let Some(col) = sprite.at(u, v) {
                c.set(x, y, col);
            }
        }
    }
}
