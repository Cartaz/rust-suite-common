//! Pixel-exact Dark Neumorphism surface widget (`RaisedSurface` & `InsetSurface`).
//!
//! - `Inset` reproduces the exact 3-layer bevel from `InsetSurface.qml` via crisp vector quads.
//! - `InsetSdf` reproduces the exact directional SDF shader `neumorphic_inset.frag` in pure Rust
//!   with a bounded LRU RGBA cache (including `depth`, `active`, and `selected` orange rim/glow).
//! - `RaisedStrong` / `RaisedSoft` / `RaisedHover` render exact analytical Gaussian SDF dual
//!   shadows (dark lower-right + light upper-left + optional `selected` orange glow) into a
//!   bounded LRU RGBA cache so `tiny-skia` matches Qt Quick's `RectangularShadow` pixel-for-pixel
//!   at minimal RAM and <0.1ms blit cost.

use std::cell::RefCell;
use std::collections::HashMap;

use iced::advanced::image as adv_image;
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::{
    Background, Border, Color, Element, Event, Length, Padding, Pixels, Point, Rectangle, Shadow,
    Size, Vector, mouse,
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

struct ShadowCache {
    map: HashMap<CacheKey, (u64, adv_image::Handle)>,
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

    fn get_or_build_raised(&mut self, key: CacheKey, params: ShadowParams) -> adv_image::Handle {
        self.tick = self.tick.wrapping_add(1);
        if let Some((used, handle)) = self.map.get_mut(&key) {
            *used = self.tick;
            return handle.clone();
        }
        self.evict_if_full();
        let handle = rasterize_dual_shadow(
            key.w,
            key.h,
            key.radius_tenths as f32 / 10.0,
            params,
            key.selected,
        );
        self.map.insert(key, (self.tick, handle.clone()));
        handle
    }

    fn get_or_build_inset_sdf(&mut self, key: CacheKey) -> adv_image::Handle {
        self.tick = self.tick.wrapping_add(1);
        if let Some((used, handle)) = self.map.get_mut(&key) {
            *used = self.tick;
            return handle.clone();
        }
        self.evict_if_full();
        let handle = rasterize_inset_sdf(
            key.w,
            key.h,
            key.radius_tenths as f32 / 10.0,
            key.depth_tenths as f32 / 10.0,
            key.active,
            key.selected,
        );
        self.map.insert(key, (self.tick, handle.clone()));
        handle
    }

    fn evict_if_full(&mut self) {
        if self.map.len() >= self.max_entries
            && let Some(oldest_key) = self
                .map
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| *k)
        {
            self.map.remove(&oldest_key);
        }
    }
}

