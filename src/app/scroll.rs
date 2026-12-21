use super::{
    App, CLIP_LIST_PAD_Y, CLIP_ROW_HEIGHT, CLIP_ROW_PITCH, Message, PaletteMode, ROW_GAP,
    ROW_HEIGHT, ROW_PITCH, SEARCH_LIST_PAD_Y, SearchFilter,
};
use iced::Task;
use iced::widget::operation::{self, AbsoluteOffset};

impl App {
    pub(super) fn is_scroll_animating(&self) -> bool {
        (self.scroll_y - self.scroll_target_y).abs() > 0.25
    }

    pub(super) fn track_programmatic_scroll(&mut self, from_y: f32, to_y: f32) {
        let lo = from_y.min(to_y).max(0.0);
        let hi = from_y.max(to_y).max(0.0);
        self.programmatic_scroll = Some(match self.programmatic_scroll {
            Some((prev_lo, prev_hi)) => (prev_lo.min(lo), prev_hi.max(hi)),
            None => (lo, hi),
        });
    }

    pub(super) fn is_animating(&self) -> bool {
        self.window_id.is_some()
            && matches!(self.mode, PaletteMode::Search | PaletteMode::Clipboard)
            && ((self.selection_y - self.selection_target_y).abs() > 0.25
                || self.is_scroll_animating())
    }

    pub(super) fn reset_scroll_state(&mut self) {
        self.results_viewport_h = None;
        self.programmatic_scroll = None;
    }

    pub(super) fn sync_selection_target(&mut self, snap: bool) -> Task<Message> {
        let (list_idx, item_count, row_h, pitch, pad_y, viewport_h) = match self.mode {
            PaletteMode::Search => {
                let has_instant = self.has_instant_card();
                if has_instant && self.selected_index == 0 {
                    self.selection_target_y = 0.0;
                    self.scroll_target_y = 0.0;
                    if snap {
                        self.track_programmatic_scroll(self.scroll_y, 0.0);
                        self.selection_y = 0.0;
                        self.scroll_y = 0.0;
                        self.last_frame = None;
                        return operation::scroll_to(
                            self.results_scroll_id.clone(),
                            AbsoluteOffset {
                                x: Some(0.0),
                                y: Some(0.0),
                            },
                        );
                    } else if self.scroll_y > 0.25 {
                        self.track_programmatic_scroll(self.scroll_y, 0.0);
                    }
                    return Task::none();
                }
                let idx = self.selected_index.saturating_sub(usize::from(has_instant));
                let scripts_bar_h = if self.filter == SearchFilter::Scripts {
                    34.0
                } else {
                    0.0
                };
                let instant_h = if has_instant { 74.0 } else { 0.0 };
                let drawer_h = match &self.script_run {
                    Some(r) if r.interactive && r.running => 234.0,
                    Some(_) => 190.0,
                    None => 0.0,
                };
                let fallback_vh = (364.0_f32 - scripts_bar_h - instant_h - drawer_h).max(90.0);
                let vh = self.results_viewport_h.unwrap_or(fallback_vh);
                (
                    idx,
                    self.cached_results.len(),
                    ROW_HEIGHT,
                    ROW_PITCH,
                    SEARCH_LIST_PAD_Y,
                    vh,
                )
            }
            PaletteMode::Clipboard => {
                let vh = self.results_viewport_h.unwrap_or(356.0);
                (
                    self.selected_index,
                    self.cached_clipboard_indices.len(),
                    CLIP_ROW_HEIGHT,
                    CLIP_ROW_PITCH,
                    CLIP_LIST_PAD_Y,
                    vh,
                )
            }
            _ => return Task::none(),
        };

        self.selection_target_y = list_idx as f32 * pitch;
        self.scroll_target_y = compute_scroll_target(
            self.scroll_target_y,
            list_idx,
            item_count,
            row_h,
            pitch,
            pad_y,
            viewport_h,
        );

        if snap {
            self.track_programmatic_scroll(self.scroll_y, self.scroll_target_y);
            self.selection_y = self.selection_target_y;
            self.scroll_y = self.scroll_target_y;
            self.last_frame = None;
            operation::scroll_to(
                self.results_scroll_id.clone(),
                AbsoluteOffset {
                    x: Some(0.0),
                    y: Some(self.scroll_y),
                },
            )
        } else {
            if self.is_scroll_animating() {
                self.track_programmatic_scroll(self.scroll_y, self.scroll_target_y);
            }
            Task::none()
        }
    }
}

