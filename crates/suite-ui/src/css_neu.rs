//! Analytical CSS `box-shadow` Dark Neumorphism surface (`CssNeuSurface`),
//! porting `OCR_at_home/ui/qml/shaders/neumorphic.frag` 1:1 into CPU-cached
//! RGBA pixmaps for `iced` + `tiny-skia`.

use std::cell::RefCell;
use std::collections::HashMap;

use iced::advanced::image as adv_image;
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::{
    Background, Border, Color, Element, Event, Length, Padding, Rectangle, Shadow, Size, Vector,
    mouse,
};

use crate::theme::ThemeTokens;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CssNeuPreset {
    Flat,
    Raised,
    RaisedSoft,
    RaisedHover,
    InsetSmall,
    Inset,
    ActiveInsetGlow,
    NoticeShadow,
    PrimaryFocus,
    FocusRing,
    KnobChecked,
    DotActive,
    ProgressGlow,
    TopBarShadow,
}

#[derive(Debug, Clone, Copy)]
struct ShadowLayer {
    ox: f32,
    oy: f32,
    blur: f32,
    spread: f32,
    rgba: [f32; 4],
}

const DARK78: [f32; 4] = [0.0, 0.0, 0.0, 0.78];
const DARK72: [f32; 4] = [0.0, 0.0, 0.0, 0.72];
const DARK70: [f32; 4] = [0.0, 0.0, 0.0, 0.70];
const DARK65: [f32; 4] = [0.0, 0.0, 0.0, 0.65];
const LIGHT16: [f32; 4] = [75.0 / 255.0, 75.0 / 255.0, 75.0 / 255.0, 0.16];
const LIGHT15: [f32; 4] = [75.0 / 255.0, 75.0 / 255.0, 75.0 / 255.0, 0.15];
const LIGHT13: [f32; 4] = [75.0 / 255.0, 75.0 / 255.0, 75.0 / 255.0, 0.13];
const LIGHT12: [f32; 4] = [75.0 / 255.0, 75.0 / 255.0, 75.0 / 255.0, 0.12];
const LIGHT11: [f32; 4] = [75.0 / 255.0, 75.0 / 255.0, 75.0 / 255.0, 0.11];
const ACCENT_BORDER: [f32; 4] = [1.0, 102.0 / 255.0, 0.0, 0.88];
const ACCENT_GLOW: [f32; 4] = [1.0, 102.0 / 255.0, 0.0, 0.36];
const ACCENT_GLOW_SOFT: [f32; 4] = [1.0, 102.0 / 255.0, 0.0, 0.16];
const PROGRESS_GLOW_COLOR: [f32; 4] = [1.0, 102.0 / 255.0, 0.0, 0.25];
const TOPBAR_DARK: [f32; 4] = [0.0, 0.0, 0.0, 0.45];

