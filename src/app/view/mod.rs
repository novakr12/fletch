mod clipboard;
mod scripts;
mod search;
mod settings;
mod shortcut_field;
mod smooth_scroll;

use super::model::{PaletteMode, SearchFilter};
use super::{App, Message};
use crate::theme::{self, Palette};
use iced::font::{self, Font};
use iced::widget::{
    Column, button, column, container, row, scrollable, space, stack, text, text_input,
};
use iced::{Alignment, Color, Element, Fill, Padding};
use shortcut_field::shortcut_field;
use smooth_scroll::smooth_scroll;

pub fn render(app: &App) -> Element<'_, Message> {
    let palette = app.palette();

    let header = view_header(app, palette);
    let body: Element<'_, Message> = match &app.mode {
        PaletteMode::Search => search::view_search_body(app, palette),
        PaletteMode::Clipboard => clipboard::view_clipboard_body(app, palette),
        PaletteMode::Settings => settings::view_settings_body(app, palette),
        PaletteMode::AddScript(draft) => scripts::view_add_script_body(app, palette, draft),
        PaletteMode::ScriptArg { script, input } => {
            scripts::view_script_arg_body(palette, &script.title, &script.description, input)
        }
    };
    let footer = view_footer(app, palette);

    let card = column![header, rule(palette), body, rule(palette), footer]
        .width(Fill)
        .height(Fill);

    container(card)
        .width(Fill)
        .height(Fill)
        .style(theme::window_frame(palette))
        .into()
}

pub(super) fn rule<'a>(palette: Palette) -> Element<'a, Message> {
    container(space().height(1))
        .width(Fill)
        .style(theme::divider_bar(palette))
        .into()
}

pub(super) fn kbd<'a>(palette: Palette, key: &'a str) -> Element<'a, Message> {
    container(text(key).size(10).font(Font {
        weight: font::Weight::Medium,
        ..Font::DEFAULT
    }))
    .padding(Padding::from([2, 5]))
    .style(theme::kbd_chip(palette))
    .into()
}

pub(super) fn key_hint<'a>(palette: Palette, key: &'a str, label: &'a str) -> Element<'a, Message> {
    row![kbd(palette, key), text(label).size(11).color(palette.muted)]
        .spacing(5)
        .align_y(Alignment::Center)
        .into()
}

pub(super) fn monogram_icon<'a>(label: &str, bg: Color) -> Element<'a, Message> {
    let ch: String = if label.len() <= 2 && !label.is_empty() {
        label.to_string()
    } else {
        label
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "•".to_string())
    };
    container(text(ch).size(12).font(Font {
        weight: font::Weight::Semibold,
        ..Font::DEFAULT
    }))
    .width(28)
    .height(28)
    .center_x(28)
    .center_y(28)
    .style(theme::monogram_box(bg))
    .into()
}

pub(super) struct SlidingListLayout {
    pub row_height: f32,
    pub bar_height: f32,
    pub bar_pad_x: f32,
    pub container_pad: Padding,
}

/// Shared scrollable list with an animated sliding highlight pill underneath rows.
pub(super) fn sliding_list<'a>(
    palette: Palette,
    rows: Column<'a, Message>,
    show_pill: bool,
    selection_y: f32,
    layout: SlidingListLayout,
    scroll_id: iced::widget::Id,
) -> Element<'a, Message> {
    let stacked: Element<'a, Message> = if show_pill {
        let pill = container(
            row![
                container(space().width(3).height(layout.bar_height))
                    .width(3)
                    .height(layout.bar_height)
                    .style(theme::accent_bar(palette)),
                space().width(Fill),
            ]
            .align_y(Alignment::Center)
            .padding(Padding::from([0.0, layout.bar_pad_x]))
            .height(Fill),
        )
        .width(Fill)
        .height(layout.row_height)
        .style(theme::sliding_highlight(palette));

        let pill_layer = column![space().height(selection_y.max(0.0)), pill]
            .width(Fill)
            .height(Fill);
        stack![rows].push_under(pill_layer).width(Fill).into()
    } else {
        rows.into()
    };

    smooth_scroll(
        scrollable(container(stacked).padding(layout.container_pad))
            .id(scroll_id)
            .height(Fill)
            .width(Fill)
            .on_scroll(|vp| Message::ResultsScrolled {
                offset_y: vp.absolute_offset().y,
                viewport_h: vp.bounds().height,
            })
            .style(theme::subtle_scrollable(palette)),
    )
}

