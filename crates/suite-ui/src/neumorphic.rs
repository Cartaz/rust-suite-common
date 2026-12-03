//! Pixel-exact Dark Neumorphism surface widget (`RaisedSurface` & `InsetSurface`).
//!
//! - `Inset` reproduces the exact 3-layer bevel from `InsetSurface.qml` via crisp vector quads.
//! - `InsetSdf` reproduces the exact directional SDF shader `neumorphic_inset.frag` in pure Rust
//!   with a bounded LRU RGBA cache (including `depth`, `active`, and `selected` orange rim/glow).
//! - `RaisedStrong` / `RaisedSoft` / `RaisedHover` render exact analytical Gaussian SDF dual
//!   shadows (dark lower-right + light upper-left + optional `selected` orange glow) into a
//!   bounded LRU RGBA cache. Only the frame around the plate is drawn, in small pieces:
//!   `iced_tiny_skia` blits every image touching a damaged region in full, so one image per
//!   panel made every redraw slow.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use iced::advanced::image as adv_image;
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::{
    Background, Border, Color, Element, Event, Length, Padding, Rectangle, Shadow, Size, Vector,
    border, mouse,
};

use crate::theme::ThemeTokens;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NeuKind {
    RaisedStrong,
    RaisedSoft,
    RaisedHover,
    Inset,
    InsetSdf,
}

#[derive(Debug, Clone, Copy)]
struct ShadowParams {
    dark_offset: (f32, f32),
    dark_blur: f32,
    dark_alpha: f32,
    light_offset: (f32, f32),
    light_blur: f32,
    light_alpha: f32,
    pad: u32,
}