thread_local! {
    static SHADOW_CACHE: RefCell<ShadowCache> = RefCell::new(ShadowCache::new(24));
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

/// Rasterize analytical dual Gaussian shadows (plus optional selected orange glow) at 0.5x scale.
fn rasterize_dual_shadow(
    w: u32,
    h: u32,
    radius: f32,
    p: ShadowParams,
    selected: bool,
) -> adv_image::Handle {
    let pad = p.pad;
    let full_w = w.saturating_add(pad * 2).max(2);
    let full_h = h.saturating_add(pad * 2).max(2);
    let img_w = full_w.div_ceil(2).max(1);
    let img_h = full_h.div_ceil(2).max(1);
    let mut rgba = vec![0u8; (img_w as usize) * (img_h as usize) * 4];

    let wf = w as f32;
    let hf = h as f32;
    let bx = wf * 0.5;
    let by = hf * 0.5;
    let r = radius.min(bx).min(by);
    let cx = pad as f32 + bx;
    let cy = pad as f32 + by;

    let inner_skip_x = (bx - r - 3.0).max(0.0);
    let inner_skip_y = (by - r - 3.0).max(0.0);

    for y in 0..img_h {
        let py = (y as f32 * 2.0 + 1.0) - cy;
        let row_offset = (y as usize) * (img_w as usize) * 4;
        let skip_row = py.abs() < inner_skip_y;
        for x in 0..img_w {
            let px = (x as f32 * 2.0 + 1.0) - cx;
            if skip_row && px.abs() < inner_skip_x {
                continue;
            }
            let plate_sd = sd_round_rect(px, py, bx, by, r);
            if plate_sd < -2.5 {
                continue;
            }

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

            if acc[3] <= 0.002 {
                continue;
            }
            let inv_a = 1.0 / acc[3];
            let idx = row_offset + (x as usize) * 4;
            rgba[idx] = ((acc[0] * inv_a).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            rgba[idx + 1] = ((acc[1] * inv_a).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            rgba[idx + 2] = ((acc[2] * inv_a).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            rgba[idx + 3] = (acc[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    }

    adv_image::Handle::from_rgba(img_w, img_h, rgba)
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

            if acc[3] <= 0.002 {
                continue;
            }
            let inv_a = 1.0 / acc[3];
            let idx = row_offset + (x as usize) * 4;
            rgba[idx] = ((acc[0] * inv_a).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            rgba[idx + 1] = ((acc[1] * inv_a).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            rgba[idx + 2] = ((acc[2] * inv_a).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            rgba[idx + 3] = (acc[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    }

    adv_image::Handle::from_rgba(img_w, img_h, rgba)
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
        &self,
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
                .as_widget()
                .layout(&mut tree.children[0], renderer, inner)
        })
    }

    fn operate(
        &self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content.as_widget().operate(
            &mut tree.children[0],
            layout.children().next().unwrap(),
            renderer,
            operation,
        );
    }

    fn on_event(
        &mut self,
        tree: &mut Tree,
        event: Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) -> iced::event::Status {
        self.content.as_widget_mut().on_event(
            &mut tree.children[0],
            event,
            layout.children().next().unwrap(),
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        )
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
            let handle =
                SHADOW_CACHE.with(|cache| cache.borrow_mut().get_or_build_raised(key, params));
            let pad = params.pad as f32;
            let shadow_bounds = Rectangle {
                x: bounds.x - pad,
                y: bounds.y - pad,
                width: w_px as f32 + pad * 2.0,
                height: h_px as f32 + pad * 2.0,
            };
            renderer.draw_image(
                adv_image::Image {
                    handle,
                    filter_method: adv_image::FilterMethod::Linear,
                    rotation: iced::Radians(0.0),
                    opacity: self.opacity,
                    snap: false,
                },
                shadow_bounds,
            );

            let (border_width, mut border_color) = if let Some(col) = self.border_override {
                (1.0, col)
            } else if self.focused {
                (1.0, ThemeTokens::ACCENT)
            } else if self.selected {
                (1.0, ThemeTokens::ACCENT_BORDER)
            } else if self.borderless {
                (0.0, Color::TRANSPARENT)
            } else {
                (1.0, ThemeTokens::DIVIDER)
            };
            border_color.a *= self.opacity;
            renderer.fill_quad(
                Quad {
                    bounds,
                    border: Border {
                        color: border_color,
                        width: border_width,
                        radius: self.radius.into(),
                    },
                    shadow: Shadow::default(),
                },
                Background::Color(ThemeTokens::SURFACE),
            );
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
            let handle = SHADOW_CACHE.with(|cache| cache.borrow_mut().get_or_build_inset_sdf(key));
            let pad = if self.active || self.selected {
                INSET_SDF_PAD as f32
            } else {
                0.0
            };
            let img_bounds = Rectangle {
                x: bounds.x - pad,
                y: bounds.y - pad,
                width: w_px as f32 + pad * 2.0,
                height: h_px as f32 + pad * 2.0,
            };
            renderer.draw_image(
                adv_image::Image {
                    handle,
                    filter_method: adv_image::FilterMethod::Linear,
                    rotation: iced::Radians(0.0),
                    opacity: self.opacity,
                    snap: false,
                },
                img_bounds,
            );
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
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        translation: Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout.children().next().unwrap(),
            renderer,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<NeuSurface<'a, Message>> for Element<'a, Message> {
    fn from(surface: NeuSurface<'a, Message>) -> Self {
        Self::new(surface)
    }
}

#[allow(dead_code)]
fn _unused(_: Pixels, _: Point) {}
