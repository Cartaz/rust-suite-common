//! Canonical Dark Neumorphism tokens shared across the desktop suite.

use iced::Color;

#[derive(Debug, Clone, Copy)]
pub struct ThemeTokens;

impl ThemeTokens {
    pub const SURFACE: Color = Color::from_rgb(20.0 / 255.0, 20.0 / 255.0, 20.0 / 255.0);
    pub const ACCENT: Color = Color::from_rgb(1.0, 102.0 / 255.0, 0.0);
    pub const TEXT: Color = Color::from_rgb(225.0 / 255.0, 225.0 / 255.0, 225.0 / 255.0);
    pub const MUTED: Color = Color::from_rgb(135.0 / 255.0, 135.0 / 255.0, 135.0 / 255.0);
    pub const TEXT_MUTED: Color = Color::from_rgb(90.0 / 255.0, 90.0 / 255.0, 90.0 / 255.0);
    pub const DIVIDER: Color = Color::from_rgb(35.0 / 255.0, 35.0 / 255.0, 35.0 / 255.0);
    pub const LINE: Color = Color::from_rgba(1.0, 1.0, 1.0, 0.04);
    pub const INSET_DARK: Color = Color::from_rgb(9.0 / 255.0, 9.0 / 255.0, 9.0 / 255.0);
    pub const INSET_LIGHT: Color = Color::from_rgb(30.0 / 255.0, 30.0 / 255.0, 30.0 / 255.0);
    pub const POPUP_BORDER: Color = Color::from_rgb(54.0 / 255.0, 54.0 / 255.0, 54.0 / 255.0);
    pub const COMBO_POPUP_BORDER: Color = Color::from_rgb(53.0 / 255.0, 53.0 / 255.0, 53.0 / 255.0);

    pub const ACCENT_BORDER: Color = Color::from_rgba(1.0, 0.4, 0.0, 0.24);
    pub const ACCENT_GLOW: Color = Color::from_rgba(1.0, 0.4, 0.0, 0.075);
    pub const ACCENT_GLOW_SOFT: Color = Color::from_rgba(1.0, 0.4, 0.0, 0.035);
    pub const ACCENT_GLOW_STRONG: Color = Color::from_rgba(1.0, 0.4, 0.0, 0.10);
    pub const ACCENT_LINE: Color = Color::from_rgba(1.0, 0.4, 0.0, 0.16);
    pub const SUCCESS: Color = Color::from_rgb(111.0 / 255.0, 191.0 / 255.0, 138.0 / 255.0);
    pub const WARNING: Color = Color::from_rgb(217.0 / 255.0, 165.0 / 255.0, 74.0 / 255.0);
    pub const TRACK: Color = Color::from_rgba(0.0, 0.0, 0.0, 0.45);

    pub const PANEL_RADIUS: f32 = 28.0;
    pub const CARD_RADIUS: f32 = 22.0;
    pub const CONTROL_RADIUS: f32 = 16.0;
    pub const SMALL_RADIUS: f32 = 12.0;

    pub const FONT_NAME: &'static str = "Noto Sans";
}

/// Iced application theme configured with our Dark Neumorphism palette.
pub fn app_theme() -> iced::Theme {
    iced::Theme::custom(
        "DarkNeumorphism".to_string(),
        iced::theme::Palette {
            background: ThemeTokens::SURFACE,
            text: ThemeTokens::TEXT,
            primary: ThemeTokens::ACCENT,
            success: ThemeTokens::ACCENT,
            warning: ThemeTokens::ACCENT,
            danger: ThemeTokens::ACCENT,
        },
    )
}
