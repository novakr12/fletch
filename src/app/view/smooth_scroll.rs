use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, renderer};
use iced::{Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, keyboard, window};
use std::time::{Duration, Instant};

const PIXELS_PER_LINE: f32 = 60.0;
const SHORTEST_MS: f32 = 100.0;
const LONGEST_MS: f32 = 200.0;
const RAMP_START_PX: f32 = 120.0;
const RAMP_END_PX: f32 = 480.0;
const MOST_CATCH_UP: Duration = Duration::from_millis(17);

// Shorter jumps glide slightly slower while bigger multi-notch scrolls speed up.
fn duration_ms(distance: f32) -> f32 {
    let share = ((distance.abs() - RAMP_START_PX) / (RAMP_END_PX - RAMP_START_PX)).clamp(0.0, 1.0);
    LONGEST_MS - share * (LONGEST_MS - SHORTEST_MS)
}

#[derive(Debug, Default)]
struct Glide {
    start: Option<Instant>,
    last: Option<Instant>,
    duration_ms: f32,
    total: f32,
    lead: f32,
    done: f32,
    aim: Point,
}

impl Glide {
    fn active(&self) -> bool {
        self.start.is_some()
    }

    fn stop(&mut self) {
        *self = Self::default();
    }

    fn progress(&self, now: Instant) -> f32 {
        let Some(start) = self.start else {
            return 1.0;
        };
        let ms = now.saturating_duration_since(start).as_secs_f32() * 1000.0;
        (ms / self.duration_ms).clamp(0.0, 1.0)
    }

    // Cubic Hermite curve carrying over the current velocity (lead) so rapid notches blend smoothly.
    fn travelled(&self, u: f32) -> f32 {
        let ease = u * u * (3.0 - 2.0 * u);
        let launch = u * (1.0 - u) * (1.0 - u);
        self.total * ease + self.lead * launch
    }

    fn speed(&self, u: f32) -> f32 {
        let ease = 6.0 * u * (1.0 - u);
        let launch = (1.0 - u) * (1.0 - 3.0 * u);
        (self.total * ease + self.lead * launch) / self.duration_ms
    }

    fn add(&mut self, delta: f32, aim: Point, now: Instant) {
        let (from, left, speed) = match self.last {
            Some(last) => (
                last.max(now - MOST_CATCH_UP),
                self.total - self.done,
                self.speed(self.progress(last)),
            ),
            None => (now, 0.0, 0.0),
        };
        let (left, speed) = if left * delta < 0.0 {
            (0.0, 0.0)
        } else {
            (left, speed)
        };
        let total = left + delta;
        let duration_ms = duration_ms(total);
        let lead = if speed * total > 0.0 {
            let most = 3.0 * total.abs();
            (speed * duration_ms).clamp(-most, most)
        } else {
            0.0
        };
        *self = Self {
            start: Some(from),
            last: Some(from),
            duration_ms,
            total,
            lead,
            done: 0.0,
            aim,
        };
    }

    fn tick(&mut self, now: Instant) -> f32 {
        if !self.active() {
            return 0.0;
        }
        self.last = self.last.max(Some(now));
        let u = self.progress(now);
        let at = if u >= 1.0 {
            self.total
        } else {
            self.travelled(u)
        };
        let moved = at - self.done;
        self.done = at;
        if u >= 1.0 {
            self.stop();
        }
        moved
    }
}

struct SmoothScroll<'a, Message> {
    content: Element<'a, Message>,
}

pub(super) fn smooth_scroll<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(SmoothScroll {
        content: content.into(),
    })
}

impl<Message> Widget<Message, Theme, Renderer> for SmoothScroll<'_, Message> {
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let glide = tree.state.downcast_mut::<Glide>();
        match event {
            Event::Keyboard(keyboard::Event::KeyPressed { .. })
            | Event::Mouse(mouse::Event::ButtonPressed(_)) => glide.stop(),
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => match *delta {
                mouse::ScrollDelta::Lines { y, .. } if y != 0.0 && y.fract() == 0.0 => {
                    if let Some(aim) = cursor.position_over(layout.bounds()) {
                        glide.add(y * PIXELS_PER_LINE, aim, Instant::now());
                        shell.capture_event();
                        shell.request_redraw();
                        return;
                    }
                }
                mouse::ScrollDelta::Pixels { .. } => glide.stop(),
                mouse::ScrollDelta::Lines { .. } => {}
            },
            _ => {}
        }

        let content = self.content.as_widget_mut();
        let child = &mut tree.children[0];
        content.update(
            child, event, layout, cursor, renderer, clipboard, shell, viewport,
        );

        if let Event::Window(window::Event::RedrawRequested(now)) = event
            && glide.active()
        {
            let aim = mouse::Cursor::Available(glide.aim);
            let wheel = Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Pixels {
                    x: 0.0,
                    y: glide.tick(*now),
                },
            });
            let mut messages = Vec::new();
            let mut inner = Shell::new(&mut messages);
            content.update(
                child, &wheel, layout, aim, renderer, clipboard, &mut inner, viewport,
            );
            shell.request_redraw_at(inner.redraw_request());
            if inner.is_layout_invalid() {
                shell.invalidate_layout();
            }
            if inner.are_widgets_invalid() {
                shell.invalidate_widgets();
            }
            for message in messages {
                shell.publish(message);
            }
            if glide.active() {
                shell.request_redraw();
            }
        }
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Glide>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Glide::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(glide: &mut Glide, from: Instant, frames: u32, frame: Duration) -> Vec<f32> {
        let mut steps = Vec::new();
        for i in 1..=frames {
            if !glide.active() {
                break;
            }
            steps.push(glide.tick(from + frame * i));
        }
        steps
    }

    #[test]
    fn a_notch_is_spread_over_frames_and_lands_exactly_at_any_frame_rate() {
        for frame_ms in [4, 8, 16, 33, 70] {
            let mut glide = Glide::default();
            let start = Instant::now();
            glide.add(-PIXELS_PER_LINE, Point::ORIGIN, start);
            let steps = run(&mut glide, start, 200, Duration::from_millis(frame_ms));
            assert!(!glide.active());
            assert!(steps.len() > 2, "{frame_ms} ms frames");
            assert!(steps.iter().all(|step| *step <= 0.0));
            assert!((steps.iter().sum::<f32>() + PIXELS_PER_LINE).abs() < 0.01);
        }
    }

    #[test]
    fn more_notches_keep_the_speed_and_lose_no_distance() {
        let mut glide = Glide::default();
        let start = Instant::now();
        let frame = Duration::from_millis(16);
        glide.add(60.0, Point::ORIGIN, start);
        let mut steps = run(&mut glide, start, 4, frame);
        let resumed = start + frame * 4;
        glide.add(60.0, Point::ORIGIN, resumed + Duration::from_millis(13));
        steps.extend(run(&mut glide, resumed, 60, frame));
        assert!((steps.iter().sum::<f32>() - 120.0).abs() < 0.01);
        assert!(steps[4] >= steps[3] * 0.8);
    }

    #[test]
    fn a_notch_back_drops_what_was_left() {
        let mut glide = Glide::default();
        let start = Instant::now();
        let frame = Duration::from_millis(16);
        glide.add(480.0, Point::ORIGIN, start);
        run(&mut glide, start, 2, frame);
        let turned = start + frame * 2;
        glide.add(-60.0, Point::ORIGIN, turned);
        let steps = run(&mut glide, turned, 60, frame);
        assert!((steps.iter().sum::<f32>() + 60.0).abs() < 0.01);
        assert!(steps.iter().all(|step| *step <= 0.0));
    }
}
