use super::{SlidingListLayout, monogram_icon, rule, sliding_list, smooth_scroll};
use crate::app::{App, CLIP_ROW_HEIGHT, Message, ROW_GAP};
use crate::theme::{self, Palette};
use fletch_core::clipboard::{ClipboardItem, ClipboardKind};
use iced::widget::text::Wrapping;
use iced::widget::{Column, button, column, container, image, row, scrollable, space, text};
use iced::{Alignment, Color, ContentFit, Element, Fill, FillPortion, Padding};
use std::time::{SystemTime, UNIX_EPOCH};

const PREVIEW_BLOCK_BYTES: usize = 2048;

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

fn text_blocks(content: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(content);
    std::iter::from_fn(move || {
        let text = rest?;
        if text.len() <= PREVIEW_BLOCK_BYTES {
            return rest.take();
        }
        let window = &text[..text.floor_char_boundary(PREVIEW_BLOCK_BYTES)];
        let (block, after) = match window.rfind('\n').filter(|&at| at > 0) {
            Some(at) => (text[..at].strip_suffix('\r').unwrap_or(&text[..at]), at + 1),
            None => {
                let at = window
                    .rfind(char::is_whitespace)
                    .filter(|&at| at > 0)
                    .unwrap_or(window.len());
                (&text[..at], at)
            }
        };
        rest = Some(&text[after..]);
        Some(block)
    })
}

pub(super) fn view_clipboard_body(app: &App, palette: Palette) -> Element<'_, Message> {
    let indices = &app.cached_clipboard_indices;
    let mut filter_row = iced::widget::Row::new()
        .spacing(4)
        .align_y(Alignment::Center);
    for filter in crate::app::model::ClipboardFilter::ALL {
        let active = app.clipboard_filter == filter;
        filter_row = filter_row.push(
            button(text(filter.label()).size(11))
                .padding([3, 8])
                .style(theme::pill_button(palette, active))
                .on_press(Message::ClipboardFilterChanged(filter)),
        );
    }
    let mut toolbar = column![
        container(
            row![
                filter_row,
                space::horizontal().width(Fill),
                text(format!("{} items saved", app.clipboard.items.len()))
                    .size(11)
                    .color(palette.muted),
                button(text("Clear Unpinned").size(11))
                    .padding([4, 10])
                    .style(theme::subtle_button(palette))
                    .on_press(Message::ClipboardClearUnpinned),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding(Padding::from([8, 16]))
    ];
    if app.clipboard_program_missing {
        toolbar = toolbar.push(
            container(
                text("New copies are not recorded: install wl-clipboard, which Fletch needs on Wayland.")
                    .size(12)
                    .color(palette.text),
            )
            .padding(Padding::from([0, 16]).bottom(8)),
        );
    }

    if indices.is_empty() {
        let (title, hint) = if app.clipboard.items.is_empty() {
            (
                "Clipboard history is empty",
                "Copy text or images and they will appear here automatically.",
            )
        } else {
            ("No matching results", "Try a different search.")
        };
        return column![
            toolbar,
            container(
                column![
                    text(title).size(14).color(palette.text),
                    text(hint).size(12).color(palette.muted),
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

    let selected_item = indices
        .get(app.selected_index)
        .and_then(|&i| app.clipboard.items.get(i));
    let mut rows = Column::new().spacing(ROW_GAP).width(Fill);
    for (idx, &item_idx) in indices.iter().enumerate() {
        if let Some(item) = app.clipboard.items.get(item_idx) {
            rows = rows.push(view_clipboard_row(app, palette, idx, item));
        }
    }

    let list = sliding_list(
        palette,
        rows,
        true,
        app.selection_y,
        SlidingListLayout {
            row_height: CLIP_ROW_HEIGHT,
            bar_height: 20.0,
            bar_pad_x: 8.0,
            container_pad: Padding::from([2, 8]),
        },
        app.results_scroll_id.clone(),
    );
    let left_pane = container(list).width(FillPortion(55)).height(Fill);

    let right_pane: Element<'_, Message> = if let Some(item) = selected_item {
        view_clipboard_preview(app, palette, item)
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
    app: &'a App,
    palette: Palette,
    idx: usize,
    item: &'a ClipboardItem,
) -> Element<'a, Message> {
    let thumb: Element<'a, Message> = match (item.kind, &item.image_path) {
        (ClipboardKind::Image, Some(path)) => {
            if let Some(handle) = app.clip_thumbs.get(path) {
                container(
                    image(handle.clone())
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
                .into()
            } else {
                monogram_icon("IM", Color::from_rgb8(0xF4, 0x72, 0xB6))
            }
        }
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

fn view_clipboard_preview<'a>(
    app: &'a App,
    palette: Palette,
    item: &'a ClipboardItem,
) -> Element<'a, Message> {
    let body: Element<'a, Message> = match item.kind {
        ClipboardKind::Image => {
            if let Some((_, handle)) = app
                .clip_preview
                .as_ref()
                .filter(|(cached_id, _)| cached_id == &item.id)
            {
                container(
                    image(handle.clone())
                        .width(Fill)
                        .height(Fill)
                        .content_fit(ContentFit::Contain),
                )
                .center_x(Fill)
                .center_y(Fill)
                .padding(8)
                .height(Fill)
                .clip(true)
                .into()
            } else {
                container(text("Loading preview…").size(12).color(palette.muted))
                    .center_x(Fill)
                    .center_y(Fill)
                    .height(Fill)
                    .into()
            }
        }
        ClipboardKind::Text => smooth_scroll(
            scrollable(
                Column::with_children(
                    text_blocks(&item.content)
                        .map(|block| text(block).size(12).color(palette.text).into()),
                )
                .padding(10)
                .width(Fill),
            )
            .height(Fill)
            .width(Fill)
            .style(theme::subtle_scrollable(palette)),
        ),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_split_into_small_blocks_without_losing_any() {
        let lines: String = (0..500).map(|i| format!("{i} čaj ☕ line\n")).collect();
        let blocks: Vec<_> = text_blocks(&lines).collect();
        assert!(blocks.len() > 2);
        assert_eq!(blocks.join("\n"), lines);

        let windows = lines.replace('\n', "\r\n");
        let blocks: Vec<_> = text_blocks(&windows).collect();
        assert!(blocks.len() > 2);
        assert_eq!(blocks.join("\r\n"), windows);

        for one_line in ["word ☕ ".repeat(2000), "☕".repeat(5000)] {
            let text = format!("\n{one_line}");
            let blocks: Vec<_> = text_blocks(&text).collect();
            assert!(blocks.iter().all(|b| b.len() <= PREVIEW_BLOCK_BYTES));
            assert_eq!(blocks.concat(), text);
        }

        assert_eq!(text_blocks("short\n").collect::<Vec<_>>(), ["short\n"]);
        assert_eq!(text_blocks("").collect::<Vec<_>>(), [""]);
    }
}
