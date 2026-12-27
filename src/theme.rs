use fletch_core::config::ThemeMode;
use iced::border::Radius;
use iced::theme::{self, Palette as IcedPalette};
use iced::widget::{button, container, scrollable, text_input};
use iced::{Background, Border, Color, Shadow, Theme};

pub const ACCENT_PRESETS: &[(&str, &str)] = &[
    ("Mono", "#E4E4E7"),
    ("Silver", "#A1A1AA"),
    ("Slate", "#64748B"),
    ("Violet", "#7C5CFF"),
    ("Indigo", "#6366F1"),
    ("Blue", "#3B82F6"),
    ("Cyan", "#06B6D4"),
    ("Emerald", "#10B981"),
    ("Amber", "#F59E0B"),
    ("Rose", "#F43F5E"),
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub dark: bool,
    pub surface: Color,
    pub panel_bg: Color,
    pub input_bg: Color,
    pub row_selected: Color,
    pub row_hover: Color,
    pub badge_bg: Color,
    pub instant_bg: Color,
    pub border: Color,
    pub divider: Color,
    pub text: Color,
    pub muted: Color,
    pub accent: Color,
    pub accent_soft: Color,
    pub on_accent: Color,
    pub danger: Color,
    pub success: Color,
}

/// Parse `#RRGGBB` (or `RRGGBB` / `#RGB`) into an iced `Color`, falling back to `#7C5CFF`.
pub fn parse_hex_color(raw: &str) -> Color {
    let trimmed = raw.trim().trim_start_matches('#');
    let parsed = match trimmed.len() {
        3 if trimmed.bytes().all(|b| b.is_ascii_hexdigit()) => {
            let r = u8::from_str_radix(&trimmed[0..1], 16).ok().map(|v| v * 17);
            let g = u8::from_str_radix(&trimmed[1..2], 16).ok().map(|v| v * 17);
            let b = u8::from_str_radix(&trimmed[2..3], 16).ok().map(|v| v * 17);
            match (r, g, b) {
                (Some(r), Some(g), Some(b)) => Some((r, g, b)),
                _ => None,
            }
        }
        6 if trimmed.bytes().all(|b| b.is_ascii_hexdigit()) => {
            let r = u8::from_str_radix(&trimmed[0..2], 16).ok();
            let g = u8::from_str_radix(&trimmed[2..4], 16).ok();
            let b = u8::from_str_radix(&trimmed[4..6], 16).ok();
            match (r, g, b) {
                (Some(r), Some(g), Some(b)) => Some((r, g, b)),
                _ => None,
            }
        }
        _ => None,
    };
    let (r, g, b) = parsed.unwrap_or((0x7C, 0x5C, 0xFF));
    Color::from_rgb8(r, g, b)
}

fn readable_on_color(bg: Color) -> Color {
    let luminance = 0.2126 * bg.r + 0.7152 * bg.g + 0.0722 * bg.b;
    if luminance > 0.56 {
        Color::from_rgb8(0x11, 0x11, 0x16)
    } else {
        Color::WHITE
    }
}

pub fn with_alpha(color: Color, alpha: f32) -> Color {
    Color { a: alpha, ..color }
}

