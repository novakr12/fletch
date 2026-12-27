use super::smooth_scroll;
use crate::app::{App, Message};
use crate::keybinds::KeybindTarget;
use crate::theme::{self, ACCENT_PRESETS, Palette};
use fletch_core::config::{self, ThemeMode};
use fletch_core::updates::UpdateCheck;
use iced::font::Font;
use iced::widget::{Column, button, column, container, row, scrollable, space, text};
use iced::{Alignment, Element, Fill};

fn keybind_row<'a>(app: &'a App, palette: Palette, target: KeybindTarget) -> Element<'a, Message> {
    let recording = app.recording_keybind == Some(target);
    let label = if recording {
        "Press keys… (Esc)".to_string()
    } else {
        target.get(&app.config).to_string()
    };

    let bind_btn = if recording {
        button(text(label).size(11))
            .padding([4, 10])
            .style(theme::accent_button(palette))
            .on_press(Message::StartRecordKeybind(target))
    } else {
        button(text(label).size(11).font(Font::MONOSPACE))
            .padding([4, 10])
            .style(theme::subtle_button(palette))
            .on_press(Message::StartRecordKeybind(target))
    };

    row![
        text(target.label())
            .size(12)
            .color(palette.text)
            .width(Fill),
        bind_btn,
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .into()
}

fn version_row(app: &App, palette: Palette) -> Element<'_, Message> {
    let detail = match &app.update_check {
        UpdateCheck::Idle => String::new(),
        UpdateCheck::Checking => " · Checking for updates…".to_string(),
        UpdateCheck::UpToDate => " · You're up to date.".to_string(),
        UpdateCheck::Available(version) => format!(" · Version {version} is out."),
        UpdateCheck::Failed(err) => format!(" · {err}"),
    };
    let color = match &app.update_check {
        UpdateCheck::Failed(_) => palette.danger,
        _ => palette.muted,
    };
    let checking = app.update_check == UpdateCheck::Checking;

    let mut buttons = row![].spacing(8).align_y(Alignment::Center);
    if matches!(app.update_check, UpdateCheck::Available(_)) {
        buttons = buttons.push(
            button(text("Download").size(12))
                .padding([6, 14])
                .style(theme::accent_button(palette))
                .on_press(Message::OpenDownloads),
        );
    }

    let label = if checking {
        "Checking…"
    } else {
        "Check for updates"
    };
    let check_btn = button(text(label).size(12))
        .padding([6, 12])
        .style(theme::subtle_button(palette));
    buttons = buttons.push(if checking {
        check_btn
    } else {
        check_btn.on_press(Message::CheckForUpdates)
    });

    row![
        text(format!("Fletch v{}{detail}", env!("CARGO_PKG_VERSION")))
            .size(12)
            .color(color)
            .width(Fill),
        buttons,
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .into()
}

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

    let mut behavior_col = column![behavior_row].spacing(6);
    if !app.clipboard_live {
        behavior_col = behavior_col.push(
            text("Clipboard history is updated when you open Fletch. Live history needs a desktop that supports data-control.")
                .size(12)
                .color(palette.muted),
        );
    }

    let index_row = row![
        text("Index").size(13).color(palette.text).width(140),
        button(text("Reload Apps, Files & Scripts").size(12))
            .padding([6, 14])
            .style(theme::accent_button(palette))
            .on_press(Message::ReloadIndex),
        text(format!(
            "{} apps · {} files{} · {} scripts",
            app.apps.len(),
            app.files.len(),
            if app.files_limit_reached() {
                " (limit reached)"
            } else {
                ""
            },
            app.scripts.len()
        ))
        .size(12)
        .color(palette.muted),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    let mut keybinds_col = Column::new().spacing(8).push(
        row![
            text("Keybinds").size(13).color(palette.text).width(Fill),
            button(text("Reset Defaults").size(11))
                .padding([4, 10])
                .style(theme::subtle_button(palette))
                .on_press(Message::ResetKeybinds),
        ]
        .align_y(Alignment::Center),
    );
    for target in KeybindTarget::IN_APP {
        keybinds_col = keybinds_col.push(keybind_row(app, palette, target));
    }
    let keybinds_box = container(keybinds_col)
        .padding(14)
        .width(Fill)
        .style(theme::preview_panel(palette));

    let cfg_path = config::config_path().display().to_string();
    let scripts_path = config::scripts_dir().display().to_string();

    let mut global_col = Column::new()
        .spacing(6)
        .push(text("Global Shortcuts").size(13).color(palette.text));

    #[cfg(target_os = "windows")]
    {
        global_col = global_col
            .push(
                text("Click a shortcut below and press your new key combination. Applied immediately.")
                    .size(12)
                    .color(palette.muted),
            )
            .push(space().height(2))
            .push(keybind_row(app, palette, KeybindTarget::GlobalLauncher))
            .push(keybind_row(app, palette, KeybindTarget::GlobalClipboard));
    }

    #[cfg(not(target_os = "windows"))]
    {
        let cli_bind_row = |label: &'static str, cmd: &'static str| {
            row![
                text(label).size(12).color(palette.text).width(120),
                text(cmd)
                    .size(11)
                    .font(Font::MONOSPACE)
                    .color(palette.muted)
                    .width(Fill),
                button(text("Copy").size(11))
                    .padding([4, 10])
                    .style(theme::subtle_button(palette))
                    .on_press(Message::CopyCommand(
                        cmd.to_string(),
                        format!("Copied `{cmd}`"),
                    )),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
        };
        global_col = global_col
            .push(
                text("Linux / Wayland manages global shortcuts in your compositor settings. Bind these commands:")
                    .size(12)
                    .color(palette.muted),
            )
            .push(space().height(2))
            .push(cli_bind_row("Toggle Launcher", "fletch --toggle"))
            .push(cli_bind_row("Open Clipboard", "fletch --clipboard"));
    }

    global_col = global_col
        .push(space().height(4))
        .push(
            text(format!("Config:  {cfg_path}"))
                .size(11)
                .font(Font::MONOSPACE)
                .color(palette.muted),
        )
        .push(
            text(format!("Scripts: {scripts_path}"))
                .size(11)
                .font(Font::MONOSPACE)
                .color(palette.muted),
        );

    let info_box = container(global_col)
        .padding(14)
        .width(Fill)
        .style(theme::preview_panel(palette));

    smooth_scroll(
        scrollable(
            column![
                theme_row,
                accent_section,
                behavior_col,
                index_row,
                keybinds_box,
                info_box,
                version_row(app, palette),
            ]
            .spacing(16)
            .padding(20),
        )
        .height(Fill)
        .width(Fill)
        .style(theme::subtle_scrollable(palette)),
    )
}
