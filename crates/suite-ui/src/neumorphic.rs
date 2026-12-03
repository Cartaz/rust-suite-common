//! Pixel-exact Dark Neumorphism surface widget (`RaisedSurface` & `InsetSurface`).
//!
//! - `Inset` reproduces the exact 3-layer bevel from `InsetSurface.qml` via crisp vector quads.
//! - `InsetSdf` reproduces the exact directional SDF shader `neumorphic_inset.frag` in pure Rust
//!   with a bounded LRU RGBA cache (including `depth`, `active`, and `selected` orange rim/glow).
//! - `RaisedStrong` / `RaisedSoft` / `RaisedHover` render exact analytical Gaussian SDF dual
//!   shadows (dark lower-right + light upper-left + optional `selected` orange glow) into a
//!   bounded LRU RGBA cache, only around the plate.

use std::cell::RefCell;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::{
    Background, Border, Color, Element, Event, Length, Padding, Rectangle, Shadow, Size, Vector,
    border, mouse,
};

use crate::pieces::{self, Frame, PieceCache, Pieces};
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

thread_local! {
    static SHADOW_CACHE: RefCell<PieceCache<CacheKey>> = RefCell::new(PieceCache::new(32));
}

#[inline]
pub(crate) fn sd_round_rect(px: f32, py: f32, bx: f32, by: f32, r: f32) -> f32 {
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

/// Analytical dual Gaussian shadow around a `w` x `h` plate.
fn dual_shadow(w: u32, h: u32, radius: f32, p: ShadowParams, selected: bool) -> Pieces {
    let bx = w as f32 * 0.5;
    let by = h as f32 * 0.5;
    let r = radius.min(bx).min(by);
    let cx = p.pad as f32 + bx;
    let cy = p.pad as f32 + by;

    let pixel = |x: f32, y: f32| {
        let (px, py) = (x - cx, y - cy);
        // Nothing to draw under the plate, away from its edge.
        let plate_sd = sd_round_rect(px, py, bx, by, r);
        if plate_sd < 0.5 - OVERLAP as f32 {
            return [0; 4];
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
        straight_rgba(acc, fade)
    };
    Frame::new(w, h, radius, p.pad, OVERLAP)
        .border()
        .into_iter()
        .map(|piece| (piece, pieces::rasterize(piece, pixel)))
        .collect()
}

const INSET_SDF_PAD: u32 = 12;

/// Exact pure-Rust port of `neumorphic_inset.frag` + `InsetSurface.qml` outer glow.
fn inset_sdf(w: u32, h: u32, radius: f32, depth: f32, active: bool, selected: bool) -> Pieces {
    let pad = if active || selected { INSET_SDF_PAD } else { 0 };
    let wf = w as f32;
    let hf = h as f32;
    let bx = (wf * 0.5 - 0.75).max(1.0);
    let by = (hf * 0.5 - 0.75).max(1.0);
    let r = radius.min(bx).min(by);
    let cx = pad as f32 + wf * 0.5;
    let cy = pad as f32 + hf * 0.5;

    let surf = ThemeTokens::SURFACE.r;
    let shadow_dark_a = 0.60_f32;
    let shadow_light_a = 0.09_f32;
    let accent_a = if selected { 0.075_f32 } else { 0.035_f32 };
    let state_active = if active || selected { 1.0_f32 } else { 0.0_f32 };
    let decay = (depth * 0.88).max(1.0);
    let inv_depth = 1.0 / decay;
    let inv_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;

    let pixel = |x: f32, y: f32| {
        let (px, py) = (x - cx, y - cy);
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
        straight_rgba(acc, 1.0)
    };

    // Further in, the bevel is less than half a level of 255 and the surface is plain.
    let reach = (decay * 3.9).ceil() as u32 + 1;
    // So is the accent, which does not depend on the depth.
    let reach = if active || selected {
        reach.max(9)
    } else {
        reach
    };
    let frame = Frame::new(w, h, radius, pad, reach);
    let border = frame
        .border()
        .into_iter()
        .map(|piece| (piece, pieces::rasterize(piece, pixel)));
    let surface = ThemeTokens::SURFACE.into_rgba8();
    border
        .chain(pieces::plain(frame.centre(), surface))
        .collect()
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
/// lines fall between two pixels unless the plate is scrolled. Then antialiasing lets a little of
/// what is below through, which is almost the same colour. Tiles that overlap would show more: they
/// draw the antialiased edge of the plate twice.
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
    let sides = sides.into_iter().map(|(x, y, width, height)| {
        let side = Rectangle {
            x,
            y,
            width,
            height,
        };
        (side, 0.0.into())
    });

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
    corners
        .chain(sides)
        .map(|(tile, r)| (tile, r, edge))
        .chain(surface)
        .collect()
}

/// Quads of opaque rounded rectangles drawn one above the other, without those each one hides.
fn layered_tiles(layers: &[(Rectangle, f32, Color)]) -> Vec<(Rectangle, border::Radius, Color)> {
    let mut quads = Vec::new();
    for (i, &(rect, radius, color)) in layers.iter().enumerate() {
        let radius = radius.min(rect.width / 2.0).min(rect.height / 2.0);
        let xs = grid_lines(rect.x, rect.width, radius);
        let ys = grid_lines(rect.y, rect.height, radius);
        let hidden = |tile: &Rectangle| {
            layers.get(i + 1).is_some_and(|(above, radius, _)| {
                // Away from its corners, the layer above is a full rectangle.
                let without_corners = |x: f32, y: f32| Rectangle {
                    x: above.x + x,
                    y: above.y + y,
                    width: above.width - x * 2.0,
                    height: above.height - y * 2.0,
                };
                tile.is_within(&without_corners(*radius, 1.0))
                    || tile.is_within(&without_corners(1.0, *radius))
            })
        };
        let tiles = rounded_tiles(&xs, &ys, radius);
        let visible = tiles.into_iter().filter(|(tile, _)| !hidden(tile));
        quads.extend(visible.map(|(tile, r)| (tile, r, color)));
    }
    quads
}

fn fill_tile(
    renderer: &mut iced::Renderer,
    bounds: Rectangle,
    radius: border::Radius,
    color: Color,
) {
    use iced::advanced::Renderer as _;

    renderer.fill_quad(
        Quad {
            bounds,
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

/// Start, grid lines and end of one side of a plate. Tiles in the corners are at least twice the
/// radius, because the renderer limits it to half of the quad.
fn grid_lines(start: f32, length: f32, radius: f32) -> Vec<f32> {
    let corner = radius * 2.0 + 1.0;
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
            let radius = key.radius_tenths as f32 / 10.0;
            let shadow = SHADOW_CACHE.with(|cache| {
                cache.borrow_mut().get_or_build(key, || {
                    dual_shadow(w_px, h_px, radius, params, self.selected)
                })
            });
            pieces::draw(
                renderer,
                &shadow,
                bounds,
                params.pad,
                self.opacity,
                viewport,
            );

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
                fill_tile(renderer, rect, radius, color);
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
            let body = SHADOW_CACHE.with(|cache| {
                cache.borrow_mut().get_or_build(key, || {
                    inset_sdf(
                        w_px,
                        h_px,
                        key.radius_tenths as f32 / 10.0,
                        key.depth_tenths as f32 / 10.0,
                        self.active,
                        self.selected,
                    )
                })
            });
            pieces::draw(renderer, &body, bounds, pad, self.opacity, viewport);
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
            let mut layers = vec![(bounds, r, ThemeTokens::INSET_DARK)];
            if bounds.width > 4.0 && bounds.height > 4.0 {
                let mid = Rectangle {
                    x: bounds.x + 2.0,
                    y: bounds.y + 2.0,
                    width: bounds.width - 2.0,
                    height: bounds.height - 2.0,
                };
                layers.push((mid, (r - 1.0).max(0.0), ThemeTokens::INSET_LIGHT));
                let inner = Rectangle {
                    x: bounds.x + 3.0,
                    y: bounds.y + 3.0,
                    width: (bounds.width - 4.0).max(0.0),
                    height: (bounds.height - 4.0).max(0.0),
                };
                layers.push((inner, (r - 2.0).max(0.0), ThemeTokens::SURFACE));
            }
            for (rect, radius, color) in layered_tiles(&layers) {
                fill_tile(renderer, rect, radius, color);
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
    fn layered_tiles_show_the_same_as_whole_layers() {
        let layer = |x: f32, y: f32, w: f32, h: f32, radius: f32, color: Color| {
            let rect = Rectangle::new(iced::Point::new(x, y), Size::new(w, h));
            (rect, radius, color)
        };
        for (w, h, r) in [(900.0, 500.0, 16.0), (400.0, 40.0, 0.0), (30.0, 30.0, 15.0)] {
            let layers = [
                layer(10.0, 10.0, w, h, r, Color::BLACK),
                layer(12.0, 12.0, w - 2.0, h - 2.0, r, Color::WHITE),
                layer(13.0, 13.0, w - 4.0, h - 4.0, r, ThemeTokens::SURFACE),
            ];
            let tiles = layered_tiles(&layers);
            for row in 0..h as u32 {
                for column in 0..w as u32 {
                    let (x, y) = (10.5 + column as f32, 10.5 + row as f32);
                    let point = iced::Point::new(x, y);
                    let whole = layers.iter().rev().find(|(rect, ..)| rect.contains(point));
                    assert_eq!(colour_at(&tiles, x, y), whole.map(|(_, _, color)| *color));
                }
            }
        }
        // The hidden part of a large panel is not drawn.
        let panel = layer(0.0, 0.0, 1200.0, 1200.0, 16.0, Color::BLACK);
        let above = layer(1.0, 1.0, 1198.0, 1198.0, 16.0, Color::WHITE);
        let area: f32 = layered_tiles(&[panel, above])
            .iter()
            .filter(|(_, _, color)| *color == Color::BLACK)
            .map(|(tile, ..)| tile.area())
            .sum();
        assert!(area < 1200.0 * 1200.0 * 0.5);
    }

    #[test]
    fn lines_between_tiles_cannot_be_seen_at_any_scroll_and_scale() {
        use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Rect, Transform};

        let panel = |inset: f32, color: Color| {
            let rect = Rectangle::new(iced::Point::new(10.0, 10.0), Size::new(500.0, 500.0));
            (rect.shrink(inset), 16.0, color)
        };
        let layers = [
            panel(0.0, ThemeTokens::INSET_DARK),
            panel(2.0, ThemeTokens::INSET_LIGHT),
            panel(3.0, ThemeTokens::SURFACE),
        ];
        let skia = |color: Color| {
            let [r, g, b, a] = color.into_rgba8();
            tiny_skia::Color::from_rgba8(r, g, b, a)
        };
        let mut pixels = Pixmap::new(700, 700).unwrap();
        for (scale, scroll) in [(1.0, 0.0), (1.25, 1.0), (1.25, 2.0), (1.5, 1.0), (1.2, 0.4)] {
            pixels.fill(skia(ThemeTokens::SURFACE));
            let transform = Transform::from_translate(-scroll, -scroll).post_scale(scale, scale);
            for (tile, _, color) in layered_tiles(&layers) {
                let rect = Rect::from_xywh(tile.x, tile.y, tile.width, tile.height).unwrap();
                let mut paint = Paint::default();
                paint.set_color(skia(color));
                let path = PathBuilder::from_rect(rect);
                pixels.fill_path(&path, &paint, FillRule::Winding, transform, None);
            }
            let surface = ThemeTokens::SURFACE.into_rgba8()[0];
            for y in 20..480 {
                for x in 20..480 {
                    let red = pixels.pixel(x, y).unwrap().red();
                    assert!(
                        red.abs_diff(surface) <= 4,
                        "{scale} {scroll}: {x},{y} is {red}"
                    );
                }
            }
        }
    }
}