pub(super) fn reconcile_results_scrolled(
    scroll_y: &mut f32,
    scroll_target_y: &mut f32,
    results_viewport_h: &mut Option<f32>,
    programmatic_scroll: &mut Option<(f32, f32)>,
    offset_y: f32,
    viewport_h: f32,
) -> bool {
    let clamped = offset_y.max(0.0);
    let viewport_changed =
        viewport_h > 0.0 && results_viewport_h.is_none_or(|prev| (prev - viewport_h).abs() > 0.5);
    if viewport_h > 0.0 {
        *results_viewport_h = Some(viewport_h);
    }

    let is_echo =
        programmatic_scroll.is_some_and(|(lo, hi)| clamped >= lo - 2.0 && clamped <= hi + 2.0);
    if is_echo {
        if (*scroll_y - *scroll_target_y).abs() <= 0.25 {
            *scroll_y = clamped;
            *scroll_target_y = clamped;
            *programmatic_scroll = None;
            return false;
        }
        return viewport_changed;
    }

    *programmatic_scroll = None;
    *scroll_y = clamped;
    *scroll_target_y = clamped;
    false
}

pub(super) const LOG_UNFOLLOW_THRESHOLD: f32 = 2.0;
pub(super) const LOG_REFOLLOW_THRESHOLD: f32 = 16.0;

#[allow(clippy::too_many_arguments)]
pub(super) fn reconcile_script_log_scrolled(
    follow_output: &mut bool,
    has_unseen_output: &mut bool,
    last_offset_y: &mut f32,
    last_max_scroll: &mut f32,
    snap_pending: &mut bool,
    offset_y: f32,
    viewport_h: f32,
    content_h: f32,
) -> bool {
    let offset_y = offset_y.max(0.0);
    let max_scroll = (content_h - viewport_h).max(0.0);
    let dist_from_bottom = (max_scroll - offset_y).max(0.0);
    let prev_offset = *last_offset_y;
    let prev_max_scroll = *last_max_scroll;
    let prev_dist = (prev_max_scroll - prev_offset).max(0.0);
    *last_offset_y = offset_y;
    *last_max_scroll = max_scroll;

    if max_scroll <= 0.5 {
        *follow_output = true;
        *has_unseen_output = false;
        *snap_pending = false;
        return false;
    }

    if *snap_pending {
        if dist_from_bottom <= LOG_UNFOLLOW_THRESHOLD {
            *snap_pending = false;
            *has_unseen_output = false;
            return false;
        }
        let stayed_put =
            (offset_y - prev_offset).abs() <= 0.5 && max_scroll >= prev_max_scroll - 0.5;
        if stayed_put && prev_max_scroll > 0.0 {
            return false;
        }
        *snap_pending = false;
        *follow_output = false;
        return false;
    }

    if *follow_output {
        if dist_from_bottom > LOG_UNFOLLOW_THRESHOLD {
            let unsnapped_at_bottom = prev_dist <= LOG_UNFOLLOW_THRESHOLD
                && max_scroll > prev_max_scroll + 0.5
                && (offset_y - prev_offset).abs() <= 0.5;
            if unsnapped_at_bottom {
                *snap_pending = true;
                return true;
            }
            *follow_output = false;
        }
        return false;
    }

    let scrolled_down_to_bottom =
        offset_y > prev_offset + 0.5 && dist_from_bottom <= LOG_REFOLLOW_THRESHOLD;
    if scrolled_down_to_bottom {
        *follow_output = true;
        *has_unseen_output = false;
        *snap_pending = true;
        return true;
    }

    false
}

