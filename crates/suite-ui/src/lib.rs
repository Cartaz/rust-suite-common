//! Shared Dark Neumorphism design system for the Rust desktop suite.
//! Matches the exact visual tokens, dual Gaussian shadows, and 3-layer inset bevel
//! of the Qt Quick reference apps on `iced` (supporting both `tiny-skia` CPU and
//! `wgpu` GPU renderers via crate features).

pub mod css_neu;
pub mod neumorphic;
mod pieces;
pub mod styles;
pub mod theme;
mod window_root;

pub use css_neu::{CssNeuPreset, CssNeuSurface, css_neu_surface};
pub use neumorphic::{
    NeuKind, NeuSurface, neu_inset, neu_inset_sdf, neu_raised_soft, neu_raised_strong,
};
pub use theme::ThemeTokens;
pub use window_root::{WindowRoot, window_root};
