//! Surfaces split into small images.
//!
//! `iced_tiny_skia` draws in full every image touching a damaged region, so one image per panel
//! made every redraw slow.

use std::collections::HashMap;
use std::hash::Hash;
use std::rc::Rc;

use iced::Rectangle;
use iced::advanced::image as adv_image;

/// Area of a surface, relative to its top-left corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Piece {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

pub(crate) type Pieces = Rc<[(Piece, adv_image::Handle)]>;

/// Bounded LRU cache of the pieces of every surface on screen.
pub(crate) struct PieceCache<K> {
    map: HashMap<K, (u64, Pieces)>,
    tick: u64,
    max_entries: usize,
}

impl<K: Copy + Eq + Hash> PieceCache<K> {
    pub fn new(max_entries: usize) -> Self {
        Self {
            map: HashMap::new(),
            tick: 0,
            max_entries,
        }
    }

    pub fn get_or_build(&mut self, key: K, build: impl FnOnce() -> Pieces) -> Pieces {
        self.tick = self.tick.wrapping_add(1);
        if let Some((used, pieces)) = self.map.get_mut(&key) {
            *used = self.tick;
            return pieces.clone();
        }
        if self.map.len() >= self.max_entries
            && let Some(oldest_key) = self
                .map
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| *k)
        {
            self.map.remove(&oldest_key);
        }
        let pieces = build();
        self.map.insert(key, (self.tick, pieces.clone()));
        pieces
    }
}

/// A `w` x `h` plate, with `pad` pixels of shadow around it. Its picture only changes within
/// `reach` pixels of its edge: the rest is its empty or plain centre.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Frame {
    full_w: u32,
    full_h: u32,
    corner: u32,
    edge: u32,
}

impl Frame {
    pub fn new(w: u32, h: u32, radius: f32, pad: u32, reach: u32) -> Self {
        let radius = radius.min(w as f32 / 2.0).min(h as f32 / 2.0);
        Self {
            full_w: w + pad * 2,
            full_h: h + pad * 2,
            corner: pad + radius.ceil() as u32 + reach,
            edge: pad + reach,
        }
    }

    /// Pieces around the centre.
    pub fn border(&self) -> Vec<Piece> {
        let (columns, rows) = (self.split(self.full_w), self.split(self.full_h));
        let mut pieces = Vec::new();
        for &(x, w, corner_x) in &columns {
            for &(y, h, corner_y) in &rows {
                if corner_x && corner_y {
                    pieces.push(Piece { x, y, w, h });
                }
            }
            if !corner_x {
                let bands = self.bands(self.full_h);
                pieces.extend(bands.iter().map(|&(y, h)| Piece { x, y, w, h }));
            }
        }
        for &(y, h, corner_y) in &rows {
            if !corner_y {
                let bands = self.bands(self.full_w);
                pieces.extend(bands.iter().map(|&(x, w)| Piece { x, y, w, h }));
            }
        }
        pieces
    }

    /// Pieces of the centre, as small as the border ones are.
    pub fn centre(&self) -> Vec<Piece> {
        const SIDE: u32 = 128;
        let Self {
            full_w,
            full_h,
            corner,
            edge,
        } = *self;
        let split_x = full_w > corner * 2;
        let split_y = full_h > corner * 2;
        let mut areas = Vec::new();
        if split_x && full_h > edge * 2 {
            areas.push((corner, edge, full_w - corner * 2, full_h - edge * 2));
        }
        if split_y && full_w > edge * 2 {
            let (y, h) = (corner, full_h - corner * 2);
            if split_x {
                areas.push((edge, y, corner - edge, h));
                areas.push((full_w - corner, y, corner - edge, h));
            } else {
                areas.push((edge, y, full_w - edge * 2, h));
            }
        }
        let mut pieces = Vec::new();
        for (x, y, w, h) in areas {
            for top in (0..h).step_by(SIDE as usize) {
                for left in (0..w).step_by(SIDE as usize) {
                    pieces.push(Piece {
                        x: x + left,
                        y: y + top,
                        w: SIDE.min(w - left),
                        h: SIDE.min(h - top),
                    });
                }
            }
        }
        pieces
    }

    /// Spans from the start to the end of a side, and whether they belong to a corner.
    fn split(&self, full: u32) -> Vec<(u32, u32, bool)> {
        let corner = self.corner;
        if full > corner * 2 {
            vec![
                (0, corner, true),
                (corner, full - corner * 2, false),
                (full - corner, corner, true),
            ]
        } else {
            vec![(0, full, true)]
        }
    }