impl NeuKind {
    fn shadow_params(self) -> Option<ShadowParams> {
        match self {
            Self::RaisedStrong => Some(ShadowParams {
                dark_offset: (8.0, 8.0),
                dark_blur: 14.0,
                dark_alpha: 0.45,
                light_offset: (-6.0, -6.0),
                light_blur: 11.0,
                light_alpha: 0.045,
                pad: 20,
            }),
            Self::RaisedSoft => Some(ShadowParams {
                dark_offset: (3.5, 3.5),
                dark_blur: 8.0,
                dark_alpha: 0.34,
                light_offset: (-3.0, -3.0),
                light_blur: 7.0,
                light_alpha: 0.032,
                pad: 12,
            }),
            Self::RaisedHover => Some(ShadowParams {
                dark_offset: (4.5, 4.5),
                dark_blur: 9.5,
                dark_alpha: 0.36,
                light_offset: (-3.8, -3.8),
                light_blur: 8.0,
                light_alpha: 0.038,
                pad: 14,
            }),
            Self::Inset | Self::InsetSdf => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct CacheKey {
    w: u32,
    h: u32,
    radius_tenths: u16,
    depth_tenths: u16,
    kind: NeuKind,
    active: bool,
    selected: bool,
}

/// Area of a shadow, relative to its top-left corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Piece {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

type Shadows = Rc<[(Piece, adv_image::Handle)]>;

struct ShadowCache {
    map: HashMap<CacheKey, (u64, Shadows)>,
    tick: u64,
    max_entries: usize,
}

impl ShadowCache {
    fn new(max_entries: usize) -> Self {
        Self {
            map: HashMap::new(),
            tick: 0,
            max_entries,
        }
    }

    fn get_or_build(&mut self, key: CacheKey, build: impl FnOnce() -> Shadows) -> Shadows {
        self.tick = self.tick.wrapping_add(1);
        if let Some((used, shadows)) = self.map.get_mut(&key) {
            *used = self.tick;
            return shadows.clone();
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
        let shadows = build();
        self.map.insert(key, (self.tick, shadows.clone()));
        shadows
    }
}

thread_local! {
    static SHADOW_CACHE: RefCell<ShadowCache> = RefCell::new(ShadowCache::new(32));
}

#[inline]
fn sd_round_rect(px: f32, py: f32, bx: f32, by: f32, r: f32) -> f32 {
    let qx = px.abs() - bx + r;
    let qy = py.abs() - by + r;
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Abramowitz & Stegun `erf` approximation (`|err| < 5e-4`), identical to `neumorphic.frag`.
#[inline]
fn erf_approx(x: f32) -> f32 {
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let ax = x.abs();
    let t = 1.0 / (1.0 + 0.327_591_1 * ax);
    let poly = (((((1.061_405_4 * t - 1.453_152_1) * t) + 1.421_413_8) * t - 0.284_496_72) * t
        + 0.254_829_6)
        * t;
    sign * (1.0 - poly * (-ax * ax).exp())
}

/// Gaussian half-plane coverage for outer shadow (1.0 deep inside, 0.0 far outside).
#[inline]
fn shadow_coverage(sd: f32, blur: f32) -> f32 {
    let sigma = (blur * 0.5).max(0.5);
    let x = -sd / (sigma * std::f32::consts::SQRT_2);
    0.5 * (1.0 + erf_approx(x))
}

#[inline]
fn blend_over(dst: &mut [f32; 4], src_r: f32, src_g: f32, src_b: f32, src_a: f32) {
    if src_a <= 0.0001 {
        return;
    }
    let inv = 1.0 - src_a;
    dst[0] = src_r * src_a + dst[0] * inv;
    dst[1] = src_g * src_a + dst[1] * inv;
    dst[2] = src_b * src_a + dst[2] * inv;
    dst[3] = src_a + dst[3] * inv;
}

/// Convert premultiplied RGBA, scaled by `opacity`, to the straight bytes `Handle` takes.
#[inline]
fn straight_rgba(acc: [f32; 4], opacity: f32) -> [u8; 4] {
    let alpha = acc[3] * opacity;
    if alpha <= 0.002 {
        return [0; 4];
    }
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    let inv_a = 1.0 / acc[3];
    [
        byte(acc[0] * inv_a),
        byte(acc[1] * inv_a),
        byte(acc[2] * inv_a),
        byte(alpha),
    ]
}

/// How far the shadow reaches inside the edge of its plate, which it darkens a little: the
/// renderer draws images above the quads of the same layer.
const OVERLAP: u32 = 4;

/// Split the shadow of a plate into the pieces around it, leaving out the empty centre.
fn frame_pieces(w: u32, h: u32, radius: f32, pad: u32) -> Vec<Piece> {
    let full_w = w + pad * 2;
    let full_h = h + pad * 2;
    let radius = radius.min(w as f32 / 2.0).min(h as f32 / 2.0);
    let corner = pad + radius.ceil() as u32 + OVERLAP;
    let edge = pad + OVERLAP;
    // Spans from the start to the end of a side, and whether they belong to a corner.
    let split = |full: u32| {
        if full > corner * 2 {
            vec![
                (0, corner, true),
                (corner, full - corner * 2, false),
                (full - corner, corner, true),
            ]
        } else {
            vec![(0, full, true)]
        }
    };
    // Both bands along the sides, or everything when they would meet.
    let bands = |full: u32| {
        if full > edge * 2 {
            vec![(0, edge), (full - edge, edge)]
        } else {
            vec![(0, full)]
        }
    };
    let (columns, rows) = (split(full_w), split(full_h));
    let mut pieces = Vec::new();
    for &(x, w, corner_x) in &columns {
        for &(y, h, corner_y) in &rows {
            if corner_x && corner_y {
                pieces.push(Piece { x, y, w, h });
            }
        }
        if !corner_x {
            pieces.extend(bands(full_h).iter().map(|&(y, h)| Piece { x, y, w, h }));
        }
    }
    for &(y, h, corner_y) in &rows {
        if !corner_y {
            pieces.extend(bands(full_w).iter().map(|&(x, w)| Piece { x, y, w, h }));
        }
    }
    pieces
}

/// Rasterize one piece of the analytical dual Gaussian shadow of a `w` x `h` plate.
fn rasterize_dual_shadow(
    w: u32,
    h: u32,
    radius: f32,
    p: ShadowParams,
    selected: bool,
    piece: Piece,
) -> adv_image::Handle {
    let mut rgba = vec![0u8; (piece.w as usize) * (piece.h as usize) * 4];
    let bx = w as f32 * 0.5;
    let by = h as f32 * 0.5;
    let r = radius.min(bx).min(by);
    let cx = p.pad as f32 + bx;
    let cy = p.pad as f32 + by;

    for (i, out) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let px = (piece.x + i as u32 % piece.w) as f32 + 0.5 - cx;
        let py = (piece.y + i as u32 / piece.w) as f32 + 0.5 - cy;
        // Nothing to draw under the plate, away from its edge.
        let plate_sd = sd_round_rect(px, py, bx, by, r);
        if plate_sd < 0.5 - OVERLAP as f32 {
            continue;
        }
        // Fade out over two pixels instead of ending in a visible line.
        let fade = ((plate_sd + OVERLAP as f32 - 0.5) / 2.0).clamp(0.0, 1.0);

        let dark_sd = sd_round_rect(px - p.dark_offset.0, py - p.dark_offset.1, bx, by, r);
        let light_sd = sd_round_rect(px - p.light_offset.0, py - p.light_offset.1, bx, by, r);

        let a_dark = (p.dark_alpha * shadow_coverage(dark_sd, p.dark_blur)).clamp(0.0, 1.0);
        let a_light = (p.light_alpha * shadow_coverage(light_sd, p.light_blur)).clamp(0.0, 1.0);

        let mut acc = [0.0_f32; 4]; // premultiplied RGBA
        blend_over(&mut acc, 0.0, 0.0, 0.0, a_dark);
        blend_over(&mut acc, 1.0, 1.0, 1.0, a_light);
        if selected {
            let g1 = (0.075 * shadow_coverage(plate_sd + 0.4, 7.0)).clamp(0.0, 1.0);
            let g2 = (0.035 * shadow_coverage(plate_sd + 1.0, 14.0)).clamp(0.0, 1.0);
            blend_over(&mut acc, 1.0, 0.4, 0.0, g1);
            blend_over(&mut acc, 1.0, 0.4, 0.0, g2);
        }
        *out = straight_rgba(acc, fade);
    }

    adv_image::Handle::from_rgba(piece.w, piece.h, rgba)
}

const INSET_SDF_PAD: u32 = 12;

/// Exact pure-Rust port of `neumorphic_inset.frag` + `InsetSurface.qml` outer glow.
fn rasterize_inset_sdf(
    w: u32,
    h: u32,
    radius: f32,
    depth: f32,
    active: bool,
    selected: bool,
) -> adv_image::Handle {
    let pad = if active || selected { INSET_SDF_PAD } else { 0 };
    let full_w = w.saturating_add(pad * 2).max(2);
    let full_h = h.saturating_add(pad * 2).max(2);
    // Crisp 1x for tiny widgets (checkboxes, pills), 0.5x for larger boxes to keep RAM minimal.
    let step: u32 = if full_w.saturating_mul(full_h) > 4_000 {
        2
    } else {
        1
    };
    let img_w = full_w.div_ceil(step).max(1);
    let img_h = full_h.div_ceil(step).max(1);
    let mut rgba = vec![0u8; (img_w as usize) * (img_h as usize) * 4];

    let wf = w as f32;
    let hf = h as f32;
    let bx = (wf * 0.5 - 0.75).max(1.0);
    let by = (hf * 0.5 - 0.75).max(1.0);
    let r = radius.min(bx).min(by);
    let cx = pad as f32 + wf * 0.5;
    let cy = pad as f32 + hf * 0.5;

    let surf = 20.0_f32 / 255.0;
    let shadow_dark_a = 0.60_f32;
    let shadow_light_a = 0.09_f32;
    let accent_a = if selected { 0.075_f32 } else { 0.035_f32 };
    let state_active = if active || selected { 1.0_f32 } else { 0.0_f32 };
    let inv_depth = 1.0 / (depth * 0.88).max(1.0);
    let inv_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;

    for y in 0..img_h {
        let py = (y as f32 * step as f32 + 0.5 * step as f32) - cy;
        let row_offset = (y as usize) * (img_w as usize) * 4;
        for x in 0..img_w {
            let px = (x as f32 * step as f32 + 0.5 * step as f32) - cx;
            let sd = sd_round_rect(px, py, bx, by, r);

            let mut acc = [0.0_f32; 4];

            // Outer accent glow when active/selected (behind the inset body)
            if selected {
                let g1 = (0.075 * shadow_coverage(sd + 0.4, 7.0)).clamp(0.0, 1.0);
                let g2 = (0.035 * shadow_coverage(sd + 1.0, 14.0)).clamp(0.0, 1.0);
                blend_over(&mut acc, 1.0, 0.4, 0.0, g1);
                blend_over(&mut acc, 1.0, 0.4, 0.0, g2);
            } else if active {
                let g = (0.035 * shadow_coverage(sd + 1.0, 9.0)).clamp(0.0, 1.0);
                blend_over(&mut acc, 1.0, 0.4, 0.0, g);
            }

            let coverage = smoothstep(1.1, -0.8, sd);
            if coverage > 0.001 {
                let inside = (-sd).max(0.0);
                let eps = 0.8;
                let sx =
                    sd_round_rect(px + eps, py, bx, by, r) - sd_round_rect(px - eps, py, bx, by, r);
                let sy =
                    sd_round_rect(px, py + eps, bx, by, r) - sd_round_rect(px, py - eps, bx, by, r);
                let nx = sx + 0.0001;
                let ny = sy + 0.0001;
                let inv_len = 1.0 / nx.hypot(ny);
                let nx = nx * inv_len;
                let ny = ny * inv_len;

                let edge = (-inside * inv_depth).exp();
                let dot_dark = ((-nx - ny) * inv_sqrt2).max(0.0);
                let dot_light = ((nx + ny) * inv_sqrt2).max(0.0);
                let dark_w = dot_dark.powf(1.18) * edge;
                let light_w = dot_light.powf(1.18) * edge;

                let base = surf * (1.0 - shadow_dark_a * dark_w) + shadow_light_a * light_w;
                let accent_band = (-inside / 1.85).exp() * state_active * accent_a * 0.52;
                let r_c = (base + 1.0 * accent_band).clamp(0.0, 1.0);
                let g_c = (base + 0.4 * accent_band).clamp(0.0, 1.0);
                let b_c = base.clamp(0.0, 1.0);

                blend_over(&mut acc, r_c, g_c, b_c, coverage);
            }

            let idx = row_offset + (x as usize) * 4;
            rgba[idx..idx + 4].copy_from_slice(&straight_rgba(acc, 1.0));
        }
    }

    adv_image::Handle::from_rgba(img_w, img_h, rgba)
}

fn mix(base: Color, over: Color, amount: f32) -> Color {
    let channel = |b: f32, o: f32| b + (o - b) * amount;
    Color::from_rgb(
        channel(base.r, over.r),
        channel(base.g, over.g),
        channel(base.b, over.b),
    )
}

/// Distance between the lines splitting a plate. Wayland scales are multiples of 1/120, so these
/// lines fall between two pixels and antialiasing leaves no trace of them.
const GRID: f32 = 120.0;

/// Quads of a plate with a 1px edge: first the edge, then the surface inside it.
///
/// `iced_tiny_skia` fills every quad touching a damaged region in full, so a plate drawn as a
/// single quad costs as much as the whole panel for each region.
fn plate_tiles(
    bounds: Rectangle,
    radius: f32,
    edge: Color,
) -> Vec<(Rectangle, border::Radius, Color)> {
    let radius = radius.min(bounds.width / 2.0).min(bounds.height / 2.0);
    let xs = grid_lines(bounds.x, bounds.width, radius);
    let ys = grid_lines(bounds.y, bounds.height, radius);

    let (left, right) = (bounds.x, bounds.x + bounds.width);
    let (top, bottom) = (bounds.y, bounds.y + bounds.height);
    let is_end = |lines: &[f32], start: f32| start == lines[0] || start == lines[lines.len() - 2];
    let corners = rounded_tiles(&xs, &ys, radius)
        .into_iter()
        .filter(|(tile, _)| is_end(&xs, tile.x) && is_end(&ys, tile.y));
    // Sides between the corners, half covered by the surface.
    const SIDE: f32 = 2.0;
    let mut sides = Vec::new();
    if let [first, .., last] = xs[1..xs.len() - 1] {
        sides.push((first, top, last - first, SIDE));
        sides.push((first, bottom - SIDE, last - first, SIDE));
    }
    if let [first, .., last] = ys[1..ys.len() - 1] {
        sides.push((left, first, SIDE, last - first));
        sides.push((right - SIDE, first, SIDE, last - first));
    }
    let inset = |lines: &[f32]| {
        let mut lines = lines.to_vec();
        let end = lines.len() - 1;
        lines[0] += 1.0;
        lines[end] = (lines[end] - 1.0).max(lines[0]);
        lines
    };
    let surface = rounded_tiles(&inset(&xs), &inset(&ys), (radius - 1.0).max(0.0))
        .into_iter()
        .map(|(tile, r)| (tile, r, ThemeTokens::SURFACE));
    // With other scales, or inside a scrolled view, the surface would show its lines.
    let mut seams = Vec::new();
    for x in &xs[1..xs.len() - 1] {
        seams.push((x - 1.0, top + SIDE, 2.0, bounds.height - SIDE * 2.0));
    }
    for y in &ys[1..ys.len() - 1] {
        seams.push((left + SIDE, y - 1.0, bounds.width - SIDE * 2.0, 2.0));
    }
    let strip = |(x, y, width, height)| {
        let rectangle = Rectangle {
            x,
            y,
            width,
            height,
        };
        (rectangle, 0.0.into())
    };
    let seams = seams
        .into_iter()
        .map(strip)
        .map(|(tile, r)| (tile, r, ThemeTokens::SURFACE));
    corners
        .chain(sides.into_iter().map(strip))
        .map(|(tile, r)| (tile, r, edge))
        .chain(surface)
        .chain(seams)
        .collect()
}

/// Start, grid lines and end of one side of a plate. Tiles in the corners are at least twice the
/// radius, because the renderer limits it to half of the quad.
fn grid_lines(start: f32, length: f32, radius: f32) -> Vec<f32> {
    let corner = (radius * 2.0 + 1.0).max(3.0);
    let (first, last) = (start + corner, start + length - corner);
    let mut lines = vec![start];
    let mut line = (first / GRID).ceil() * GRID;
    while line <= last {
        lines.push(line);
        line += GRID;
    }
    lines.push(start + length);
    lines
}

/// Split a rounded rectangle at the given lines; only the tiles in the corners are rounded.
fn rounded_tiles(xs: &[f32], ys: &[f32], radius: f32) -> Vec<(Rectangle, border::Radius)> {
    let (columns, rows) = (xs.len() - 1, ys.len() - 1);
    let mut tiles = Vec::with_capacity(columns * rows);
    for row in 0..rows {
        for column in 0..columns {
            let (first, last) = (column == 0, column + 1 == columns);
            let (top, bottom) = (row == 0, row + 1 == rows);
            let corner = |rounded: bool| if rounded { radius } else { 0.0 };
            tiles.push((
                Rectangle {
                    x: xs[column],
                    y: ys[row],
                    width: xs[column + 1] - xs[column],
                    height: ys[row + 1] - ys[row],
                },
                border::Radius {
                    top_left: corner(first && top),
                    top_right: corner(last && top),
                    bottom_right: corner(last && bottom),
                    bottom_left: corner(first && bottom),
                },
            ));
        }
    }
    tiles
}

/// Custom container widget drawing pixel-exact Dark Neumorphism surfaces.
pub struct NeuSurface<'a, Message> {
    content: Element<'a, Message>,
    kind: NeuKind,
    radius: f32,
    depth: f32,
    padding: Padding,
    width: Length,
    height: Length,
    min_width: f32,
    opacity: f32,
    focused: bool,
    active: bool,
    selected: bool,
    borderless: bool,
    border_override: Option<Color>,
}

impl<'a, Message> NeuSurface<'a, Message> {
    pub fn new(content: impl Into<Element<'a, Message>>, kind: NeuKind) -> Self {
        let radius = match kind {
            NeuKind::RaisedStrong => ThemeTokens::CARD_RADIUS,
            NeuKind::RaisedSoft | NeuKind::RaisedHover | NeuKind::Inset | NeuKind::InsetSdf => {
                ThemeTokens::CONTROL_RADIUS
            }
        };
        Self {
            content: content.into(),
            kind,
            radius,
            depth: 7.0,
            padding: Padding::ZERO,
            width: Length::Shrink,
            height: Length::Shrink,
            min_width: 0.0,
            opacity: 1.0,
            focused: false,
            active: false,
            selected: false,
            borderless: false,
            border_override: None,
        }
    }

    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    pub fn depth(mut self, depth: f32) -> Self {
        self.depth = depth.max(1.0);
        self
    }

    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = padding.into();
        self
    }

    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    pub fn min_width(mut self, min_width: f32) -> Self {
        self.min_width = min_width;
        self
    }

    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity.clamp(0.0, 1.0);
        self
    }

    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn borderless(mut self, borderless: bool) -> Self {
        self.borderless = borderless;
        self
    }

    pub fn border_color(mut self, color: Color) -> Self {
        self.border_override = Some(color);
        self
    }
}

pub fn neu_raised_strong<'a, Message>(
    content: impl Into<Element<'a, Message>>,
) -> NeuSurface<'a, Message> {
    NeuSurface::new(content, NeuKind::RaisedStrong)
}