impl CssNeuPreset {
    fn layers(self) -> (&'static [ShadowLayer], &'static [ShadowLayer]) {
        const RAISED_OUTER: &[ShadowLayer] = &[
            ShadowLayer {
                ox: 10.0,
                oy: 10.0,
                blur: 24.0,
                spread: 0.0,
                rgba: DARK78,
            },
            ShadowLayer {
                ox: -8.0,
                oy: -8.0,
                blur: 20.0,
                spread: 0.0,
                rgba: LIGHT16,
            },
        ];
        const RAISED_SOFT_OUTER: &[ShadowLayer] = &[
            ShadowLayer {
                ox: 6.0,
                oy: 6.0,
                blur: 14.0,
                spread: 0.0,
                rgba: DARK65,
            },
            ShadowLayer {
                ox: -5.0,
                oy: -5.0,
                blur: 12.0,
                spread: 0.0,
                rgba: LIGHT13,
            },
        ];
        const RAISED_HOVER_OUTER: &[ShadowLayer] = &[
            ShadowLayer {
                ox: 8.0,
                oy: 8.0,
                blur: 17.0,
                spread: 0.0,
                rgba: DARK70,
            },
            ShadowLayer {
                ox: -6.0,
                oy: -6.0,
                blur: 14.0,
                spread: 0.0,
                rgba: LIGHT15,
            },
        ];
        const INSET_SMALL_INSET: &[ShadowLayer] = &[
            ShadowLayer {
                ox: 3.0,
                oy: 3.0,
                blur: 7.0,
                spread: 0.0,
                rgba: DARK72,
            },
            ShadowLayer {
                ox: -3.0,
                oy: -3.0,
                blur: 6.0,
                spread: 0.0,
                rgba: LIGHT11,
            },
        ];
        const INSET_INSET: &[ShadowLayer] = &[
            ShadowLayer {
                ox: 6.0,
                oy: 6.0,
                blur: 12.0,
                spread: 0.0,
                rgba: DARK72,
            },
            ShadowLayer {
                ox: -5.0,
                oy: -5.0,
                blur: 10.0,
                spread: 0.0,
                rgba: LIGHT12,
            },
        ];
        const ACTIVE_INSET_GLOW_OUTER: &[ShadowLayer] = &[
            ShadowLayer {
                ox: 0.0,
                oy: 0.0,
                blur: 8.0,
                spread: 0.0,
                rgba: ACCENT_GLOW,
            },
            ShadowLayer {
                ox: 0.0,
                oy: 0.0,
                blur: 18.0,
                spread: 0.0,
                rgba: ACCENT_GLOW_SOFT,
            },
        ];
        const NOTICE_OUTER: &[ShadowLayer] = &[ShadowLayer {
            ox: 0.0,
            oy: 0.0,
            blur: 12.0,
            spread: 0.0,
            rgba: ACCENT_GLOW_SOFT,
        }];
        const PRIMARY_FOCUS_OUTER: &[ShadowLayer] = &[
            ShadowLayer {
                ox: 0.0,
                oy: 0.0,
                blur: 12.0,
                spread: 0.0,
                rgba: ACCENT_GLOW_SOFT,
            },
            ShadowLayer {
                ox: 6.0,
                oy: 6.0,
                blur: 14.0,
                spread: 0.0,
                rgba: DARK65,
            },
            ShadowLayer {
                ox: -5.0,
                oy: -5.0,
                blur: 12.0,
                spread: 0.0,
                rgba: LIGHT13,
            },
        ];
        const FOCUS_RING_OUTER: &[ShadowLayer] = &[ShadowLayer {
            ox: 0.0,
            oy: 0.0,
            blur: 10.0,
            spread: 0.0,
            rgba: ACCENT_GLOW_SOFT,
        }];
        const KNOB_CHECKED_OUTER: &[ShadowLayer] = &[
            ShadowLayer {
                ox: 0.0,
                oy: 0.0,
                blur: 8.0,
                spread: 0.0,
                rgba: ACCENT_GLOW,
            },
            ShadowLayer {
                ox: 6.0,
                oy: 6.0,
                blur: 14.0,
                spread: 0.0,
                rgba: DARK65,
            },
            ShadowLayer {
                ox: -5.0,
                oy: -5.0,
                blur: 12.0,
                spread: 0.0,
                rgba: LIGHT13,
            },
        ];
        const DOT_ACTIVE_OUTER: &[ShadowLayer] = &[
            ShadowLayer {
                ox: 0.0,
                oy: 0.0,
                blur: 8.0,
                spread: 0.0,
                rgba: ACCENT_GLOW,
            },
            ShadowLayer {
                ox: 0.0,
                oy: 0.0,
                blur: 16.0,
                spread: 0.0,
                rgba: ACCENT_GLOW_SOFT,
            },
        ];
        const PROGRESS_GLOW_OUTER: &[ShadowLayer] = &[ShadowLayer {
            ox: 0.0,
            oy: 0.0,
            blur: 8.0,
            spread: 0.0,
            rgba: PROGRESS_GLOW_COLOR,
        }];
        const TOPBAR_OUTER: &[ShadowLayer] = &[ShadowLayer {
            ox: 0.0,
            oy: 10.0,
            blur: 24.0,
            spread: 0.0,
            rgba: TOPBAR_DARK,
        }];

        match self {
            Self::Flat => (&[], &[]),
            Self::Raised => (RAISED_OUTER, &[]),
            Self::RaisedSoft => (RAISED_SOFT_OUTER, &[]),
            Self::RaisedHover => (RAISED_HOVER_OUTER, &[]),
            Self::InsetSmall => (&[], INSET_SMALL_INSET),
            Self::Inset => (&[], INSET_INSET),
            Self::ActiveInsetGlow => (ACTIVE_INSET_GLOW_OUTER, INSET_SMALL_INSET),
            Self::NoticeShadow => (NOTICE_OUTER, INSET_SMALL_INSET),
            Self::PrimaryFocus => (PRIMARY_FOCUS_OUTER, &[]),
            Self::FocusRing => (FOCUS_RING_OUTER, &[]),
            Self::KnobChecked => (KNOB_CHECKED_OUTER, &[]),
            Self::DotActive => (DOT_ACTIVE_OUTER, &[]),
            Self::ProgressGlow => (PROGRESS_GLOW_OUTER, &[]),
            Self::TopBarShadow => (TOPBAR_OUTER, &[]),
        }
    }

