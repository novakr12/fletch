use super::model::{PaletteMode, RankedItem, SearchFilter, SearchItem};
use super::{App, CLIP_ROW_HEIGHT, Message, ROW_GAP, ROW_HEIGHT, ScriptRunState};
use crate::theme::{self, ACCENT_PRESETS, Palette};
use fletch_core::clipboard::{ClipboardItem, ClipboardKind};
use fletch_core::config::{self, ThemeMode};
use fletch_core::scripts::ScriptMode;
use iced::font::{self, Font};
use iced::widget::text::{Span, Wrapping};
use iced::widget::{
    Column, button, column, container, image, rich_text, row, scrollable, space, span, stack, text,
    text_input,
};
use iced::{Alignment, Color, ContentFit, Element, Fill, FillPortion, Padding};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn render(app: &App) -> Element<'_, Message> {
    let palette = app.palette();

    let header = view_header(app, palette);
    let body: Element<'_, Message> = match &app.mode {
        PaletteMode::Search => view_search_body(app, palette),
        PaletteMode::Clipboard => view_clipboard_body(app, palette),
        PaletteMode::Settings => view_settings_body(app, palette),
        PaletteMode::AddScript {
            editing_path,
            title,
            description,
            command,
            is_multiline,
            mode,
            timeout_secs,
            needs_arg,
        } => view_add_script_body(
            app,
            palette,
            editing_path.as_deref(),
            title,
            description,
            command,
            *is_multiline,
            *mode,
            *timeout_secs,
            *needs_arg,
        ),
        PaletteMode::ScriptArg { script, input } => {
            view_script_arg_body(palette, &script.title, &script.description, input)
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

fn rule<'a>(palette: Palette) -> Element<'a, Message> {
    container(space().height(1))
        .width(Fill)
        .style(theme::divider_bar(palette))
        .into()
}

fn kbd<'a>(palette: Palette, key: &'a str) -> Element<'a, Message> {
    container(text(key).size(10).font(Font {
        weight: font::Weight::Medium,
        ..Font::DEFAULT
    }))
    .padding(Padding::from([2, 5]))
    .style(theme::kbd_chip(palette))
    .into()
}

fn key_hint<'a>(palette: Palette, key: &'a str, label: &'a str) -> Element<'a, Message> {
    row![kbd(palette, key), text(label).size(11).color(palette.muted)]
        .spacing(5)
        .align_y(Alignment::Center)
        .into()
}

