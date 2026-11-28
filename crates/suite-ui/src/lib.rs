//! Shared Dark Neumorphism design system for the Rust desktop suite.
//! Matches the exact visual tokens, dual Gaussian shadows, and 3-layer inset bevel
//! of the Qt Quick reference apps while running on lightweight `iced` + `tiny-skia`.

pub mod neumorphic;
pub mod styles;
pub mod theme;

pub use neumorphic::{NeuKind, NeuSurface, neu_inset, neu_raised_soft, neu_raised_strong};
pub use theme::ThemeTokens;