    fn accent_ring(self) -> bool {
        matches!(
            self,
            Self::ActiveInsetGlow | Self::NoticeShadow | Self::PrimaryFocus | Self::FocusRing
        )
    }

    fn pad(self) -> u32 {
        let (outer, _) = self.layers();
        let mut pad: f32 = 1.0;
        for s in outer {
            let need = s.ox.abs().max(s.oy.abs()) + 1.5 * s.blur + s.spread.max(0.0) + 2.0;
            pad = pad.max(need);
        }
        pad.ceil() as u32
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct CssCacheKey {
    w: u32,
    h: u32,
    radius_tenths: u16,
    preset: CssNeuPreset,
    color_key: [u8; 4],
}

struct CssShadowCache {
    map: HashMap<CssCacheKey, (u64, adv_image::Handle)>,
    tick: u64,
    max_entries: usize,
}

impl CssShadowCache {
    fn new(max_entries: usize) -> Self {
        Self {
            map: HashMap::new(),
            tick: 0,
            max_entries,
        }
    }

    fn get_or_build(&mut self, key: CssCacheKey) -> adv_image::Handle {
        self.tick = self.tick.wrapping_add(1);
        if let Some((used, handle)) = self.map.get_mut(&key) {
            *used = self.tick;
            return handle.clone();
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
        let surface_rgba = [
            key.color_key[0] as f32 / 255.0,
            key.color_key[1] as f32 / 255.0,
            key.color_key[2] as f32 / 255.0,
            key.color_key[3] as f32 / 255.0,
        ];
        let handle = rasterize_css_surface(
            key.w,
            key.h,
            key.radius_tenths as f32 / 10.0,
            surface_rgba,
            key.preset,
        );
        self.map.insert(key, (self.tick, handle.clone()));
        handle
    }
}

thread_local! {
    static CSS_CACHE: RefCell<CssShadowCache> = RefCell::new(CssShadowCache::new(64));
}

#[inline]
fn sd_round_rect(px: f32, py: f32, bx: f32, by: f32, r: f32) -> f32 {
    let r = r.min(bx).min(by);
    let qx = px.abs() - bx + r;
    let qy = py.abs() - by + r;
    qx.max(qy).min(0.0) + qx.max(0.0).hypot(qy.max(0.0)) - r
}

/// Abramowitz & Stegun 7.1.27 (`|error| < 5e-4`), identical to `neumorphic.frag`.
#[inline]
fn erf_approx(x: f32) -> f32 {
    let s = if x < 0.0 { -1.0 } else { 1.0 };
    let a = x.abs();
    let t = 1.0 + a * (0.278_393 + a * (0.230_389 + a * (0.000_972 + a * 0.078_108)));
    let t2 = t * t;
    s * (1.0 - 1.0 / (t2 * t2))
}

#[inline]
fn blurred_coverage(sd: f32, blur: f32) -> f32 {
    if blur < 0.5 {
        return (0.5 - sd).clamp(0.0, 1.0);
    }
    let sigma = blur * 0.5;
    0.5 * (1.0 - erf_approx(sd / (sigma * std::f32::consts::SQRT_2)))
}

#[inline]
fn over_premul(top: [f32; 4], bottom: [f32; 4]) -> [f32; 4] {
    let inv = 1.0 - top[3];
    [
        top[0] + bottom[0] * inv,
        top[1] + bottom[1] * inv,
        top[2] + bottom[2] * inv,
        top[3] + bottom[3] * inv,
    ]
}

fn rasterize_css_surface(
    w: u32,
    h: u32,
    radius: f32,
    surface_rgba: [f32; 4],
    preset: CssNeuPreset,
) -> adv_image::Handle {
    let pad = preset.pad();
    let full_w = w.saturating_add(pad * 2).max(2);
    let full_h = h.saturating_add(pad * 2).max(2);

    // 1x resolution for small controls/dots/knobs (crisp), 0.5x for larger boxes (4x less RAM).
    let step: u32 = if full_w <= 128 && full_h <= 128 { 1 } else { 2 };
    let img_w = full_w.div_ceil(step).max(1);
    let img_h = full_h.div_ceil(step).max(1);
    let mut rgba = vec![0u8; (img_w as usize) * (img_h as usize) * 4];

    let bx = w as f32 * 0.5;
    let by = h as f32 * 0.5;
    let r = radius.min(bx).min(by);
    let cx = pad as f32 + bx;
    let cy = pad as f32 + by;
    let (outer_layers, inset_layers) = preset.layers();

    // Fast path skip for deep interior when there are no inset shadows (or flat interior).
    let max_inset_reach = inset_layers
        .iter()
        .map(|s| s.ox.abs().max(s.oy.abs()) + s.blur * 1.5 + s.spread.max(0.0) + 2.0)
        .fold(0.0f32, f32::max);
    let fast_inner_x = (bx - r - max_inset_reach - 2.0).max(0.0);
    let fast_inner_y = (by - r - max_inset_reach - 2.0).max(0.0);
    let sr = (surface_rgba[0] * 255.0 + 0.5) as u8;
    let sg = (surface_rgba[1] * 255.0 + 0.5) as u8;
    let sb = (surface_rgba[2] * 255.0 + 0.5) as u8;
    let sa = (surface_rgba[3] * 255.0 + 0.5) as u8;

    let sample_offset = if step == 1 { 0.5 } else { 1.0 };

    for y in 0..img_h {
        let py = (y as f32 * step as f32 + sample_offset) - cy;
        let row_off = (y as usize) * (img_w as usize) * 4;
        let in_fast_row = py.abs() < fast_inner_y;
        for x in 0..img_w {
            let px = (x as f32 * step as f32 + sample_offset) - cx;
            if in_fast_row && px.abs() < fast_inner_x {
                let idx = row_off + (x as usize) * 4;
                rgba[idx] = sr;
                rgba[idx + 1] = sg;
                rgba[idx + 2] = sb;
                rgba[idx + 3] = sa;
                continue;
            }

            let body_sd = sd_round_rect(px, py, bx, by, r);
            let body_cov = (0.5 - body_sd).clamp(0.0, 1.0);

            // Outer shadows (painted outside border box only, first listed on top).
            let mut shadows = [0.0f32; 4];
            if body_cov < 1.0 && !outer_layers.is_empty() {
                for s in outer_layers.iter().rev() {
                    let hx = (bx + s.spread).max(0.0);
                    let hy = (by + s.spread).max(0.0);
                    let sd = sd_round_rect(px - s.ox, py - s.oy, hx, hy, (r + s.spread).max(0.0));
                    let a = s.rgba[3] * blurred_coverage(sd, s.blur);
                    let layer = [s.rgba[0] * a, s.rgba[1] * a, s.rgba[2] * a, a];
                    shadows = over_premul(layer, shadows);
                }
                let clip = 1.0 - body_cov;
                shadows[0] *= clip;
                shadows[1] *= clip;
                shadows[2] *= clip;
                shadows[3] *= clip;
            }

            // Body + inset shadows (first listed on top, so apply in reverse order).
            let body = if body_cov > 0.0 {
                let mut rgb = [surface_rgba[0], surface_rgba[1], surface_rgba[2]];
                for s in inset_layers.iter().rev() {
                    let hx = (bx - s.spread).max(0.0);
                    let hy = (by - s.spread).max(0.0);
                    let sd = sd_round_rect(px - s.ox, py - s.oy, hx, hy, (r - s.spread).max(0.0));
                    let a = s.rgba[3] * (1.0 - blurred_coverage(sd, s.blur));
                    rgb[0] = rgb[0] + (s.rgba[0] - rgb[0]) * a;
                    rgb[1] = rgb[1] + (s.rgba[1] - rgb[1]) * a;
                    rgb[2] = rgb[2] + (s.rgba[2] - rgb[2]) * a;
                }
                let alpha = surface_rgba[3] * body_cov;
                [rgb[0] * alpha, rgb[1] * alpha, rgb[2] * alpha, alpha]
            } else {
                [0.0; 4]
            };

            let out = over_premul(body, shadows);
            if out[3] <= 0.001 {
                continue;
            }
            // Convert premultiplied to straight RGBA for `adv_image::Handle::from_rgba`.
            let inv_a = 1.0 / out[3];
            let idx = row_off + (x as usize) * 4;
            rgba[idx] = ((out[0] * inv_a).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            rgba[idx + 1] = ((out[1] * inv_a).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            rgba[idx + 2] = ((out[2] * inv_a).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            rgba[idx + 3] = (out[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    }

    adv_image::Handle::from_rgba(img_w, img_h, rgba)
}

/// Container widget rendering pixel-faithful `neumorphic.frag` surfaces.
pub struct CssNeuSurface<'a, Message> {
    content: Element<'a, Message>,
    preset: CssNeuPreset,
    radius: f32,
    surface_color: Color,
    padding: Padding,
    width: Length,
    height: Length,
    opacity: f32,
}

impl<'a, Message> CssNeuSurface<'a, Message> {
    pub fn new(content: impl Into<Element<'a, Message>>, preset: CssNeuPreset) -> Self {
        Self {
            content: content.into(),
            preset,
            radius: ThemeTokens::CONTROL_RADIUS,
            surface_color: ThemeTokens::SURFACE,
            padding: Padding::ZERO,
            width: Length::Shrink,
            height: Length::Shrink,
            opacity: 1.0,
        }
    }

    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    pub fn color(mut self, color: Color) -> Self {
        self.surface_color = color;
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

    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity.clamp(0.0, 1.0);
        self
    }
}

pub fn css_neu_surface<'a, Message>(
    content: impl Into<Element<'a, Message>>,
    preset: CssNeuPreset,
) -> CssNeuSurface<'a, Message> {
    CssNeuSurface::new(content, preset)
}

impl<'a, Message> Widget<Message, iced::Theme, iced::Renderer> for CssNeuSurface<'a, Message> {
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
        layout::padded(limits, self.width, self.height, self.padding, |inner| {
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
        let w_px = bounds.width.round().max(1.0) as u32;
        let h_px = bounds.height.round().max(1.0) as u32;

        if self.preset == CssNeuPreset::Flat {
            let mut bg = self.surface_color;
            bg.a *= self.opacity;
            renderer.fill_quad(
                Quad {
                    bounds,
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: self.radius.into(),
                    },
                    shadow: Shadow::default(),
                    snap: false,
                },
                Background::Color(bg),
            );
        } else {
            let color_key = [
                (self.surface_color.r * 255.0 + 0.5) as u8,
                (self.surface_color.g * 255.0 + 0.5) as u8,
                (self.surface_color.b * 255.0 + 0.5) as u8,
                (self.surface_color.a * 255.0 + 0.5) as u8,
            ];
            let eff_radius = self.radius.min(bounds.width * 0.5).min(bounds.height * 0.5);
            let key = CssCacheKey {
                w: w_px,
                h: h_px,
                radius_tenths: (eff_radius * 10.0).round() as u16,
                preset: self.preset,
                color_key,
            };
            let handle = CSS_CACHE.with(|c| c.borrow_mut().get_or_build(key));
            let pad = self.preset.pad() as f32;
            let draw_bounds = Rectangle {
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
                    border_radius: 0.0.into(),
                    opacity: self.opacity,
                    snap: false,
                },
                draw_bounds,
                *viewport,
            );

            // Crisp 1px accent ring (`outer1: [0,0,0,1, accentBorder]`) drawn vectorially.
            if self.preset.accent_ring() {
                let ring = Rectangle {
                    x: bounds.x - 1.0,
                    y: bounds.y - 1.0,
                    width: bounds.width + 2.0,
                    height: bounds.height + 2.0,
                };
                renderer.fill_quad(
                    Quad {
                        bounds: ring,
                        border: Border {
                            color: Color::from_rgba(
                                ACCENT_BORDER[0],
                                ACCENT_BORDER[1],
                                ACCENT_BORDER[2],
                                ACCENT_BORDER[3] * self.opacity,
                            ),
                            width: 1.0,
                            radius: (eff_radius + 1.0).into(),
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

impl<'a, Message: 'a> From<CssNeuSurface<'a, Message>> for Element<'a, Message> {
    fn from(surface: CssNeuSurface<'a, Message>) -> Self {
        Self::new(surface)
    }
}