fn view_header(app: &App, palette: Palette) -> Element<'_, Message> {
    let lead: Option<Element<'_, Message>> = match &app.mode {
        PaletteMode::Search | PaletteMode::Clipboard => None,
        _ => {
            let label = match &app.mode {
                PaletteMode::Settings => "Settings",
                PaletteMode::AddScript { editing_path, .. } => {
                    if editing_path.is_some() {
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
            text_input(placeholder, &app.query)
                .id(app.search_input_id.clone())
                .on_input(Message::QueryChanged)
                .size(19)
                .padding([6, 4])
                .style(theme::search_input(palette))
                .width(Fill)
                .into()
        }
        PaletteMode::ScriptArg { script: _, input } => text_input("Enter argument…", input)
            .id(app.script_arg_input_id.clone())
            .on_input(Message::ScriptArgChanged)
            .on_submit(Message::ScriptArgSubmit)
            .size(18)
            .padding([6, 4])
            .style(theme::search_input(palette))
            .width(Fill)
            .into(),
        PaletteMode::Settings => text("Preferences & Index")
            .size(18)
            .color(palette.text)
            .width(Fill)
            .into(),
        PaletteMode::AddScript { editing_path, .. } => text(if editing_path.is_some() {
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
                    kbd(palette, "Alt+V"),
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
            row![text("Search").size(11), kbd(palette, "Alt+V")]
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

fn view_filter_strip(app: &App, palette: Palette) -> Element<'_, Message> {
    let mut tabs = row![].spacing(6).align_y(Alignment::Center);

    for filter in SearchFilter::ALL {
        let active = app.mode == PaletteMode::Search && app.filter == filter;
        tabs = tabs.push(
            button(text(filter.label()).size(12))
                .padding([4, 10])
                .style(theme::pill_button(palette, active))
                .on_press(Message::FilterSelected(filter)),
        );
    }

    tabs = tabs.push(space().width(Fill));
    let count = app.cached_results.len() + usize::from(app.has_instant_card());
    tabs = tabs.push(
        text(format!("{count} results"))
            .size(11)
            .color(palette.muted),
    );
    tabs = tabs.push(
        button(text("Settings").size(12))
            .padding([4, 10])
            .style(theme::pill_button(
                palette,
                app.mode == PaletteMode::Settings,
            ))
            .on_press(Message::ModeSelected(PaletteMode::Settings)),
    );

    container(tabs)
        .padding(Padding::from([8, 16]))
        .width(Fill)
        .into()
}

fn view_search_body(app: &App, palette: Palette) -> Element<'_, Message> {
    let strip = view_filter_strip(app, palette);
    let has_instant = app.has_instant_card();

    let mut body = column![strip].height(Fill).width(Fill);

    if app.filter == SearchFilter::Scripts {
        let scripts_bar = row![
            button(text("+ Add Script").size(12))
                .padding([5, 11])
                .style(theme::accent_button(palette))
                .on_press(Message::OpenAddScript),
            button(text("Open Folder").size(12))
                .padding([5, 10])
                .style(theme::subtle_button(palette))
                .on_press(Message::OpenScriptsFolder),
            button(text("Reload").size(12))
                .padding([5, 10])
                .style(theme::subtle_button(palette))
                .on_press(Message::ReloadIndex),
            space().width(Fill),
            text(format!("{} scripts", app.scripts.len()))
                .size(11)
                .color(palette.muted),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        body = body.push(
            container(scripts_bar)
                .padding(Padding {
                    top: 0.0,
                    right: 16.0,
                    bottom: 6.0,
                    left: 16.0,
                })
                .width(Fill),
        );
    }

    if has_instant {
        let instant_selected = app.selected_index == 0;
        body = body.push(
            container(view_instant_card(app, palette, instant_selected))
                .padding(Padding {
                    top: 2.0,
                    right: 12.0,
                    bottom: 6.0,
                    left: 12.0,
                })
                .width(Fill),
        );
    }

    if app.cached_results.is_empty() && !has_instant {
        let (title, hint) = match app.filter {
            SearchFilter::Windows => (
                "No open windows found",
                "Lists open windows so you can jump straight to any app or workspace.",
            ),
            SearchFilter::Scripts => (
                "No custom scripts yet",
                "Click + Add Script, run `fletch --add-script`, or drop any .sh/.py/.js file in ~/.config/fletch/scripts/",
            ),
            _ => (
                "No matching results",
                "Try a math expression, unit conversion, hex color, or !g query.",
            ),
        };
        let mut empty_col = column![
            text(title).size(14).color(palette.text),
            text(hint).size(12).color(palette.muted),
        ]
        .spacing(6)
        .align_x(Alignment::Center);
        if app.filter == SearchFilter::Scripts {
            empty_col = empty_col.push(
                button(text("+ Add Script").size(12))
                    .padding([7, 14])
                    .style(theme::accent_button(palette))
                    .on_press(Message::OpenAddScript),
            );
        }
        body = body.push(
            container(empty_col)
                .center_x(Fill)
                .padding(Padding::from([52, 20])),
        );
        return body.into();
    }

    let mut rows = Column::new().spacing(ROW_GAP).width(Fill);
    for (idx, ranked) in app.cached_results.iter().enumerate() {
        rows = rows.push(view_result_row(app, palette, idx, ranked));
    }

    let show_pill = !(has_instant && app.selected_index == 0) && !app.cached_results.is_empty();
    let stacked: Element<'_, Message> = if show_pill {
        let pill = container(
            row![
                container(space().width(3).height(22))
                    .width(3)
                    .height(22)
                    .style(theme::accent_bar(palette, true)),
                space().width(Fill),
            ]
            .align_y(Alignment::Center)
            .padding(Padding {
                top: 0.0,
                right: 10.0,
                bottom: 0.0,
                left: 10.0,
            })
            .height(Fill),
        )
        .width(Fill)
        .height(ROW_HEIGHT)
        .style(theme::sliding_highlight(palette));

        let pill_layer = column![space().height(app.selection_y.max(0.0)), pill]
            .width(Fill)
            .height(Fill);
        stack![rows].push_under(pill_layer).width(Fill).into()
    } else {
        rows.into()
    };

    let scroll = scrollable(container(stacked).padding(Padding::from([4, 12])))
        .id(app.results_scroll_id.clone())
        .height(Fill)
        .width(Fill)
        .on_scroll(|vp| Message::ResultsScrolled {
            offset_y: vp.absolute_offset().y,
            viewport_h: vp.bounds().height,
        })
        .style(theme::subtle_scrollable(palette));

    body = body.push(scroll);

    if let Some(run) = &app.script_run {
        body = body.push(
            container(view_script_run_drawer(app, palette, run))
                .padding(Padding {
                    top: 6.0,
                    right: 12.0,
                    bottom: 8.0,
                    left: 12.0,
                })
                .width(Fill),
        );
    }

    body.into()
}

fn view_instant_card(app: &App, palette: Palette, selected: bool) -> Element<'_, Message> {
    let (category, primary, subtitle, action_label, swatch) = if let Some(res) = &app.instant_result
    {
        let cat = if res.color_swatch.is_some() {
            "COLOR"
        } else {
            "RESULT"
        };
        (
            cat,
            res.display.clone(),
            res.subtitle.clone(),
            "↵ Copy",
            res.color_swatch,
        )
    } else if let Some(bang) = &app.bang_match {
        let sub = if bang.query.is_empty() {
            bang.url.clone()
        } else {
            format!("Search {} for \"{}\"", bang.name, bang.query)
        };
        (
            "WEB BANG",
            format!("{}  {}", bang.trigger, bang.name),
            sub,
            "↵ Open",
            None,
        )
    } else if let Some(url) = &app.direct_url {
        (
            "DIRECT URL",
            url.clone(),
            "Open link in your default browser".to_string(),
            "↵ Open",
            None,
        )
    } else {
        return space().height(0).into();
    };

    let left_col = container(
        column![
            text(category)
                .size(10)
                .font(Font {
                    weight: font::Weight::Semibold,
                    ..Font::DEFAULT
                })
                .color(palette.accent),
            text(subtitle)
                .size(12)
                .color(palette.muted)
                .wrapping(Wrapping::None),
        ]
        .spacing(3)
        .width(Fill),
    )
    .width(Fill)
    .clip(true);

    let mut right_row = row![].spacing(12).align_y(Alignment::Center);
    if let Some(rgb) = swatch {
        right_row = right_row.push(
            container(space().width(36).height(36))
                .width(36)
                .height(36)
                .style(theme::swatch_box(rgb, palette.border)),
        );
    }
    right_row = right_row.push(
        text(primary)
            .size(24)
            .font(Font {
                weight: font::Weight::Bold,
                ..Font::DEFAULT
            })
            .color(palette.text),
    );
    right_row = right_row.push(
        container(text(action_label).size(11))
            .padding([4, 9])
            .style(theme::accent_chip(palette)),
    );

    let card = button(
        row![left_col, right_row]
            .spacing(16)
            .align_y(Alignment::Center)
            .padding([12, 16]),
    )
    .padding(0)
    .width(Fill)
    .style(theme::row_button(palette, false))
    .on_press(Message::ActivateInstant);

    container(card)
        .width(Fill)
        .style(theme::instant_card(palette, selected))
        .into()
}

fn highlighted_title<'a>(
    title: &'a str,
    indices: &[usize],
    palette: Palette,
) -> Element<'a, Message> {
    if indices.is_empty() {
        return text(title)
            .size(14)
            .color(palette.text)
            .wrapping(Wrapping::None)
            .into();
    }

    let bold_accent = Font {
        weight: font::Weight::Semibold,
        ..Font::DEFAULT
    };
    let mut spans: Vec<Span<'a, iced::Never, Font>> = Vec::new();
    let mut match_pos = 0usize;
    let mut seg_start = 0usize;
    let mut seg_matched: Option<bool> = None;

    for (char_idx, (byte_idx, _)) in title.char_indices().enumerate() {
        let is_match = match_pos < indices.len() && indices[match_pos] == char_idx;
        if is_match {
            match_pos += 1;
        }
        match seg_matched {
            None => {
                seg_matched = Some(is_match);
                seg_start = byte_idx;
            }
            Some(prev) if prev != is_match => {
                let slice = &title[seg_start..byte_idx];
                let sp = if prev {
                    span(slice).color(palette.accent).font(bold_accent)
                } else {
                    span(slice).color(palette.text)
                };
                spans.push(sp);
                seg_matched = Some(is_match);
                seg_start = byte_idx;
            }
            _ => {}
        }
    }

    if let Some(prev) = seg_matched {
        let slice = &title[seg_start..];
        let sp = if prev {
            span(slice).color(palette.accent).font(bold_accent)
        } else {
            span(slice).color(palette.text)
        };
        spans.push(sp);
    }

    rich_text(spans)
        .on_link_click(iced::never)
        .size(14)
        .wrapping(Wrapping::None)
        .into()
}

