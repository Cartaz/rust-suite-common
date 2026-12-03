//! Exact `iced` widget styles matching `NeuButton.qml`, `NeuComboBox.qml`,
//! `NeuTextField.qml`, `NeuHeaderDelegate.qml`, and scrollbars.

use iced::widget::{button, container, pick_list, scrollable, text_input};
use iced::{Background, Border, Color, Shadow, Theme, Vector};

use crate::theme::ThemeTokens;

/// Transparent button style when wrapped inside `NeuSurface` (or self-styled soft button).
pub fn neu_button_inner(
    emphasized: bool,
    checked: bool,
    enabled: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let mut text_color = if checked || emphasized {
            ThemeTokens::ACCENT
        } else {
            ThemeTokens::TEXT
        };
        if !enabled || matches!(status, button::Status::Disabled) {
            text_color.a *= 0.4;
        }
        button::Style {
            background: None,
            text_color,
            border: Border::default(),
            shadow: Shadow::default(),
            snap: false,
        }
    }
}

/// Self-contained neumorphic button (used when hover/pressed state must switch dynamically).
pub fn neu_button(
    emphasized: bool,
    checked: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let is_pressed = matches!(status, button::Status::Pressed);
        let is_hovered = matches!(status, button::Status::Hovered);
        let is_disabled = matches!(status, button::Status::Disabled);

        let mut text_color = if checked || emphasized {
            ThemeTokens::ACCENT
        } else {
            ThemeTokens::TEXT
        };
        if is_disabled {
            text_color.a = 0.4;
        }

        if checked || is_pressed {
            button::Style {
                background: Some(Background::Color(ThemeTokens::SURFACE)),
                text_color,
                border: Border {
                    color: ThemeTokens::INSET_DARK,
                    width: 1.5,
                    radius: ThemeTokens::CONTROL_RADIUS.into(),
                },
                shadow: Shadow::default(),
                snap: false,
            }
        } else {
            button::Style {
                background: Some(Background::Color(ThemeTokens::SURFACE)),
                text_color,
                border: Border {
                    color: ThemeTokens::DIVIDER,
                    width: 1.0,
                    radius: ThemeTokens::CONTROL_RADIUS.into(),
                },
                shadow: Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.46),
                    offset: if is_hovered {
                        Vector::new(4.5, 4.5)
                    } else {
                        Vector::new(3.5, 3.5)
                    },
                    blur_radius: if is_hovered { 12.0 } else { 10.0 },
                },
                snap: false,
            }
        }
    }
}

pub fn neu_pick_list(_theme: &Theme, status: pick_list::Status) -> pick_list::Style {
    let focused_or_open = matches!(status, pick_list::Status::Opened { .. });
    pick_list::Style {
        text_color: ThemeTokens::TEXT,
        placeholder_color: ThemeTokens::MUTED,
        handle_color: ThemeTokens::MUTED,
        background: Background::Color(Color::TRANSPARENT),
        border: Border {
            color: if focused_or_open {
                ThemeTokens::ACCENT
            } else {
                Color::TRANSPARENT
            },
            width: if focused_or_open { 1.0 } else { 0.0 },
            radius: ThemeTokens::CONTROL_RADIUS.into(),
        },
    }
}

pub fn neu_pick_list_menu(_theme: &Theme) -> iced::overlay::menu::Style {
    iced::overlay::menu::Style {
        background: Background::Color(ThemeTokens::SURFACE),
        border: Border {
            color: ThemeTokens::COMBO_POPUP_BORDER,
            width: 1.0,
            radius: ThemeTokens::SMALL_RADIUS.into(),
        },
        text_color: ThemeTokens::TEXT,
        selected_text_color: ThemeTokens::ACCENT,
        selected_background: Background::Color(ThemeTokens::INSET_DARK),
        shadow: Shadow::default(),
    }
}

/// Transparent text input placed inside a `NeuSurface::Inset` wrapper.
pub fn neu_text_input(_theme: &Theme, _status: text_input::Status) -> text_input::Style {
    text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border::default(),
        icon: ThemeTokens::MUTED,
        placeholder: ThemeTokens::MUTED,
        value: ThemeTokens::TEXT,
        selection: ThemeTokens::ACCENT,
    }
}

pub fn tooltip_box(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgb(
            26.0 / 255.0,
            26.0 / 255.0,
            26.0 / 255.0,
        ))),
        text_color: Some(ThemeTokens::TEXT),
        border: Border {
            color: ThemeTokens::POPUP_BORDER,
            width: 1.0,
            radius: 8.0.into(),
        },
        shadow: Shadow::default(),
        snap: false,
    }
}

pub fn modal_box(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(ThemeTokens::SURFACE)),
        text_color: Some(ThemeTokens::TEXT),
        border: Border {
            color: ThemeTokens::POPUP_BORDER,
            width: 1.0,
            radius: ThemeTokens::PANEL_RADIUS.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.72),
            offset: Vector::new(0.0, 12.0),
            blur_radius: 32.0,
        },
        snap: false,
    }
}

pub fn neu_scrollbar(_theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let scroller_color = match status {
        scrollable::Status::Hovered { .. } | scrollable::Status::Dragged { .. } => {
            ThemeTokens::MUTED
        }
        scrollable::Status::Active { .. } => ThemeTokens::POPUP_BORDER,
    };
    let rail = scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller {
            background: Background::Color(scroller_color),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 4.0.into(),
            },
        },
    };
    scrollable::Style {
        container: container::Style::default(),
        vertical_rail: rail,
        horizontal_rail: rail,
        gap: None,
        auto_scroll: scrollable::AutoScroll {
            background: Background::Color(ThemeTokens::SURFACE),
            border: Border {
                color: ThemeTokens::POPUP_BORDER,
                width: 1.0,
                radius: u32::MAX.into(),
            },
            shadow: Shadow::default(),
            icon: ThemeTokens::MUTED,
        },
    }
}