fn view_header(app: &App, palette: Palette) -> Element<'_, Message> {
    let lead: Option<Element<'_, Message>> = match &app.mode {
        PaletteMode::Search | PaletteMode::Clipboard => None,
        _ => {
            let label = match &app.mode {
                PaletteMode::Settings => "Settings",
                PaletteMode::AddScript(draft) => {
                    if draft.editing_path.is_some() {
                        "Edit Script"
                    } else {
                        "New Script"
                    }
                }
                PaletteMode::ScriptArg { .. } => "Script",
                PaletteMode::Search | PaletteMode::Clipboard => "Fletch",
            };
            Some(
                container(text(label).size(11))
                    .padding([3, 8])
                    .style(theme::accent_chip(palette))
                    .into(),
            )
        }
    };

    let main_input: Element<'_, Message> = match &app.mode {
        PaletteMode::Search | PaletteMode::Clipboard => {
            let placeholder = match app.mode {
                PaletteMode::Clipboard => "Filter copied text & images…",
                _ => "Search apps, windows, files, math, !bangs…",
            };
            let field = text_input(placeholder, &app.query)
                .id(app.search_input_id.clone())
                .on_input(Message::QueryChanged)
                .size(19)
                .padding([6, 4])
                .style(theme::search_input(palette))
                .width(Fill);
            shortcut_field(field, |key, modifiers| app.is_shortcut(key, modifiers))
        }
        PaletteMode::ScriptArg { script: _, input } => {
            let field = text_input("Enter argument…", input)
                .id(app.script_arg_input_id.clone())
                .on_input(Message::ScriptArgChanged)
                .on_submit(Message::ScriptArgSubmit)
                .size(18)
                .padding([6, 4])
                .style(theme::search_input(palette))
                .width(Fill);
            shortcut_field(field, |key, modifiers| app.is_shortcut(key, modifiers))
        }
        PaletteMode::Settings => text("Preferences & Index")
            .size(18)
            .color(palette.text)
            .width(Fill)
            .into(),
        PaletteMode::AddScript(draft) => text(if draft.editing_path.is_some() {
            "Edit Script"
        } else {
            "Add Script or Command"
        })
        .size(18)
        .color(palette.text)
        .width(Fill)
        .into(),
    };

    let right_slot: Element<'_, Message> = match app.mode {
        PaletteMode::Search => {
            let clip_count = app.clipboard.items.len();
            let clip_pill = button(
                row![
                    text(format!("Clipboard ({clip_count})")).size(11),
                    kbd(palette, &app.parsed_keybinds.toggle_clipboard_label),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([4, 9])
            .style(theme::subtle_button(palette))
            .on_press(Message::ModeSelected(PaletteMode::Clipboard));

            let mut right = row![clip_pill].spacing(8).align_y(Alignment::Center);
            if app.loading_files {
                right = right.push(text("indexing…").size(10).color(palette.muted));
            }
            right.into()
        }
        PaletteMode::Clipboard => button(
            row![
                text("Search").size(11),
                kbd(palette, &app.parsed_keybinds.toggle_clipboard_label),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([4, 9])
        .style(theme::subtle_button(palette))
        .on_press(Message::Back)
        .into(),
        _ => button(text("Back").size(12))
            .padding([4, 10])
            .style(theme::subtle_button(palette))
            .on_press(Message::Back)
            .into(),
    };

    let mut header_row = row![].spacing(12).align_y(Alignment::Center);
    if let Some(badge) = lead {
        header_row = header_row.push(badge);
    }
    header_row = header_row.push(main_input).push(right_slot);

    container(header_row)
        .padding(Padding::from([14, 18]))
        .width(Fill)
        .into()
}

fn view_footer(app: &App, palette: Palette) -> Element<'_, Message> {
    let left: Element<'_, Message> = if let Some(toast) = &app.toast {
        let color = if toast.is_error {
            palette.danger
        } else {
            palette.success
        };
        text(&toast.text).size(12).color(color).into()
    } else {
        match app.mode {
            PaletteMode::Search
                if app.script_log_expanded() && app.interactive_script_running() =>
            {
                row![
                    key_hint(palette, "↵", "Send"),
                    key_hint(palette, "↑↓", "Results"),
                    key_hint(palette, "PgUp/PgDn", "Scroll"),
                ]
                .spacing(12)
                .align_y(Alignment::Center)
                .into()
            }
            PaletteMode::Search if app.script_log_expanded() => row![
                key_hint(palette, "↑↓", "Results"),
                key_hint(palette, "PgUp/PgDn", "Scroll"),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .into(),
            PaletteMode::Search if app.filter == SearchFilter::Scripts => row![
                key_hint(palette, "↑↓", "Move"),
                key_hint(palette, "↵", "Run"),
                key_hint(palette, &app.parsed_keybinds.edit_script_label, "Edit"),
                key_hint(palette, &app.parsed_keybinds.delete_script_label, "Remove"),
                key_hint(palette, &app.parsed_keybinds.next_filter_label, "Filter"),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .into(),
            PaletteMode::Search => row![
                key_hint(palette, "↑↓", "Move"),
                key_hint(palette, "↵", "Open"),
                key_hint(palette, "Ctrl+↵", "Reveal"),
                key_hint(
                    palette,
                    &app.parsed_keybinds.toggle_clipboard_label,
                    "Clipboard"
                ),
                key_hint(palette, &app.parsed_keybinds.next_filter_label, "Filter"),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .into(),
            PaletteMode::Clipboard => row![
                key_hint(palette, "↑↓", "Preview"),
                key_hint(palette, "↵", "Copy"),
                key_hint(palette, "Alt+1–9", "Quick"),
                key_hint(palette, "Ctrl+↵", "Pin"),
                key_hint(palette, "Del", "Remove"),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .into(),
            PaletteMode::AddScript(_) => text("Save to add to Scripts")
                .size(11)
                .color(palette.muted)
                .into(),
            PaletteMode::ScriptArg { .. } => key_hint(palette, "↵", "Run script"),
            PaletteMode::Settings => text("Changes are saved automatically")
                .size(11)
                .color(palette.muted)
                .into(),
        }
    };

    let right = if app.mode != PaletteMode::Search {
        key_hint(palette, "Esc", "Back")
    } else if app.script_run.as_ref().is_some_and(|r| !r.running) {
        key_hint(palette, "Esc", "Close log")
    } else {
        key_hint(palette, "Esc", "Hide")
    };

    container(
        row![left, space().width(Fill), right]
            .align_y(Alignment::Center)
            .width(Fill),
    )
    .padding(Padding::from([8, 16]))
    .width(Fill)
    .into()
}