fn view_result_row<'a>(
    app: &'a App,
    palette: Palette,
    idx: usize,
    ranked: &'a RankedItem,
) -> Element<'a, Message> {
    let icon_widget: Element<'a, Message> = match &ranked.item {
        SearchItem::App(entry) => {
            if let Some(handle) = entry
                .icon_path
                .as_deref()
                .and_then(|p| app.icon_cache.get(p))
            {
                image(handle.clone())
                    .width(28)
                    .height(28)
                    .content_fit(ContentFit::Contain)
                    .into()
            } else {
                monogram_icon(entry.name.as_str(), Color::from_rgb8(0x81, 0x8C, 0xF8))
            }
        }
        SearchItem::Window(w) => monogram_icon(&w.app_class, Color::from_rgb8(0x38, 0xBD, 0xF8)),
        SearchItem::System(_) => monogram_icon("⚙", Color::from_rgb8(0xA1, 0xA1, 0xAA)),
        SearchItem::Script(_) => monogram_icon(">_", Color::from_rgb8(0x34, 0xD3, 0x99)),
        SearchItem::Snippet(_) => monogram_icon("{}", Color::from_rgb8(0xFB, 0xBF, 0x24)),
        SearchItem::File(f) => monogram_icon(
            if f.is_dir { "D" } else { "F" },
            Color::from_rgb8(0x94, 0xA3, 0xB8),
        ),
        SearchItem::OpenMode { .. } => monogram_icon("F", palette.accent),
    };

    let title = highlighted_title(ranked.item.title(), &ranked.indices, palette);
    let subtitle = ranked.item.subtitle();
    let title_col = container(if subtitle.is_empty() {
        column![title].width(Fill)
    } else {
        column![
            title,
            text(subtitle)
                .size(11)
                .color(palette.muted)
                .wrapping(Wrapping::None)
        ]
        .spacing(1)
        .width(Fill)
    })
    .width(Fill)
    .clip(true);

    let badge = container(text(ranked.item.badge()).size(10))
        .padding([2, 7])
        .style(theme::badge_chip(palette));

    let has_script_del =
        app.filter == SearchFilter::Scripts && matches!(&ranked.item, SearchItem::Script(_));
    let main_btn = button(
        row![space().width(3), icon_widget, title_col, badge]
            .spacing(10)
            .align_y(Alignment::Center)
            .padding(Padding {
                top: 0.0,
                right: if has_script_del { 4.0 } else { 10.0 },
                bottom: 0.0,
                left: 10.0,
            })
            .height(Fill),
    )
    .padding(0)
    .width(Fill)
    .height(ROW_HEIGHT)
    .style(theme::list_row_button(palette))
    .on_press(Message::ActivateResult(idx));

    if app.filter == SearchFilter::Scripts
        && let SearchItem::Script(script) = &ranked.item
    {
        let edit_btn = button(text("Edit").size(11))
            .padding([4, 8])
            .style(theme::subtle_button(palette))
            .on_press(Message::OpenEditScript(script.clone()));
        let del_btn = button(text("Del").size(11))
            .padding([4, 8])
            .style(theme::danger_button(palette))
            .on_press(Message::DeleteScript(
                script.path.clone(),
                script.title.clone(),
            ));
        row![main_btn, edit_btn, del_btn]
            .spacing(6)
            .align_y(Alignment::Center)
            .padding(Padding {
                top: 0.0,
                right: 10.0,
                bottom: 0.0,
                left: 0.0,
            })
            .height(ROW_HEIGHT)
            .into()
    } else {
        main_btn.into()
    }
}

