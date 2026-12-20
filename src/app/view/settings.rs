use crate::app::{App, Message};
use crate::theme::{self, ACCENT_PRESETS, Palette};
use fletch_core::config::{self, ThemeMode};
use iced::font::Font;
use iced::widget::{button, column, container, row, scrollable, space, text};
use iced::{Alignment, Element, Fill, Padding};

pub(super) fn view_settings_body(app: &App, palette: Palette) -> Element<'_, Message> {
    let mut theme_row = row![text("Theme").size(13).color(palette.text).width(140)].spacing(8);
    for (mode, label) in [
        (ThemeMode::Dark, "Dark"),
        (ThemeMode::Light, "Light"),
        (ThemeMode::System, "System"),
    ] {
        theme_row = theme_row.push(
            button(text(label).size(12))
                .padding([6, 12])
                .style(theme::pill_button(palette, app.config.theme == mode))
                .on_press(Message::SetThemeMode(mode)),
        );
    }

    let accent_chip_btn = |name: &'static str, hex: &'static str| {
        let active = app.config.accent_hex.eq_ignore_ascii_case(hex);
        let c = theme::parse_hex_color(hex);
        let swatch = container(space().width(12).height(12))
            .width(12)
            .height(12)
            .style(theme::swatch_box(
                [
                    (c.r * 255.0) as u8,
                    (c.g * 255.0) as u8,
                    (c.b * 255.0) as u8,
                ],
                palette.border,
            ));
        button(
            row![swatch, text(name).size(11)]
                .spacing(6)
                .align_y(Alignment::Center),
        )
        .padding([5, 10])
        .style(theme::pill_button(palette, active))
        .on_press(Message::SetAccentHex(hex.to_string()))
    };

    let mut accent_row_1 = row![].spacing(8);
    let mut accent_row_2 = row![].spacing(8);
    for (idx, (name, hex)) in ACCENT_PRESETS.iter().enumerate() {
        if idx < 5 {
            accent_row_1 = accent_row_1.push(accent_chip_btn(name, hex));
        } else {
            accent_row_2 = accent_row_2.push(accent_chip_btn(name, hex));
        }
    }
    let accent_section = row![
        text("Accent").size(13).color(palette.text).width(140),
        column![accent_row_1, accent_row_2].spacing(6),
    ]
    .align_y(Alignment::Start);

    let behavior_row = row![
        text("Behavior").size(13).color(palette.text).width(140),
        button(
            text(if app.config.close_on_blur {
                "Close on blur: On"
            } else {
                "Close on blur: Off"
            })
            .size(12),
        )
        .padding([6, 12])
        .style(theme::pill_button(palette, app.config.close_on_blur))
        .on_press(Message::ToggleCloseOnBlur),
        button(
            text(if app.config.start_in_tray {
                "Start in tray: On"
            } else {
                "Start in tray: Off"
            })
            .size(12),
        )
        .padding([6, 12])
        .style(theme::pill_button(palette, app.config.start_in_tray))
        .on_press(Message::ToggleStartInTray),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let index_row = row![
        text("Index").size(13).color(palette.text).width(140),
        button(text("Reload Apps, Files & Scripts").size(12))
            .padding([6, 14])
            .style(theme::accent_button(palette))
            .on_press(Message::ReloadIndex),
        text(format!(
            "{} apps · {} files · {} scripts",
            app.apps.len(),
            app.files.len(),
            app.scripts.len()
        ))
        .size(12)
        .color(palette.muted),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    let cfg_path = config::config_path().display().to_string();
    let scripts_path = config::scripts_dir().display().to_string();

    let info_box = container(
        column![
            text("Global Shortcuts").size(13).color(palette.text),
            text("Linux / Wayland: bind `fletch --toggle` for launcher and `fletch --clipboard` for clipboard history. Windows registers Alt+Space automatically.")
                .size(12)
                .color(palette.muted),
            space().height(6),
            text(format!("Config:  {cfg_path}"))
                .size(11)
                .font(Font::MONOSPACE)
                .color(palette.muted),
            text(format!("Scripts: {scripts_path}"))
                .size(11)
                .font(Font::MONOSPACE)
                .color(palette.muted),
        ]
        .spacing(4),
    )
    .padding(14)
    .width(Fill)
    .style(theme::preview_panel(palette));

    let version_row = row![
        text(format!("Fletch v{}", env!("CARGO_PKG_VERSION")))
            .size(12)
            .color(palette.muted),
    ]
    .padding(Padding::from([0, 2]));

    scrollable(
        column![
            theme_row,
            accent_section,
            behavior_row,
            index_row,
            info_box,
            version_row,
        ]
        .spacing(16)
        .padding(20),
    )
    .height(Fill)
    .width(Fill)
    .style(theme::subtle_scrollable(palette))
    .into()
}