pub fn resolve_theme(mode: ThemeMode, system_dark: bool, accent_hex: &str) -> (Theme, Palette) {
    let dark = match mode {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::System => system_dark,
    };
    let parsed_accent = parse_hex_color(accent_hex);
    let accent_luma =
        0.2126 * parsed_accent.r + 0.7152 * parsed_accent.g + 0.0722 * parsed_accent.b;
    let accent = if !dark && accent_luma > 0.78 {
        Color::from_rgb8(0x27, 0x27, 0x2A)
    } else {
        parsed_accent
    };
    let on_accent = readable_on_color(accent);

    let palette = if dark {
        Palette {
            dark: true,
            surface: Color::from_rgb8(0x12, 0x12, 0x15),
            panel_bg: Color::from_rgb8(0x19, 0x19, 0x1D),
            input_bg: Color::from_rgb8(0x1C, 0x1C, 0x21),
            row_selected: with_alpha(accent, 0.12),
            row_hover: Color::from_rgba8(0xFF, 0xFF, 0xFF, 0.05),
            badge_bg: Color::from_rgba8(0xFF, 0xFF, 0xFF, 0.065),
            instant_bg: Color::from_rgb8(0x19, 0x19, 0x1D),
            border: Color::from_rgba8(0xFF, 0xFF, 0xFF, 0.11),
            divider: Color::from_rgba8(0xFF, 0xFF, 0xFF, 0.07),
            text: Color::from_rgb8(0xF3, 0xF4, 0xF6),
            muted: Color::from_rgb8(0x93, 0x93, 0x9E),
            accent,
            accent_soft: with_alpha(accent, 0.18),
            on_accent,
            danger: Color::from_rgb8(0xF8, 0x71, 0x71),
            success: Color::from_rgb8(0x34, 0xD3, 0x99),
        }
    } else {
        Palette {
            dark: false,
            surface: Color::from_rgb8(0xF7, 0xF8, 0xFB),
            panel_bg: Color::from_rgb8(0xFF, 0xFF, 0xFF),
            input_bg: Color::from_rgb8(0xFF, 0xFF, 0xFF),
            row_selected: with_alpha(accent, 0.10),
            row_hover: Color::from_rgba8(0x11, 0x18, 0x27, 0.045),
            badge_bg: Color::from_rgba8(0x11, 0x18, 0x27, 0.06),
            instant_bg: Color::from_rgb8(0xFF, 0xFF, 0xFF),
            border: Color::from_rgba8(0x11, 0x18, 0x27, 0.11),
            divider: Color::from_rgba8(0x11, 0x18, 0x27, 0.075),
            text: Color::from_rgb8(0x14, 0x16, 0x1F),
            muted: Color::from_rgb8(0x61, 0x68, 0x7A),
            accent,
            accent_soft: with_alpha(accent, 0.14),
            on_accent,
            danger: Color::from_rgb8(0xDC, 0x26, 0x26),
            success: Color::from_rgb8(0x05, 0x96, 0x69),
        }
    };

    let iced_palette = IcedPalette {
        background: palette.surface,
        text: palette.text,
        primary: palette.accent,
        success: palette.success,
        danger: palette.danger,
        warning: Color::from_rgb8(0xF5, 0x9E, 0x0B),
    };
    let name = if dark { "Fletch Dark" } else { "Fletch Light" };
    let theme = Theme::Custom(std::sync::Arc::new(theme::Custom::new(
        name.to_string(),
        iced_palette,
    )));
    (theme, palette)
}

pub fn window_frame(palette: Palette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: None,
        border: Border::default(),
        shadow: Shadow::default(),
        text_color: Some(palette.text),
        snap: true,
    }
}

pub fn divider_bar(palette: Palette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(palette.divider)),
        ..Default::default()
    }
}

pub fn accent_bar(palette: Palette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(palette.accent)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: Radius::from(2.0),
        },
        ..Default::default()
    }
}

pub fn instant_card(palette: Palette, selected: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(if selected {
            palette.row_selected
        } else {
            palette.instant_bg
        })),
        border: Border {
            color: with_alpha(palette.accent, if selected { 0.55 } else { 0.30 }),
            width: 1.0,
            radius: Radius::from(11.0),
        },
        text_color: Some(palette.text),
        ..Default::default()
    }
}

pub fn preview_panel(palette: Palette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(palette.panel_bg)),
        border: Border {
            color: palette.border,
            width: 1.0,
            radius: Radius::from(10.0),
        },
        text_color: Some(palette.text),
        ..Default::default()
    }
}