fn monogram_icon<'a>(label: &str, bg: Color) -> Element<'a, Message> {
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

fn format_relative_age(created_at: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let secs = now.saturating_sub(created_at);
    if secs < 10 {
        "just now".to_string()
    } else if secs < 60 {
        format!("{secs}s ago")
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else if secs < 86_400 {
        format!("{}h ago", secs / 3600)
    } else {
        format!("{}d ago", secs / 86_400)
    }
}

fn view_clipboard_body(app: &App, palette: Palette) -> Element<'_, Message> {
    let items = app.filtered_clipboard();
    let toolbar = container(
        row![
            text(format!("{} items saved", items.len()))
                .size(12)
                .color(palette.muted)
                .width(Fill),
            button(text("Clear Unpinned").size(11))
                .padding([4, 10])
                .style(theme::subtle_button(palette))
                .on_press(Message::ClipboardClearUnpinned),
        ]
        .align_y(Alignment::Center),
    )
    .padding(Padding::from([8, 16]));

    if items.is_empty() {
        return column![
            toolbar,
            container(
                column![
                    text("Clipboard history is empty")
                        .size(14)
                        .color(palette.text),
                    text("Copy text or images and they will appear here automatically.")
                        .size(12)
                        .color(palette.muted),
                ]
                .spacing(4)
                .align_x(Alignment::Center),
            )
            .center_x(Fill)
            .center_y(Fill),
        ]
        .height(Fill)
        .width(Fill)
        .into();
    }

    let selected_item = items.get(app.selected_index).copied();
    let mut rows = Column::new().spacing(ROW_GAP).width(Fill);
    for (idx, item) in items.iter().enumerate() {
        rows = rows.push(view_clipboard_row(palette, idx, item));
    }

    let pill = container(
        row![
            container(space().width(3).height(20))
                .width(3)
                .height(20)
                .style(theme::accent_bar(palette, true)),
            space().width(Fill),
        ]
        .align_y(Alignment::Center)
        .padding(Padding::from([0, 8]))
        .height(Fill),
    )
    .width(Fill)
    .height(CLIP_ROW_HEIGHT)
    .style(theme::sliding_highlight(palette));

    let pill_layer = column![space().height(app.selection_y.max(0.0)), pill]
        .width(Fill)
        .height(Fill);
    let stacked = stack![rows].push_under(pill_layer).width(Fill);

    let left_pane = scrollable(container(stacked).padding(Padding::from([2, 8])))
        .id(app.results_scroll_id.clone())
        .height(Fill)
        .width(FillPortion(55))
        .on_scroll(|vp| Message::ResultsScrolled {
            offset_y: vp.absolute_offset().y,
            viewport_h: vp.bounds().height,
        })
        .style(theme::subtle_scrollable(palette));

    let right_pane: Element<'_, Message> = if let Some(item) = selected_item {
        view_clipboard_preview(palette, item)
    } else {
        container(space())
            .width(FillPortion(45))
            .height(Fill)
            .into()
    };

    let split = row![left_pane, right_pane]
        .spacing(12)
        .padding(Padding {
            top: 0.0,
            right: 12.0,
            bottom: 10.0,
            left: 12.0,
        })
        .height(Fill)
        .width(Fill);

    column![toolbar, split].height(Fill).width(Fill).into()
}