    /// Both bands along the sides, or everything when they would meet.
    fn bands(&self, full: u32) -> Vec<(u32, u32)> {
        if full > self.edge * 2 {
            vec![(0, self.edge), (full - self.edge, self.edge)]
        } else {
            vec![(0, full)]
        }
    }
}

/// Draw one piece, asking for the straight RGBA of each pixel centre.
pub(crate) fn rasterize(piece: Piece, pixel: impl Fn(f32, f32) -> [u8; 4]) -> adv_image::Handle {
    let mut rgba = vec![0u8; piece.w as usize * piece.h as usize * 4];
    for (i, out) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let x = piece.x + i as u32 % piece.w;
        let y = piece.y + i as u32 / piece.w;
        *out = pixel(x as f32 + 0.5, y as f32 + 0.5);
    }
    adv_image::Handle::from_rgba(piece.w, piece.h, rgba)
}

/// Plain pieces of one colour; those of the same size share their picture.
pub(crate) fn plain(pieces: Vec<Piece>, color: [u8; 4]) -> Vec<(Piece, adv_image::Handle)> {
    let mut handles = HashMap::new();
    pieces
        .into_iter()
        .map(|piece| {
            let handle = handles
                .entry((piece.w, piece.h))
                .or_insert_with(|| rasterize(piece, |_, _| color));
            (piece, handle.clone())
        })
        .collect()
}

/// Draw the pieces of a surface whose plate is at `bounds`, with `pad` pixels around it.
pub(crate) fn draw(
    renderer: &mut iced::Renderer,
    pieces: &Pieces,
    bounds: Rectangle,
    pad: u32,
    opacity: f32,
    viewport: &Rectangle,
) {
    use iced::advanced::image::Renderer as _;

    // Whole coordinates: the renderer truncates them one piece at a time.
    let x = bounds.x.round() - pad as f32;
    let y = bounds.y.round() - pad as f32;
    // tiny-skia draws images without a transform one pixel too large when they start before the
    // window. This scale is too small to be seen, but is a transform; the pieces share it to meet.
    // What starts before the window also starts before the viewport, which follows scrolling.
    let scale = if x < viewport.x || y < viewport.y {
        0.99999
    } else {
        1.0
    };
    for (piece, handle) in pieces.iter() {
        let bounds = Rectangle {
            x: x + piece.x as f32,
            y: y + piece.y as f32,
            width: piece.w as f32 * scale,
            height: piece.h as f32 * scale,
        };
        if !bounds.intersects(viewport) {
            continue;
        }
        renderer.draw_image(
            adv_image::Image {
                handle: handle.clone(),
                filter_method: adv_image::FilterMethod::Linear,
                rotation: iced::Radians(0.0),
                border_radius: 0.0.into(),
                opacity,
                snap: false,
            },
            bounds,
            *viewport,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn border_and_centre_cover_the_surface_exactly_once() {
        for (w, h, radius, pad, reach) in [
            (300, 200, 28.0, 20, 4),
            (90, 42, 14.0, 20, 4),
            (20, 20, 10.0, 20, 4),
            (300, 24, 12.0, 20, 4),
            (40, 300, 999.0, 20, 4),
            (700, 400, 16.0, 0, 27),
            (300, 50, 4.0, 12, 24),
            (50, 300, 4.0, 12, 24),
            (1, 1, 16.0, 1, 3),
        ] {
            let frame = Frame::new(w, h, radius, pad, reach);
            let (border, centre) = (frame.border(), frame.centre());
            let covers = |pieces: &[Piece], x: u32, y: u32| {
                let inside =
                    |p: &&Piece| (p.x..p.x + p.w).contains(&x) && (p.y..p.y + p.h).contains(&y);
                pieces.iter().filter(inside).count()
            };
            let (bx, by) = (w as f32 * 0.5, h as f32 * 0.5);
            for y in 0..h + pad * 2 {
                for x in 0..w + pad * 2 {
                    let (in_border, in_centre) = (covers(&border, x, y), covers(&centre, x, y));
                    assert_eq!(in_border + in_centre, 1, "{w}x{h}: {x},{y}");
                    // The centre is further from the edge than the picture reaches.
                    if in_centre == 1 {
                        let px = x as f32 + 0.5 - pad as f32 - bx;
                        let py = y as f32 + 0.5 - pad as f32 - by;
                        let sd = crate::neumorphic::sd_round_rect(
                            px,
                            py,
                            bx,
                            by,
                            radius.min(bx).min(by),
                        );
                        assert!(sd < -(reach as f32), "{w}x{h}: {x},{y} is {sd}");
                    }
                }
            }
        }
    }
}