pub fn log_surface(palette: Palette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(palette.panel_bg)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: Radius::from(6.0),
        },
        text_color: Some(palette.text),
        ..Default::default()
    }
}

pub fn badge_chip(palette: Palette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(palette.badge_bg)),
        border: Border {
            color: palette.divider,
            width: 1.0,
            radius: Radius::from(5.0),
        },
        text_color: Some(palette.muted),
        ..Default::default()
    }
}

pub fn kbd_chip(palette: Palette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(palette.badge_bg)),
        border: Border {
            color: palette.border,
            width: 1.0,
            radius: Radius::from(4.0),
        },
        text_color: Some(palette.text),
        ..Default::default()
    }
}

pub fn accent_chip(palette: Palette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(palette.accent_soft)),
        border: Border {
            color: with_alpha(palette.accent, 0.38),
            width: 1.0,
            radius: Radius::from(6.0),
        },
        text_color: Some(palette.accent),
        ..Default::default()
    }
}

pub fn sliding_highlight(palette: Palette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(palette.row_selected)),
        border: Border {
            color: with_alpha(palette.accent, 0.36),
            width: 1.0,
            radius: Radius::from(9.0),
        },
        shadow: Shadow::default(),
        ..Default::default()
    }
}

pub fn list_row_button(palette: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = if matches!(status, button::Status::Hovered | button::Status::Pressed) {
            Some(Background::Color(palette.row_hover))
        } else {
            None
        };
        button::Style {
            background: bg,
            text_color: palette.text,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: Radius::from(9.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn row_hover_container(palette: Palette, hovered: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: hovered.then_some(Background::Color(palette.row_hover)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: Radius::from(9.0),
        },
        ..Default::default()
    }
}

pub fn transparent_row_button(
    palette: Palette,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, _| button::Style {
        background: None,
        text_color: palette.text,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: Radius::from(9.0),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn swatch_box(rgb: [u8; 3], border_color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(Color::from_rgb8(rgb[0], rgb[1], rgb[2]))),
        border: Border {
            color: border_color,
            width: 1.0,
            radius: Radius::from(8.0),
        },
        ..Default::default()
    }
}

pub fn monogram_box(bg: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(with_alpha(bg, 0.22))),
        border: Border {
            color: with_alpha(bg, 0.42),
            width: 1.0,
            radius: Radius::from(8.0),
        },
        text_color: Some(bg),
        ..Default::default()
    }
}

pub fn search_input(palette: Palette) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_, _| text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: Radius::from(0.0),
        },
        icon: palette.muted,
        placeholder: with_alpha(palette.muted, 0.68),
        value: palette.text,
        selection: palette.accent_soft,
    }
}

pub fn form_input(palette: Palette) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_, status| {
        let focused = matches!(status, text_input::Status::Focused { .. });
        text_input::Style {
            background: Background::Color(palette.input_bg),
            border: Border {
                color: if focused {
                    with_alpha(palette.accent, 0.65)
                } else {
                    palette.border
                },
                width: 1.0,
                radius: Radius::from(7.0),
            },
            icon: palette.muted,
            placeholder: with_alpha(palette.muted, 0.62),
            value: palette.text,
            selection: palette.accent_soft,
        }
    }
}

