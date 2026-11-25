use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use gpui::{Context, FollowMode, Pixels, Window, point};

use super::TranscriptView;

const FRAME_DURATION: Duration = Duration::from_micros(16_667);

#[derive(Clone, Default)]
pub(super) struct ScrollMotion(Rc<RefCell<Option<Rc<Cell<bool>>>>>);

impl ScrollMotion {
    pub(super) fn cancel(&self) {
        if let Some(active) = self.0.borrow_mut().take() {
            active.set(false);
        }
    }

    pub(super) fn reveal_item(
        &self,
        view: &mut TranscriptView,
        index: usize,
        cx: &mut Context<TranscriptView>,
    ) {
        let list = view.list.clone();
        list.set_follow_mode(FollowMode::Normal);
        let start = list.scroll_px_offset_for_scrollbar().y;
        list.scroll_to_reveal_item(index);
        let target = list.scroll_px_offset_for_scrollbar().y;
        list.set_offset_from_scrollbar(point(Pixels::ZERO, start));
        self.animate(view, start, target, Some(index), cx);
    }

    pub(super) fn follow_latest(
        &self,
        view: &mut TranscriptView,
        cx: &mut Context<TranscriptView>,
    ) {
        let list = view.list.clone();
        let start = list.scroll_px_offset_for_scrollbar().y;
        list.scroll_to_end();
        let target = list.scroll_px_offset_for_scrollbar().y;
        list.set_offset_from_scrollbar(point(Pixels::ZERO, start));
        self.animate(view, start, target, None, cx);
    }

    fn animate(
        &self,
        view: &mut TranscriptView,
        start: Pixels,
        target: Pixels,
        reveal_item: Option<usize>,
        cx: &mut Context<TranscriptView>,
    ) {
        self.cancel();
        if cx.reduce_motion() || start == target {
            if let Some(index) = reveal_item {
                view.list.scroll_to_reveal_item(index);
            } else {
                view.list
                    .set_offset_from_scrollbar(point(Pixels::ZERO, target));
                view.list.scroll_to_end();
                view.list.set_follow_mode(FollowMode::Tail);
            }
            cx.notify();
            return;
        }

        let (duration, easing) = if reveal_item.is_none() {
            crate::interaction_motion::smooth()
        } else {
            crate::interaction_motion::snappy()
        };
        let active = Rc::new(Cell::new(true));
        *self.0.borrow_mut() = Some(active.clone());
        let weak = cx.entity().downgrade();
        let frame = ScrollFrame {
            weak,
            active,
            start,
            target,
            reveal_item,
            elapsed: Duration::ZERO,
            duration,
            easing,
        };
        let window = view.window;
        if let Err(error) = window.update(cx, move |_, window, _| schedule_frame(frame, window)) {
            tracing::warn!(?error, "Could not animate transcript scroll");
            self.cancel();
            if let Some(index) = reveal_item {
                view.list.scroll_to_reveal_item(index);
            } else {
                view.list
                    .set_offset_from_scrollbar(point(Pixels::ZERO, target));
                view.list.scroll_to_end();
                view.list.set_follow_mode(FollowMode::Tail);
            }
        }
    }
}

struct ScrollFrame {
    weak: gpui::WeakEntity<TranscriptView>,
    active: Rc<Cell<bool>>,
    start: Pixels,
    target: Pixels,
    reveal_item: Option<usize>,
    elapsed: Duration,
    duration: Duration,
    easing: Rc<dyn Fn(f32) -> f32>,
}

fn schedule_frame(mut frame: ScrollFrame, window: &mut Window) {
    window.on_next_frame(move |window, cx| {
        if !frame.active.get() {
            return;
        }
        frame.elapsed = frame.elapsed.saturating_add(FRAME_DURATION);
        let progress = (frame.elapsed.as_secs_f32() / frame.duration.as_secs_f32()).clamp(0.0, 1.0);
        let eased = (frame.easing)(progress).clamp(0.0, 1.0);
        let scroll = interpolate(frame.start, frame.target, eased);
        let finished = progress >= 1.0;
        let updated = frame.weak.update(cx, |view, cx| {
            view.list
                .set_offset_from_scrollbar(point(Pixels::ZERO, scroll));
            if finished {
                if let Some(index) = frame.reveal_item {
                    view.list.scroll_to_reveal_item(index);
                } else {
                    view.list.scroll_to_end();
                    view.list.set_follow_mode(FollowMode::Tail);
                }
            }
            cx.notify();
        });
        if updated.is_err() || finished {
            frame.active.set(false);
            return;
        }
        schedule_frame(frame, window);
    });
}

fn interpolate(start: Pixels, target: Pixels, amount: f32) -> Pixels {
    Pixels::from(start.as_f32() + (target.as_f32() - start.as_f32()) * amount)
}

#[cfg(test)]
mod tests {
    use super::interpolate;
    #[test]
    fn interpolated_scroll_reaches_its_target() {
        let start = gpui::px(-40.0);
        let target = gpui::px(-240.0);
        assert_eq!(interpolate(start, target, 0.0), start);
        assert_eq!(interpolate(start, target, 1.0), target);
    }

    #[test]
    fn cancel_stops_a_scheduled_scroll_frame() {
        let motion = super::ScrollMotion::default();
        let active = std::rc::Rc::new(std::cell::Cell::new(true));
        *motion.0.borrow_mut() = Some(active.clone());

        motion.cancel();

        assert!(!active.get());
        assert!(motion.0.borrow().is_none());
    }
}