fn view_clipboard_row<'a>(
    palette: Palette,
    idx: usize,
    item: &'a ClipboardItem,
) -> Element<'a, Message> {
    let thumb: Element<'a, Message> = match (item.kind, &item.image_path) {
        (ClipboardKind::Image, Some(path)) => container(
            image(image::Handle::from_path(path.clone()))
                .width(32)
                .height(24)
                .content_fit(ContentFit::Contain),
        )
        .width(32)
        .height(24)
        .center_x(32)
        .center_y(24)
        .clip(true)
        .style(theme::badge_chip(palette))
        .into(),
        (ClipboardKind::Image, None) => monogram_icon("IM", Color::from_rgb8(0xF4, 0x72, 0xB6)),
        (ClipboardKind::Text, _) => monogram_icon("T", Color::from_rgb8(0x94, 0xA3, 0xB8)),
    };

    let preview_single: String = if item.preview.chars().count() > 42 {
        let mut s: String = item.preview.chars().take(41).collect();
        s.push('…');
        s
    } else {
        item.preview.clone()
    };

    let mut meta = row![
        text(if item.kind == ClipboardKind::Image {
            "Image"
        } else {
            "Text"
        })
        .size(10)
        .color(palette.muted),
        text(format_relative_age(item.created_at))
            .size(10)
            .color(palette.muted),
    ]
    .spacing(6);
    if item.pinned {
        meta = meta.push(
            container(text("Pinned").size(9))
                .padding([1, 5])
                .style(theme::accent_chip(palette)),
        );
    }

    let mut row_content = row![
        space().width(3),
        thumb,
        container(
            column![
                text(preview_single)
                    .size(13)
                    .color(palette.text)
                    .wrapping(Wrapping::None),
                meta
            ]
            .spacing(2)
            .width(Fill),
        )
        .width(Fill)
        .clip(true),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .padding(Padding::from([0, 8]))
    .height(Fill);

    if idx < 9 {
        let num = (idx + 1).to_string();
        row_content = row_content.push(
            container(text(num).size(10).color(palette.muted))
                .padding(Padding::from([2, 5]))
                .style(theme::kbd_chip(palette)),
        );
    }

    button(row_content)
        .padding(0)
        .width(Fill)
        .height(CLIP_ROW_HEIGHT)
        .style(theme::list_row_button(palette))
        .on_press(Message::ClipboardFocus(idx))
        .into()
}