pub fn row_button(palette: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = if matches!(status, button::Status::Hovered | button::Status::Pressed) {
            Some(Background::Color(palette.row_hover))
        } else {
            None
        };
        button::Style {
            background: bg,
            text_color: palette.text,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: Radius::from(9.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn pill_button(
    palette: Palette,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = if active {
            palette.accent_soft
        } else if matches!(status, button::Status::Hovered | button::Status::Pressed) {
            palette.row_hover
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if active {
                palette.accent
            } else {
                palette.muted
            },
            border: Border {
                color: if active {
                    with_alpha(palette.accent, 0.38)
                } else {
                    Color::TRANSPARENT
                },
                width: if active { 1.0 } else { 0.0 },
                radius: Radius::from(6.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn accent_button(palette: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = if matches!(status, button::Status::Hovered) {
            with_alpha(palette.accent, 0.88)
        } else {
            palette.accent
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: palette.on_accent,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: Radius::from(7.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn subtle_button(palette: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = if matches!(status, button::Status::Hovered | button::Status::Pressed) {
            palette.row_selected
        } else {
            palette.badge_bg
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: palette.text,
            border: Border {
                color: palette.border,
                width: 1.0,
                radius: Radius::from(7.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn danger_button(palette: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = if matches!(status, button::Status::Hovered | button::Status::Pressed) {
            with_alpha(palette.danger, 0.22)
        } else {
            with_alpha(palette.danger, 0.12)
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: palette.danger,
            border: Border {
                color: with_alpha(palette.danger, 0.35),
                width: 1.0,
                radius: Radius::from(7.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn subtle_scrollable(
    palette: Palette,
) -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
    move |_, status| {
        let scroller_color = match status {
            scrollable::Status::Hovered { .. } | scrollable::Status::Dragged { .. } => {
                with_alpha(palette.muted, 0.55)
            }
            _ => with_alpha(palette.muted, 0.22),
        };
        scrollable::Style {
            container: container::Style::default(),
            vertical_rail: scrollable::Rail {
                background: None,
                border: Border::default(),
                scroller: scrollable::Scroller {
                    background: Background::Color(scroller_color),
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: Radius::from(4.0),
                    },
                },
            },
            horizontal_rail: scrollable::Rail {
                background: None,
                border: Border::default(),
                scroller: scrollable::Scroller {
                    background: Background::Color(scroller_color),
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: Radius::from(4.0),
                    },
                },
            },
            gap: None,
            auto_scroll: scrollable::AutoScroll {
                background: Background::Color(palette.surface),
                border: Border::default(),
                shadow: Shadow::default(),
                icon: palette.muted,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_and_falls_back_on_invalid() {
        assert_eq!(parse_hex_color("#ff0080"), Color::from_rgb8(255, 0, 128));
        assert_eq!(parse_hex_color("0f8"), Color::from_rgb8(0, 255, 136));
        assert_eq!(
            parse_hex_color("not-a-hex"),
            Color::from_rgb8(0x7C, 0x5C, 0xFF)
        );
    }

    #[test]
    fn resolves_dark_light_and_system_themes() {
        let (_, dark) = resolve_theme(ThemeMode::Dark, false, "#3B82F6");
        let (_, light) = resolve_theme(ThemeMode::Light, true, "#3B82F6");
        let (_, sys_dark) = resolve_theme(ThemeMode::System, true, "#3B82F6");
        let (_, sys_light) = resolve_theme(ThemeMode::System, false, "#3B82F6");
        assert!(dark.dark);
        assert!(!light.dark);
        assert!(sys_dark.dark);
        assert!(!sys_light.dark);
        assert_eq!(dark.accent, Color::from_rgb8(0x3B, 0x82, 0xF6));
    }

    #[test]
    fn window_frame_adds_no_full_window_painting() {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let (theme, palette) = resolve_theme(mode, true, "#7C5CFF");
            let style = window_frame(palette)(&theme);
            assert_eq!(style.shadow.color.a, 0.0);
            assert_eq!(style.background, None);
            assert_eq!(theme.palette().background, palette.surface);
            assert_eq!(style.border.width, 0.0);
        }
    }

    #[test]
    fn mono_accent_adapts_in_light_mode() {
        let (_, dark) = resolve_theme(ThemeMode::Dark, true, "#E4E4E7");
        let (_, light) = resolve_theme(ThemeMode::Light, false, "#E4E4E7");
        assert_eq!(dark.accent, Color::from_rgb8(0xE4, 0xE4, 0xE7));
        assert_eq!(light.accent, Color::from_rgb8(0x27, 0x27, 0x2A));
    }
}
