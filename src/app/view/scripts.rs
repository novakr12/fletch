use super::rule;
use super::shortcut_field::shortcut_field;
use super::smooth_scroll;
use crate::app::model::{DraftEdit, ScriptDraft};
use crate::app::{App, Message, ScriptRunState};
use crate::theme::{self, Palette};
use fletch_core::scripts::ScriptMode;
use iced::font::{self, Font};
use iced::keyboard::{Key, key::Named};
use iced::widget::text::Wrapping;
use iced::widget::{Column, button, column, container, row, scrollable, space, text, text_input};
use iced::{Alignment, Element, Fill, Length, Padding};

pub(super) fn view_add_script_body<'a>(
    app: &'a App,
    palette: Palette,
    draft: &'a ScriptDraft,
) -> Element<'a, Message> {
    let title_input = text_input("e.g. System Update", &draft.title)
        .id(app.add_script_title_id.clone())
        .on_input(|value| Message::DraftEdited(DraftEdit::Title(value)))
        .size(13)
        .padding([8, 10])
        .style(theme::form_input(palette));
    let title_row = column![
        text("Title").size(12).color(palette.muted),
        shortcut_field(title_input, |key, modifiers| {
            app.is_shortcut(key, modifiers)
        }),
    ]
    .spacing(5);

    let cmd_row: Element<'a, Message> = if draft.is_multiline {
        let line_count = draft.command.lines().count();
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
        let cmd_input = text_input("/path/to/script.sh or topgrade", &draft.command)
            .on_input(|value| Message::DraftEdited(DraftEdit::Command(value)))
            .on_submit(Message::SaveNewScript)
            .size(13)
            .padding([8, 10])
            .style(theme::form_input(palette));
        column![
            text("Command or Script Path").size(12).color(palette.muted),
            shortcut_field(cmd_input, |key, modifiers| {
                app.is_shortcut(key, modifiers)
            }),
        ]
        .spacing(5)
        .into()
    };

    let desc_input = text_input("Short note shown under the title", &draft.description)
        .on_input(|value| Message::DraftEdited(DraftEdit::Description(value)))
        .size(13)
        .padding([8, 10])
        .style(theme::form_input(palette));
    let desc_row = column![
        text("Description (optional)").size(12).color(palette.muted),
        shortcut_field(desc_input, |key, modifiers| {
            app.is_shortcut(key, modifiers)
        }),
    ]
    .spacing(5);

    let mode_help = match draft.mode {
        ScriptMode::Interactive => {
            "Runs inside Fletch with a live PTY so you can type y/n replies or sudo passwords."
        }
        ScriptMode::Silent => "Runs quietly in the background and shows a toast when finished.",
        ScriptMode::TerminalWindow => {
            "Opens your own terminal, with full colors, and keeps it open when the script ends."
        }
        _ => "Runs automatically and streams live output in the box below.",
    };

    let mode_row = column![
        row![
            text("Execution").size(12).color(palette.muted).width(78),
            button(text("Autonomous").size(12))
                .padding([5, 11])
                .style(theme::pill_button(
                    palette,
                    matches!(draft.mode, ScriptMode::Full | ScriptMode::Compact)
                ))
                .on_press(Message::DraftEdited(DraftEdit::Mode(ScriptMode::Full))),
            button(text("Interactive").size(12))
                .padding([5, 11])
                .style(theme::pill_button(
                    palette,
                    draft.mode == ScriptMode::Interactive
                ))
                .on_press(Message::DraftEdited(DraftEdit::Mode(
                    ScriptMode::Interactive
                ))),
            button(text("Silent").size(12))
                .padding([5, 11])
                .style(theme::pill_button(
                    palette,
                    draft.mode == ScriptMode::Silent
                ))
                .on_press(Message::DraftEdited(DraftEdit::Mode(ScriptMode::Silent))),
            button(text("Terminal window").size(12))
                .padding([5, 11])
                .style(theme::pill_button(
                    palette,
                    draft.mode == ScriptMode::TerminalWindow
                ))
                .on_press(Message::DraftEdited(DraftEdit::Mode(
                    ScriptMode::TerminalWindow
                ))),
            space().width(Fill),
            button(
                text(if draft.needs_arg {
                    "Takes arg: Yes"
                } else {
                    "Takes arg: No"
                })
                .size(12),
            )
            .padding([5, 10])
            .style(theme::pill_button(palette, draft.needs_arg))
            .on_press(Message::DraftEdited(DraftEdit::ToggleArg)),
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
            .style(theme::pill_button(palette, draft.timeout_secs == 30))
            .on_press(Message::DraftEdited(DraftEdit::Timeout(30))),
        button(text("2m").size(12))
            .padding([5, 11])
            .style(theme::pill_button(palette, draft.timeout_secs == 120))
            .on_press(Message::DraftEdited(DraftEdit::Timeout(120))),
        button(text("5m").size(12))
            .padding([5, 11])
            .style(theme::pill_button(palette, draft.timeout_secs == 300))
            .on_press(Message::DraftEdited(DraftEdit::Timeout(300))),
        button(text("10m").size(12))
            .padding([5, 11])
            .style(theme::pill_button(palette, draft.timeout_secs == 600))
            .on_press(Message::DraftEdited(DraftEdit::Timeout(600))),
        button(text("No limit").size(12))
            .padding([5, 11])
            .style(theme::pill_button(palette, draft.timeout_secs == 0))
            .on_press(Message::DraftEdited(DraftEdit::Timeout(0))),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    if ![0, 30, 120, 300, 600].contains(&draft.timeout_secs) {
        timeout_row = timeout_row.push(
            container(
                text(format!("{}s", draft.timeout_secs))
                    .size(11)
                    .color(palette.muted),
            )
            .padding([3, 8])
            .style(theme::badge_chip(palette)),
        );
    }

    let mut actions = row![
        button(
            text(if draft.editing_path.is_some() {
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

    if let Some(path) = &draft.editing_path {
        actions = actions.push(
            button(text("Open File").size(12))
                .padding([6, 12])
                .style(theme::subtle_button(palette))
                .on_press(Message::OpenScriptFile(path.clone())),
        );
    }

    actions = actions.push(
        button(text("Open Folder").size(12))
            .padding([6, 12])
            .style(theme::subtle_button(palette))
            .on_press(Message::OpenScriptsFolder),
    );

    smooth_scroll(
        scrollable(
            column![title_row, cmd_row, desc_row, mode_row]
                .push((draft.mode != ScriptMode::TerminalWindow).then_some(timeout_row))
                .push(actions)
                .spacing(12)
                .padding(20),
        )
        .height(Fill)
        .width(Fill)
        .style(theme::subtle_scrollable(palette)),
    )
}

pub(super) fn view_script_arg_body<'a>(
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

pub(super) fn view_script_run_drawer<'a>(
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

    if !run.follow_output {
        let (follow_label, follow_style) = if run.has_unseen_output {
            ("↓ New output", true)
        } else if run.running {
            ("↓ Follow", false)
        } else {
            ("↓ Bottom", false)
        };
        let follow_btn = button(text(follow_label).size(11))
            .padding([3, 9])
            .on_press(Message::FollowScriptOutput);
        let follow_btn = if follow_style {
            follow_btn.style(theme::accent_button(palette))
        } else {
            follow_btn.style(theme::subtle_button(palette))
        };
        header = header.push(follow_btn);
    }

    if run.running {
        header = header.push(
            button(text("Stop").size(11))
                .padding([3, 9])
                .style(theme::danger_button(palette))
                .on_press(Message::StopRunningScript),
        );
    }

    header = header.push(
        button(text(if run.expanded { "Shrink" } else { "Expand" }).size(11))
            .padding([3, 9])
            .style(theme::subtle_button(palette))
            .on_press(Message::ToggleScriptLogSize),
    );
    header = header.push(
        button(text("Copy").size(11))
            .padding([3, 9])
            .style(theme::subtle_button(palette))
            .on_press(Message::CopyScriptOutput),
    );
    header = header.push(
        button(text("✕").size(11))
            .padding([3, 8])
            .style(theme::subtle_button(palette))
            .on_press(Message::CloseScriptRun),
    );

    let term_empty = run.terminal.is_empty();
    let log_content: Element<'a, Message> = if !run.structured_results.is_empty() {
        let mut results_col = Column::with_capacity(run.structured_results.len()).width(Fill);
        for item in &run.structured_results {
            let info = column![
                text(&item.title).size(12.5).color(palette.text),
                (!item.subtitle.is_empty())
                    .then(|| text(&item.subtitle).size(11).color(palette.muted)),
            ]
            .spacing(2)
            .width(Fill);
            let badge = text(if item.url.is_some() { "Open" } else { "Copy" })
                .size(10.5)
                .color(palette.muted);
            results_col = results_col.push(
                button(
                    row![info, badge]
                        .spacing(8)
                        .align_y(Alignment::Center)
                        .width(Fill),
                )
                .style(theme::list_row_button(palette))
                .padding([6, 10])
                .width(Fill)
                .on_press(Message::ActivateScriptResult(item.clone())),
            );
        }
        results_col.into()
    } else if term_empty {
        let (placeholder, color) = if let Some(err) = &run.error {
            (err.as_str(), palette.danger)
        } else if run.running {
            ("Starting script…", palette.muted)
        } else {
            ("(no output)", palette.muted)
        };
        text(placeholder)
            .size(11.5)
            .font(Font::MONOSPACE)
            .color(color)
            .wrapping(Wrapping::WordOrGlyph)
            .width(Fill)
            .into()
    } else {
        let mut lines_col =
            Column::with_capacity(run.terminal.len() + usize::from(run.error.is_some()))
                .width(Fill);
        for line in run.terminal.iter_lines() {
            let line_text = if line.is_empty() { " " } else { line };
            lines_col = lines_col.push(
                text(line_text)
                    .size(11.5)
                    .font(Font::MONOSPACE)
                    .color(palette.text)
                    .wrapping(Wrapping::WordOrGlyph)
                    .width(Fill),
            );
        }
        if let Some(err) = &run.error {
            lines_col = lines_col.push(
                text(format!("[{err}]"))
                    .size(11.5)
                    .font(Font::MONOSPACE)
                    .color(palette.danger)
                    .wrapping(Wrapping::WordOrGlyph)
                    .width(Fill),
            );
        }
        lines_col.into()
    };

    let log_surface = container(
        container(log_content)
            .padding([6, 6])
            .width(Fill)
            .style(theme::log_surface(palette)),
    )
    .padding([2, 4])
    .width(Fill);

    let log_scroll = scrollable(log_surface)
        .id(app.script_log_scroll_id.clone())
        .height(Fill)
        .width(Fill)
        .on_scroll(|vp| Message::ScriptLogScrolled {
            offset_y: vp.absolute_offset().y,
            viewport_h: vp.bounds().height,
            content_h: vp.content_bounds().height,
        })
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
        let field = text_input(placeholder, &run.input)
            .id(app.script_stdin_id.clone())
            .secure(run.mask_input)
            .on_input(Message::ScriptStdinChanged)
            .on_submit(Message::ScriptStdinSubmit)
            .size(12)
            .padding([6, 9])
            .style(theme::form_input(palette))
            .width(Fill);
        let input_row = row![
            shortcut_field(field, |key, modifiers| {
                !matches!(key, Key::Named(Named::Delete)) && app.is_shortcut(key, modifiers)
            }),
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

    let height: Length = if run.expanded {
        Fill
    } else if show_input {
        220.into()
    } else {
        176.into()
    };

    container(drawer_col)
        .height(height)
        .width(Fill)
        .style(theme::preview_panel(palette))
        .into()
}