fn view_clipboard_preview<'a>(palette: Palette, item: &'a ClipboardItem) -> Element<'a, Message> {
    let body: Element<'a, Message> = match (item.kind, &item.image_path) {
        (ClipboardKind::Image, Some(path)) => container(
            image(image::Handle::from_path(path.clone()))
                .width(Fill)
                .height(Fill)
                .content_fit(ContentFit::Contain),
        )
        .center_x(Fill)
        .center_y(Fill)
        .padding(8)
        .height(Fill)
        .clip(true)
        .into(),
        _ => scrollable(
            container(text(&item.content).size(12).color(palette.text))
                .padding(10)
                .width(Fill),
        )
        .height(Fill)
        .width(Fill)
        .style(theme::subtle_scrollable(palette))
        .into(),
    };

    let stats = match item.kind {
        ClipboardKind::Image => format!(
            "{}×{}  ·  {}",
            item.width,
            item.height,
            format_relative_age(item.created_at)
        ),
        ClipboardKind::Text => {
            let chars = item.content.chars().count();
            let lines = item.content.lines().count().max(1);
            format!(
                "{chars} chars  ·  {lines} {}  ·  {}",
                if lines == 1 { "line" } else { "lines" },
                format_relative_age(item.created_at)
            )
        }
    };

    let pin_label = if item.pinned { "Unpin" } else { "Pin" };
    let actions = row![
        button(text("Copy").size(12))
            .padding([6, 12])
            .style(theme::accent_button(palette))
            .on_press(Message::ClipboardSelect(item.id.clone())),
        button(text(pin_label).size(12))
            .padding([6, 12])
            .style(theme::subtle_button(palette))
            .on_press(Message::ClipboardTogglePin(item.id.clone())),
        space().width(Fill),
        button(text("Delete").size(12))
            .padding([6, 10])
            .style(theme::danger_button(palette))
            .on_press(Message::ClipboardDelete(item.id.clone())),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    container(
        column![
            body,
            rule(palette),
            container(column![text(stats).size(11).color(palette.muted), actions].spacing(8))
                .padding(10),
        ]
        .height(Fill)
        .width(Fill),
    )
    .width(FillPortion(45))
    .height(Fill)
    .style(theme::preview_panel(palette))
    .into()
}

