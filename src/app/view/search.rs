use super::scripts::view_script_run_drawer;
use super::{SlidingListLayout, monogram_icon, sliding_list};
use crate::app::model::{PaletteMode, RankedItem, SearchFilter, SearchItem};
use crate::app::{App, Message, ROW_GAP, ROW_HEIGHT, ScriptRunState};
use crate::theme::{self, Palette};
use iced::font::{self, Font};
use iced::widget::text::{Span, Wrapping};
use iced::widget::{
    Column, button, column, container, image, mouse_area, rich_text, row, space, span, text,
};
use iced::{Alignment, Color, ContentFit, Element, Fill, Padding};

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
            .size(12)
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

fn view_script_log<'a>(
    app: &'a App,
    palette: Palette,
    run: &'a ScriptRunState,
) -> iced::widget::Container<'a, Message> {
    container(view_script_run_drawer(app, palette, run))
        .padding(Padding {
            top: 6.0,
            right: 12.0,
            bottom: 8.0,
            left: 12.0,
        })
        .width(Fill)
}

pub(super) fn view_search_body(app: &App, palette: Palette) -> Element<'_, Message> {
    if app.script_log_expanded()
        && let Some(run) = &app.script_run
    {
        return view_script_log(app, palette, run).height(Fill).into();
    }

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
                .size(12)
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
            SearchFilter::Windows if app.windows.is_empty() => (
                "No open windows found",
                "Lists open windows so you can jump straight to any app or workspace.",
            ),
            SearchFilter::Scripts if app.scripts.is_empty() => (
                "No custom scripts yet",
                "Click + Add Script, run `fletch --add-script`, or drop any .sh/.py/.js file in ~/.config/fletch/scripts/",
            ),
            SearchFilter::All | SearchFilter::Files if app.files_limit_reached() => (
                "No matching results",
                "Too many files to search them all. Raise max_indexed_files in the config file to include more.",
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
                .center_y(Fill)
                .height(Fill)
                .width(Fill)
                .padding(Padding::from([16, 20])),
        );
    } else {
        let mut rows = Column::new().spacing(ROW_GAP).width(Fill);
        for (idx, ranked) in app.cached_results.iter().enumerate() {
            rows = rows.push(view_result_row(app, palette, idx, ranked));
        }

        let show_pill = !(has_instant && app.selected_index == 0) && !app.cached_results.is_empty();
        body = body.push(sliding_list(
            palette,
            rows,
            show_pill,
            app.selection_y,
            SlidingListLayout {
                row_height: ROW_HEIGHT,
                bar_height: 22.0,
                bar_pad_x: 10.0,
                container_pad: Padding::from([4, 12]),
            },
            app.results_scroll_id.clone(),
        ));
    }

    if let Some(run) = &app.script_run {
        body = body.push(view_script_log(app, palette, run));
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
    .style(theme::row_button(palette))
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
        SearchItem::Emoji { glyph, .. } => monogram_icon(glyph, Color::from_rgb8(0xF5, 0x9E, 0x0B)),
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
    .on_press(Message::ActivateResult(idx));

    if app.filter == SearchFilter::Scripts
        && let SearchItem::Script(script) = &ranked.item
    {
        let main_btn = main_btn.style(theme::transparent_row_button(palette));
        let edit_btn = button(text("Edit").size(11))
            .padding([4, 8])
            .style(theme::subtle_button(palette))
            .on_press(Message::OpenEditScript(script.clone()));
        let del_btn = button(text("Del").size(11))
            .padding([4, 8])
            .style(theme::danger_button(palette))
            .on_press(Message::AskDeleteScript(
                script.path.clone(),
                script.title.clone(),
            ));
        let row_widget = row![main_btn, edit_btn, del_btn]
            .spacing(6)
            .align_y(Alignment::Center)
            .padding(Padding {
                top: 0.0,
                right: 10.0,
                bottom: 0.0,
                left: 0.0,
            })
            .height(ROW_HEIGHT);

        mouse_area(container(row_widget).width(Fill).height(ROW_HEIGHT).style(
            theme::row_hover_container(palette, app.hovered_script_row == Some(idx)),
        ))
        .on_enter(Message::ScriptRowHovered(idx))
        .on_exit(Message::ScriptRowUnhovered(idx))
        .into()
    } else {
        main_btn.style(theme::list_row_button(palette)).into()
    }
}