pub fn neu_raised_soft<'a, Message>(
    content: impl Into<Element<'a, Message>>,
) -> NeuSurface<'a, Message> {
    NeuSurface::new(content, NeuKind::RaisedSoft)
}

pub fn neu_inset<'a, Message>(content: impl Into<Element<'a, Message>>) -> NeuSurface<'a, Message> {
    NeuSurface::new(content, NeuKind::Inset)
}

pub fn neu_inset_sdf<'a, Message>(
    content: impl Into<Element<'a, Message>>,
) -> NeuSurface<'a, Message> {
    NeuSurface::new(content, NeuKind::InsetSdf)
}

impl<'a, Message> Widget<Message, iced::Theme, iced::Renderer> for NeuSurface<'a, Message> {
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> iced::advanced::widget::tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, self.height)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let limits = if self.min_width > 0.0 {
            limits.min_width(self.min_width)
        } else {
            *limits
        };
        layout::padded(&limits, self.width, self.height, self.padding, |inner| {
            self.content
                .as_widget_mut()
                .layout(&mut tree.children[0], renderer, inner)
        })
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            layout.children().next().unwrap(),
            renderer,
            operation,
        );
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout.children().next().unwrap(),
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout.children().next().unwrap(),
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        use iced::advanced::image::Renderer as ImageRenderer;

        let bounds = layout.bounds();

        if let Some(params) = self.kind.shadow_params() {
            let w_px = bounds.width.round().max(1.0) as u32;
            let h_px = bounds.height.round().max(1.0) as u32;
            let key = CacheKey {
                w: w_px,
                h: h_px,
                radius_tenths: (self.radius * 10.0).round() as u16,
                depth_tenths: 0,
                kind: self.kind,
                active: false,
                selected: self.selected,
            };
            let shadows = SHADOW_CACHE.with(|cache| {
                cache.borrow_mut().get_or_build(key, || {
                    let radius = key.radius_tenths as f32 / 10.0;
                    frame_pieces(w_px, h_px, radius, params.pad)
                        .into_iter()
                        .map(|piece| {
                            let handle = rasterize_dual_shadow(
                                w_px,
                                h_px,
                                radius,
                                params,
                                self.selected,
                                piece,
                            );
                            (piece, handle)
                        })
                        .collect()
                })
            });
            // Whole coordinates: the renderer truncates them one piece at a time.
            let x = bounds.x.round() - params.pad as f32;
            let y = bounds.y.round() - params.pad as f32;
            for (piece, handle) in shadows.iter() {
                renderer.draw_image(
                    adv_image::Image {
                        handle: handle.clone(),
                        filter_method: adv_image::FilterMethod::Linear,
                        rotation: iced::Radians(0.0),
                        border_radius: 0.0.into(),
                        opacity: self.opacity,
                        snap: false,
                    },
                    Rectangle {
                        x: x + piece.x as f32,
                        y: y + piece.y as f32,
                        width: piece.w as f32,
                        height: piece.h as f32,
                    },
                    *viewport,
                );
            }

            // Plate with its 1px border (the divider matches RaisedSurface.qml:27)
            let border = if let Some(color) = self.border_override {
                color
            } else if self.focused {
                ThemeTokens::ACCENT
            } else if self.selected {
                ThemeTokens::ACCENT_BORDER
            } else if self.borderless {
                Color::TRANSPARENT
            } else {
                ThemeTokens::DIVIDER
            };
            let edge = mix(ThemeTokens::SURFACE, border, border.a * self.opacity);
            for (rect, radius, color) in plate_tiles(bounds, self.radius, edge) {
                renderer.fill_quad(
                    Quad {
                        bounds: rect,
                        border: Border {
                            color: Color::TRANSPARENT,
                            width: 0.0,
                            radius,
                        },
                        shadow: Shadow::default(),
                        snap: false,
                    },
                    Background::Color(color),
                );
            }
        } else if self.kind == NeuKind::InsetSdf {
            let w_px = bounds.width.round().max(1.0) as u32;
            let h_px = bounds.height.round().max(1.0) as u32;
            let key = CacheKey {
                w: w_px,
                h: h_px,
                radius_tenths: (self.radius * 10.0).round() as u16,
                depth_tenths: (self.depth * 10.0).round() as u16,
                kind: NeuKind::InsetSdf,
                active: self.active,
                selected: self.selected,
            };
            let pad = if self.active || self.selected {
                INSET_SDF_PAD
            } else {
                0
            };
            let shadows = SHADOW_CACHE.with(|cache| {
                cache.borrow_mut().get_or_build(key, || {
                    let handle = rasterize_inset_sdf(
                        w_px,
                        h_px,
                        key.radius_tenths as f32 / 10.0,
                        key.depth_tenths as f32 / 10.0,
                        self.active,
                        self.selected,
                    );
                    let whole = Piece {
                        x: 0,
                        y: 0,
                        w: w_px + pad * 2,
                        h: h_px + pad * 2,
                    };
                    Rc::new([(whole, handle)])
                })
            });
            for (piece, handle) in shadows.iter() {
                renderer.draw_image(
                    adv_image::Image {
                        handle: handle.clone(),
                        filter_method: adv_image::FilterMethod::Linear,
                        rotation: iced::Radians(0.0),
                        border_radius: 0.0.into(),
                        opacity: self.opacity,
                        snap: false,
                    },
                    Rectangle {
                        x: bounds.x - pad as f32 + piece.x as f32,
                        y: bounds.y - pad as f32 + piece.y as f32,
                        width: piece.w as f32,
                        height: piece.h as f32,
                    },
                    *viewport,
                );
            }
            let border = if let Some(col) = self.border_override {
                Some(col)
            } else if self.focused {
                Some(ThemeTokens::ACCENT)
            } else if self.selected {
                Some(ThemeTokens::ACCENT_BORDER)
            } else {
                None
            };
            if let Some(mut border_color) = border {
                border_color.a *= self.opacity;
                renderer.fill_quad(
                    Quad {
                        bounds,
                        border: Border {
                            color: border_color,
                            width: 1.0,
                            radius: self.radius.into(),
                        },
                        shadow: Shadow::default(),
                        snap: false,
                    },
                    Background::Color(Color::TRANSPARENT),
                );
            }
        } else {
            // Exact 3-layer inset bevel from InsetSurface.qml
            let r = self.radius;
            renderer.fill_quad(
                Quad {
                    bounds,
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: r.into(),
                    },
                    shadow: Shadow::default(),
                    snap: false,
                },
                Background::Color(ThemeTokens::INSET_DARK),
            );
            if bounds.width > 4.0 && bounds.height > 4.0 {
                let mid = Rectangle {
                    x: bounds.x + 2.0,
                    y: bounds.y + 2.0,
                    width: bounds.width - 2.0,
                    height: bounds.height - 2.0,
                };
                renderer.fill_quad(
                    Quad {
                        bounds: mid,
                        border: Border {
                            color: Color::TRANSPARENT,
                            width: 0.0,
                            radius: (r - 1.0).max(0.0).into(),
                        },
                        shadow: Shadow::default(),
                        snap: false,
                    },
                    Background::Color(ThemeTokens::INSET_LIGHT),
                );
                let inner = Rectangle {
                    x: bounds.x + 3.0,
                    y: bounds.y + 3.0,
                    width: (bounds.width - 4.0).max(0.0),
                    height: (bounds.height - 4.0).max(0.0),
                };
                renderer.fill_quad(
                    Quad {
                        bounds: inner,
                        border: Border {
                            color: Color::TRANSPARENT,
                            width: 0.0,
                            radius: (r - 2.0).max(0.0).into(),
                        },
                        shadow: Shadow::default(),
                        snap: false,
                    },
                    Background::Color(ThemeTokens::SURFACE),
                );
            }
            if self.focused {
                renderer.fill_quad(
                    Quad {
                        bounds,
                        border: Border {
                            color: ThemeTokens::ACCENT,
                            width: 1.0,
                            radius: r.into(),
                        },
                        shadow: Shadow::default(),
                        snap: false,
                    },
                    Background::Color(Color::TRANSPARENT),
                );
            }
        }

        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout.children().next().unwrap(),
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout.children().next().unwrap(),
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<NeuSurface<'a, Message>> for Element<'a, Message> {
    fn from(surface: NeuSurface<'a, Message>) -> Self {
        Self::new(surface)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Colour of the last tile covering the point, ignoring the corners.
    fn colour_at(tiles: &[(Rectangle, border::Radius, Color)], x: f32, y: f32) -> Option<Color> {
        let point = iced::Point::new(x, y);
        let tile = tiles.iter().rev().find(|(tile, ..)| tile.contains(point));
        tile.map(|(_, _, color)| *color)
    }

    #[test]
    fn plate_tiles_draw_the_surface_inside_a_1px_edge() {
        for (x, y, w, h, radius) in [
            (10.0, 20.0, 1156.0, 816.0, 28.0),
            (10.5, 20.25, 1156.5, 816.75, 28.0),
            (110.0, 5.0, 900.0, 40.0, 999.0),
            (7.0, 119.0, 250.0, 250.0, 0.0),
            (3.0, 3.0, 42.0, 42.0, 16.0),
            (75.0, 75.0, 400.0, 400.0, 28.0),
        ] {
            let bounds = Rectangle::new(iced::Point::new(x, y), Size::new(w, h));
            let tiles = plate_tiles(bounds, radius, Color::WHITE);
            for row in 0..h as u32 {
                for column in 0..w as u32 {
                    let (dx, dy) = (column as f32 + 0.1, row as f32 + 0.1);
                    let edge = dx < 1.0 || dy < 1.0 || dx >= w - 1.0 || dy >= h - 1.0;
                    let expected = if edge {
                        Color::WHITE
                    } else {
                        ThemeTokens::SURFACE
                    };
                    assert_eq!(colour_at(&tiles, x + dx, y + dy), Some(expected));
                }
            }
            for (tile, ..) in &tiles {
                assert!(tile.is_within(&bounds.expand(0.01)));
            }
            // The renderer draws the radius it is asked for.
            for (tile, r, _) in &tiles {
                let room = tile.width.min(tile.height) / 2.0;
                assert!(<[f32; 4]>::from(*r).iter().all(|r| *r <= room));
            }
        }
        // Nothing to draw, nothing to panic about.
        plate_tiles(
            Rectangle::with_size(Size::new(0.5, 0.0)),
            16.0,
            Color::WHITE,
        );
    }

    #[test]
    fn plate_tiles_split_only_on_whole_pixels_and_round_only_the_corners() {
        let xs = grid_lines(10.5, 1156.4, 28.0);
        assert!(xs.len() > 8);
        for line in &xs[1..xs.len() - 1] {
            assert_eq!(line % GRID, 0.0);
            assert!((66.5..1110.9).contains(line));
        }
        let tiles = rounded_tiles(&xs, &xs, 28.0);
        let rounded = tiles.iter().filter(|(_, r)| *r != 0.0.into()).count();
        assert_eq!(rounded, 4);
        // Tiles do not overlap: their areas add up.
        let area: f32 = tiles.iter().map(|(tile, _)| tile.area()).sum();
        assert!((area - 1156.4 * 1156.4).abs() < 1.0);

        // A small plate is a single tile, rounded all around.
        let small = rounded_tiles(&[0.0, 42.0], &[0.0, 42.0], 16.0);
        assert_eq!(
            small,
            vec![(Rectangle::with_size(Size::new(42.0, 42.0)), 16.0.into())]
        );
    }

    #[test]
    fn shadow_pieces_cover_the_whole_frame_without_overlapping() {
        let params = NeuKind::RaisedStrong.shadow_params().unwrap();
        for (w, h, radius) in [
            (300, 200, 28.0),
            (90, 42, 14.0),
            (20, 20, 10.0),
            (300, 24, 12.0),
            (40, 300, 999.0),
        ] {
            let pieces = frame_pieces(w, h, radius, params.pad);
            let (full_w, full_h) = (w + params.pad * 2, h + params.pad * 2);
            let (bx, by) = (w as f32 * 0.5, h as f32 * 0.5);
            for y in 0..full_h {
                for x in 0..full_w {
                    let owners = pieces
                        .iter()
                        .filter(|p| (p.x..p.x + p.w).contains(&x) && (p.y..p.y + p.h).contains(&y))
                        .count();
                    let px = x as f32 + 0.5 - params.pad as f32 - bx;
                    let py = y as f32 + 0.5 - params.pad as f32 - by;
                    let sd = sd_round_rect(px, py, bx, by, radius.min(bx).min(by));
                    let needed = sd >= 0.5 - OVERLAP as f32;
                    assert!(owners == 1 || (owners == 0 && !needed), "{x},{y}: {owners}");
                }
            }
        }
    }
}