#[allow(clippy::too_many_arguments)]
fn view_add_script_body<'a>(
    app: &'a App,
    palette: Palette,
    editing_path: Option<&'a Path>,
    title: &'a str,
    description: &'a str,
    command: &'a str,
    is_multiline: bool,
    mode: ScriptMode,
    timeout_secs: u64,
    needs_arg: bool,
) -> Element<'a, Message> {
    let title_row = column![
        text("Title").size(12).color(palette.muted),
        text_input("e.g. Update Soundscape", title)
            .id(app.add_script_title_id.clone())
            .on_input(Message::AddScriptTitleChanged)
            .size(13)
            .padding([8, 10])
            .style(theme::form_input(palette)),
    ]
    .spacing(5);

    let cmd_row: Element<'a, Message> = if is_multiline {
        let line_count = command.lines().count();
        container(
            text(format!(
                "Multi-line script ({line_count} lines) — saving here updates metadata and keeps your script body intact. Click Open File to edit the code."
            ))
            .size(12)
            .color(palette.muted),
        )
        .padding(10)
        .width(Fill)
        .style(theme::preview_panel(palette))
        .into()
    } else {
        column![
            text("Command or Script Path").size(12).color(palette.muted),
            text_input(
                "/path/to/script.sh or /home/novak/.local/bin/topgrade",
                command,
            )
            .on_input(Message::AddScriptCommandChanged)
            .on_submit(Message::SaveNewScript)
            .size(13)
            .padding([8, 10])
            .style(theme::form_input(palette)),
        ]
        .spacing(5)
        .into()
    };

    let desc_row = column![
        text("Description (optional)").size(12).color(palette.muted),
        text_input("Short note shown under the title", description)
            .on_input(Message::AddScriptDescChanged)
            .size(13)
            .padding([8, 10])
            .style(theme::form_input(palette)),
    ]
    .spacing(5);

    let mode_help = match mode {
        ScriptMode::Interactive => {
            "Runs inside Fletch with a live PTY so you can type y/n replies or sudo passwords."
        }
        ScriptMode::Silent => "Runs quietly in the background and shows a toast when finished.",
        _ => "Runs automatically and streams live output in the box below.",
    };

    let mode_row = column![
        row![
            text("Execution").size(12).color(palette.muted).width(78),
            button(text("Autonomous").size(12))
                .padding([5, 11])
                .style(theme::pill_button(
                    palette,
                    matches!(mode, ScriptMode::Full | ScriptMode::Compact)
                ))
                .on_press(Message::AddScriptModeChanged(ScriptMode::Full)),
            button(text("Interactive").size(12))
                .padding([5, 11])
                .style(theme::pill_button(palette, mode == ScriptMode::Interactive))
                .on_press(Message::AddScriptModeChanged(ScriptMode::Interactive)),
            button(text("Silent").size(12))
                .padding([5, 11])
                .style(theme::pill_button(palette, mode == ScriptMode::Silent))
                .on_press(Message::AddScriptModeChanged(ScriptMode::Silent)),
            space().width(Fill),
            button(
                text(if needs_arg {
                    "Takes arg: Yes"
                } else {
                    "Takes arg: No"
                })
                .size(12),
            )
            .padding([5, 10])
            .style(theme::pill_button(palette, needs_arg))
            .on_press(Message::AddScriptToggleArg),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
        text(mode_help).size(11).color(palette.muted),
    ]
    .spacing(4);

    let mut timeout_row = row![
        text("Timeout").size(12).color(palette.muted).width(78),
        button(text("30s").size(12))
            .padding([5, 11])
            .style(theme::pill_button(palette, timeout_secs == 30))
            .on_press(Message::AddScriptTimeoutChanged(30)),
        button(text("2m").size(12))
            .padding([5, 11])
            .style(theme::pill_button(palette, timeout_secs == 120))
            .on_press(Message::AddScriptTimeoutChanged(120)),
        button(text("5m").size(12))
            .padding([5, 11])
            .style(theme::pill_button(palette, timeout_secs == 300))
            .on_press(Message::AddScriptTimeoutChanged(300)),
        button(text("10m").size(12))
            .padding([5, 11])
            .style(theme::pill_button(palette, timeout_secs == 600))
            .on_press(Message::AddScriptTimeoutChanged(600)),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    if ![30, 120, 300, 600].contains(&timeout_secs) {
        timeout_row = timeout_row.push(
            container(
                text(format!("{timeout_secs}s"))
                    .size(11)
                    .color(palette.muted),
            )
            .padding([3, 8])
            .style(theme::badge_chip(palette)),
        );
    }

    let mut actions = row![
        button(
            text(if editing_path.is_some() {
                "Save Changes"
            } else {
                "Save Script"
            })
            .size(13),
        )
        .padding([8, 16])
        .style(theme::accent_button(palette))
        .on_press(Message::SaveNewScript),
        button(text("Cancel").size(13))
            .padding([8, 16])
            .style(theme::subtle_button(palette))
            .on_press(Message::Back),
        space().width(Fill),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    if let Some(path) = editing_path {
        actions = actions.push(
            button(text("Open File").size(12))
                .padding([6, 12])
                .style(theme::subtle_button(palette))
                .on_press(Message::OpenScriptFile(path.to_path_buf())),
        );
    }

    actions = actions.push(
        button(text("Open Folder").size(12))
            .padding([6, 12])
            .style(theme::subtle_button(palette))
            .on_press(Message::OpenScriptsFolder),
    );

    scrollable(
        column![title_row, cmd_row, desc_row, mode_row, timeout_row, actions]
            .spacing(12)
            .padding(20),
    )
    .height(Fill)
    .width(Fill)
    .style(theme::subtle_scrollable(palette))
    .into()
}

fn view_script_arg_body<'a>(
    palette: Palette,
    title: &'a str,
    description: &'a str,
    _input: &'a str,
) -> Element<'a, Message> {
    container(
        column![
            text(title).size(18).color(palette.text),
            text(if description.is_empty() {
                "Type an argument above and press Enter to run this script."
            } else {
                description
            })
            .size(13)
            .color(palette.muted),
            row![
                button(text("Run Script").size(13))
                    .padding([8, 16])
                    .style(theme::accent_button(palette))
                    .on_press(Message::ScriptArgSubmit),
                button(text("Cancel").size(13))
                    .padding([8, 16])
                    .style(theme::subtle_button(palette))
                    .on_press(Message::Back),
            ]
            .spacing(8),
        ]
        .spacing(14),
    )
    .padding(24)
    .height(Fill)
    .width(Fill)
    .into()
}