pub(super) fn compute_scroll_target(
    current_scroll: f32,
    list_idx: usize,
    item_count: usize,
    row_h: f32,
    pitch: f32,
    pad_y: f32,
    viewport_h: f32,
) -> f32 {
    if item_count == 0 {
        return 0.0;
    }
    let content_h = item_count as f32 * pitch - ROW_GAP + 2.0 * pad_y;
    let max_scroll = (content_h - viewport_h).max(0.0);
    let target_y = list_idx as f32 * pitch;
    let row_top = target_y;
    let row_bottom = target_y + row_h + 2.0 * pad_y;

    let mut next = current_scroll.clamp(0.0, max_scroll);
    if row_top < next {
        next = row_top;
    } else if row_bottom > next + viewport_h {
        next = (row_bottom - viewport_h).max(0.0);
    }
    next.clamp(0.0, max_scroll)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programmatic_scroll_ignores_echoes_until_settled_and_allows_manual_scroll() {
        let mut scroll_y = 0.0_f32;
        let mut scroll_target_y = 116.0_f32;
        let mut viewport_h = Some(364.0_f32);
        let mut programmatic_scroll = Some((0.0_f32, 116.0_f32));

        // Simulate intermediate on_scroll echoes emitted by operation::scroll_to.
        for echo in [11.0_f32, 25.0, 60.0] {
            let resync = reconcile_results_scrolled(
                &mut scroll_y,
                &mut scroll_target_y,
                &mut viewport_h,
                &mut programmatic_scroll,
                echo,
                364.0,
            );
            assert!(!resync);
            assert_eq!(scroll_target_y, 116.0);
            assert_eq!(scroll_y, 0.0);
            assert!(programmatic_scroll.is_some());
        }

        // Animation finishes at target; final echo settles and clears range.
        scroll_y = 116.0;
        let resync = reconcile_results_scrolled(
            &mut scroll_y,
            &mut scroll_target_y,
            &mut viewport_h,
            &mut programmatic_scroll,
            116.0,
            364.0,
        );
        assert!(!resync);
        assert_eq!(scroll_y, 116.0);
        assert_eq!(scroll_target_y, 116.0);
        assert!(programmatic_scroll.is_none());

        // Subsequent manual wheel scroll updates both scroll_y and scroll_target_y.
        let resync = reconcile_results_scrolled(
            &mut scroll_y,
            &mut scroll_target_y,
            &mut viewport_h,
            &mut programmatic_scroll,
            200.0,
            364.0,
        );
        assert!(!resync);
        assert_eq!(scroll_y, 200.0);
        assert_eq!(scroll_target_y, 200.0);
        assert!(programmatic_scroll.is_none());

        // Viewport change mid-scroll requests resync of target.
        scroll_y = 0.0;
        scroll_target_y = 116.0;
        programmatic_scroll = Some((0.0, 116.0));
        let resync = reconcile_results_scrolled(
            &mut scroll_y,
            &mut scroll_target_y,
            &mut viewport_h,
            &mut programmatic_scroll,
            20.0,
            350.0,
        );
        assert!(resync);
        assert_eq!(viewport_h, Some(350.0));
    }

    #[test]
    fn arrow_scroll_keeps_every_selected_row_inside_viewport() {
        let cases = [
            (ROW_HEIGHT, ROW_PITCH, SEARCH_LIST_PAD_Y, 364.0_f32),
            (CLIP_ROW_HEIGHT, CLIP_ROW_PITCH, CLIP_LIST_PAD_Y, 356.0_f32),
        ];
        for (row_h, pitch, pad_y, viewport_h) in cases {
            let mut scroll = 0.0;
            for idx in 0..12 {
                scroll = compute_scroll_target(scroll, idx, 12, row_h, pitch, pad_y, viewport_h);
                let top = pad_y + idx as f32 * pitch;
                let bottom = top + row_h;
                assert!(
                    top >= scroll - 0.01,
                    "idx {idx} clipped above: {top} < {scroll}"
                );
                assert!(
                    bottom <= scroll + viewport_h + 0.01,
                    "idx {idx} clipped below: {bottom} > {}",
                    scroll + viewport_h
                );
            }
            for idx in (0..12).rev() {
                scroll = compute_scroll_target(scroll, idx, 12, row_h, pitch, pad_y, viewport_h);
                let top = pad_y + idx as f32 * pitch;
                let bottom = top + row_h;
                assert!(
                    top >= scroll - 0.01,
                    "rev idx {idx} clipped above: {top} < {scroll}"
                );
                assert!(
                    bottom <= scroll + viewport_h + 0.01,
                    "rev idx {idx} clipped below: {bottom} > {}",
                    scroll + viewport_h
                );
            }
        }
    }

    #[test]
    fn script_log_pauses_on_upward_scroll_even_while_output_grows() {
        let mut follow = true;
        let mut unseen = false;
        let mut last_offset = 0.0_f32;
        let mut last_max_scroll = 0.0_f32;
        let mut snap_pending = true;

        // Initial snap settles at the bottom (max_scroll = 260).
        assert!(!reconcile_script_log_scrolled(
            &mut follow,
            &mut unseen,
            &mut last_offset,
            &mut last_max_scroll,
            &mut snap_pending,
            260.0,
            140.0,
            400.0,
        ));
        assert!(follow);
        assert!(!snap_pending);

        // User scrolls up in the same frame content grows: net offset rises from 260 -> 300,
        // but max_scroll grew 260 -> 360 (dist = 60). Must immediately pause without snapping.
        assert!(!reconcile_script_log_scrolled(
            &mut follow,
            &mut unseen,
            &mut last_offset,
            &mut last_max_scroll,
            &mut snap_pending,
            300.0,
            140.0,
            500.0,
        ));
        assert!(!follow);
        assert!(!snap_pending);

        // Further output growth while paused must never re-engage or snap.
        unseen = true;
        assert!(!reconcile_script_log_scrolled(
            &mut follow,
            &mut unseen,
            &mut last_offset,
            &mut last_max_scroll,
            &mut snap_pending,
            300.0,
            140.0,
            620.0,
        ));
        assert!(!follow);
        assert!(unseen);
        assert!(!snap_pending);
    }

    #[test]
    fn script_log_pauses_on_tiny_upward_scroll_and_relocks_when_bumped_at_bottom() {
        let mut follow = true;
        let mut unseen = false;
        let mut last_offset = 260.0_f32;
        let mut last_max_scroll = 260.0_f32;
        let mut snap_pending = false;

        // Tiny 4px upward scroll immediately pauses follow.
        assert!(!reconcile_script_log_scrolled(
            &mut follow,
            &mut unseen,
            &mut last_offset,
            &mut last_max_scroll,
            &mut snap_pending,
            256.0,
            140.0,
            400.0,
        ));
        assert!(!follow);

        // Re-follow by actively scrolling down to bottom (offset 256 -> 260, dist 0).
        assert!(reconcile_script_log_scrolled(
            &mut follow,
            &mut unseen,
            &mut last_offset,
            &mut last_max_scroll,
            &mut snap_pending,
            260.0,
            140.0,
            400.0,
        ));
        assert!(follow);
        assert!(snap_pending);

        // One-shot snap settles.
        assert!(!reconcile_script_log_scrolled(
            &mut follow,
            &mut unseen,
            &mut last_offset,
            &mut last_max_scroll,
            &mut snap_pending,
            260.0,
            140.0,
            400.0,
        ));
        assert!(follow);
        assert!(!snap_pending);

        // User bumped bottom edge (offset stayed at 260) and content grew (max_scroll 260 -> 320):
        // re-locks Relative(1.0) so following continues.
        assert!(reconcile_script_log_scrolled(
            &mut follow,
            &mut unseen,
            &mut last_offset,
            &mut last_max_scroll,
            &mut snap_pending,
            260.0,
            140.0,
            460.0,
        ));
        assert!(follow);
        assert!(snap_pending);

        // Pre-snap echo while stayed put waits for the snap.
        assert!(!reconcile_script_log_scrolled(
            &mut follow,
            &mut unseen,
            &mut last_offset,
            &mut last_max_scroll,
            &mut snap_pending,
            260.0,
            140.0,
            480.0,
        ));
        assert!(follow);
        assert!(snap_pending);

        // User scrolls away before snap completes — cancels snap and pauses follow.
        assert!(!reconcile_script_log_scrolled(
            &mut follow,
            &mut unseen,
            &mut last_offset,
            &mut last_max_scroll,
            &mut snap_pending,
            200.0,
            140.0,
            480.0,
        ));
        assert!(!follow);
        assert!(!snap_pending);
    }

    #[test]
    fn script_log_does_not_refollow_without_downward_scroll() {
        let mut follow = false;
        let mut unseen = true;
        let mut last_offset = 380.0_f32;
        let mut last_max_scroll = 380.0_f32;
        let mut snap_pending = false;

        // Stagnant echo at exact bottom without downward motion does NOT falsely re-engage.
        assert!(!reconcile_script_log_scrolled(
            &mut follow,
            &mut unseen,
            &mut last_offset,
            &mut last_max_scroll,
            &mut snap_pending,
            380.0,
            140.0,
            520.0,
        ));
        assert!(!follow);
        assert!(unseen);
        assert!(!snap_pending);

        // Active downward scroll back within 16px of bottom re-engages and requests snap.
        last_offset = 350.0;
        assert!(reconcile_script_log_scrolled(
            &mut follow,
            &mut unseen,
            &mut last_offset,
            &mut last_max_scroll,
            &mut snap_pending,
            370.0,
            140.0,
            520.0,
        ));
        assert!(follow);
        assert!(!unseen);
        assert!(snap_pending);
    }
}