fn view_script_run_drawer<'a>(
    app: &'a App,
    palette: Palette,
    run: &'a ScriptRunState,
) -> Element<'a, Message> {
    let (status_label, status_color) = if run.running {
        ("Running…", palette.accent)
    } else if run.success == Some(true) {
        ("Done", palette.success)
    } else {
        ("Failed", palette.danger)
    };

    let status_pill = container(text(status_label).size(10).color(status_color))
        .padding([2, 7])
        .style(theme::badge_chip(palette));

    let mut header = row![
        status_pill,
        text(&run.title)
            .size(12)
            .font(Font {
                weight: font::Weight::Semibold,
                ..Font::DEFAULT
            })
            .color(palette.text)
            .width(Fill),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    if run.running {
        header = header.push(
            button(text("Stop").size(11))
                .padding([3, 9])
                .style(theme::danger_button(palette))
                .on_press(Message::StopRunningScript),
        );
    }

    let lines = run.terminal.lines();
    let copy_text = lines.join("\n");
    header = header.push(
        button(text("Copy").size(11))
            .padding([3, 9])
            .style(theme::subtle_button(palette))
            .on_press(Message::CopyText(
                copy_text,
                format!("Copied {} output", run.title),
            )),
    );
    header = header.push(
        button(text("✕").size(11))
            .padding([3, 8])
            .style(theme::subtle_button(palette))
            .on_press(Message::CloseScriptRun),
    );

    let mut log_text = if lines.is_empty() {
        if run.running {
            "Starting script…".to_string()
        } else {
            "(no output)".to_string()
        }
    } else {
        lines.join("\n")
    };
    if let Some(err) = &run.error {
        log_text.push_str(&format!("\n[{err}]"));
    }

    let log_scroll = scrollable(
        container(text(log_text).size(11.5).font(Font::MONOSPACE).color(
            if run.error.is_some() && lines.is_empty() {
                palette.danger
            } else {
                palette.text
            },
        ))
        .padding([8, 10])
        .width(Fill),
    )
    .id(app.script_log_scroll_id.clone())
    .height(Fill)
    .width(Fill)
    .style(theme::subtle_scrollable(palette));

    let mut drawer_col = column![
        container(header).padding(Padding::from([6, 10])),
        rule(palette),
        log_scroll,
    ]
    .height(Fill)
    .width(Fill);

    let show_input = run.interactive && run.running;
    if show_input {
        let placeholder = if run.mask_input {
            "Enter password…"
        } else {
            "Type input and press Enter (or Enter to continue)…"
        };
        let input_row = row![
            text_input(placeholder, &run.input)
                .id(app.script_stdin_id.clone())
                .secure(run.mask_input)
                .on_input(Message::ScriptStdinChanged)
                .on_submit(Message::ScriptStdinSubmit)
                .size(12)
                .padding([6, 9])
                .style(theme::form_input(palette))
                .width(Fill),
            button(text(if run.mask_input { "Show" } else { "Hide" }).size(11))
                .padding([5, 9])
                .style(theme::subtle_button(palette))
                .on_press(Message::ScriptStdinToggleMask),
            button(text("Send").size(11))
                .padding([5, 11])
                .style(theme::accent_button(palette))
                .on_press(Message::ScriptStdinSubmit),
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        drawer_col = drawer_col
            .push(rule(palette))
            .push(container(input_row).padding(Padding::from([6, 8])));
    }

    container(drawer_col)
        .height(if show_input { 220 } else { 176 })
        .width(Fill)
        .style(theme::preview_panel(palette))
        .into()
}

fn view_settings_body(app: &App, palette: Palette) -> Element<'_, Message> {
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

    scrollable(
        column![theme_row, accent_section, behavior_row, index_row, info_box]
            .spacing(16)
            .padding(20),
    )
    .height(Fill)
    .width(Fill)
    .style(theme::subtle_scrollable(palette))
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
            PaletteMode::Search if app.filter == SearchFilter::Scripts => row![
                key_hint(palette, "↑↓", "Move"),
                key_hint(palette, "↵", "Run"),
                key_hint(palette, "Ctrl+E", "Edit"),
                key_hint(palette, "Ctrl+Del", "Remove"),
                key_hint(palette, "Tab", "Filter"),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .into(),
            PaletteMode::Search => row![
                key_hint(palette, "↑↓", "Move"),
                key_hint(palette, "↵", "Open"),
                key_hint(palette, "Ctrl+↵", "Reveal"),
                key_hint(palette, "Alt+V", "Clipboard"),
                key_hint(palette, "Tab", "Filter"),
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
            _ => key_hint(palette, "Esc", "Back"),
        }
    };

    let right = key_hint(palette, "Esc", "Hide");

    container(
        row![left, space().width(Fill), right]
            .align_y(Alignment::Center)
            .width(Fill),
    )
    .padding(Padding::from([8, 16]))
    .width(Fill)
    .into()
}
