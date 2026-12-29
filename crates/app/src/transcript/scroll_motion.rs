use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use gpui::{Context, FollowMode, ListOffset, Pixels, Window, point};

use super::{TranscriptMessageKey, TranscriptView};

const FRAME_DURATION: Duration = Duration::from_micros(16_667);

#[derive(Clone, Default)]
pub(super) struct ScrollMotion(Rc<RefCell<Option<Rc<Cell<bool>>>>>);

impl ScrollMotion {
    pub(super) fn cancel(&self) {
        if let Some(active) = self.0.borrow_mut().take() {
            active.set(false);
        }
    }

    pub(super) fn is_active(&self) -> bool {
        self.0.borrow().as_ref().is_some_and(|active| active.get())
    }

    pub(super) fn reveal_item(
        &self,
        view: &mut TranscriptView,
        index: usize,
        cx: &mut Context<TranscriptView>,
    ) {
        let list = view.list.clone();
        list.set_follow_mode(FollowMode::Normal);
        // Older rows can arrive above while the glide is under way, so the row is followed by key.
        let Some(key) = view.rows.get(index).map(|row| row.key()) else {
            return;
        };
        if list.bounds_for_item(index).is_some() {
            self.glide_to(view, index, cx);
        } else if cx.reduce_motion() {
            // A logical anchor makes the next layout measure and display the row.
            list.scroll_to(ListOffset {
                item_ix: index,
                offset_in_item: Pixels::ZERO,
            });
            finish_scroll(view, Some(key), cx);
        } else {
            // A row above the viewport, or not yet shown, has no position to glide to until the
            // rows up to it are measured in the next layout. The list keeps measuring every
            // loaded row from then on.
            let _measuring = list.measure_all();
            self.cancel();
            let active = Rc::new(Cell::new(true));
            *self.0.borrow_mut() = Some(active.clone());
            let motion = self.clone();
            let failed = self.clone();
            let weak = cx.entity().downgrade();
            let window = view.window;
            cx.defer(move |cx| {
                // One frame lays the rows out; the glide starts on the next.
                if let Err(error) = window.update(cx, |_, window, _| {
                    window.refresh();
                    window.on_next_frame(move |window, _| {
                        window.on_next_frame(move |_, cx| {
                            if active.get() {
                                // The view may already be closed.
                                weak.update(cx, |view, cx| match row_of(view, key) {
                                    Some(index) => motion.glide_to(view, index, cx),
                                    None => motion.cancel(),
                                })
                                .ok();
                            }
                        });
                    });
                }) {
                    tracing::warn!(?error, "Could not animate transcript scroll");
                    failed.cancel();
                }
            });
            cx.notify();
        }
    }

    fn glide_to(&self, view: &mut TranscriptView, index: usize, cx: &mut Context<TranscriptView>) {
        let list = view.list.clone();
        let start = list.scroll_px_offset_for_scrollbar().y;
        list.scroll_to_reveal_item(index);
        let target = list.scroll_px_offset_for_scrollbar().y;
        list.set_offset_from_scrollbar(point(Pixels::ZERO, start));
        let key = view.rows.get(index).map(|row| row.key());
        self.animate(view, start, target, key, cx);
    }

    /// Puts a row on screen so the text in it can scroll to its own line. A row that already
    /// shows stays put: revealing the row would jump a tall one back to its first line.
    pub(super) fn show_item(
        &self,
        view: &mut TranscriptView,
        index: usize,
        cx: &mut Context<TranscriptView>,
    ) {
        self.cancel();
        let list = view.list.clone();
        list.set_follow_mode(FollowMode::Normal);
        let viewport = list.viewport_bounds();
        let shows = list
            .bounds_for_item(index)
            .is_some_and(|row| row.bottom() > viewport.top() && row.top() < viewport.bottom());
        if !shows {
            list.scroll_to(ListOffset {
                item_ix: index,
                offset_in_item: Pixels::ZERO,
            });
            if view.error.is_none() {
                view.settle_working_set(None, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn follow_latest(
        &self,
        view: &mut TranscriptView,
        cx: &mut Context<TranscriptView>,
    ) {
        let list = view.list.clone();
        let start = list.scroll_px_offset_for_scrollbar().y;
        let target = -list.max_offset_for_scrollbar().y;
        list.set_follow_mode(FollowMode::Normal);
        self.animate(view, start, target, None, cx);
    }

    fn animate(
        &self,
        view: &mut TranscriptView,
        start: Pixels,
        target: Pixels,
        reveal_item: Option<TranscriptMessageKey>,
        cx: &mut Context<TranscriptView>,
    ) {
        self.cancel();
        if cx.reduce_motion() || start == target {
            finish_scroll(view, reveal_item, cx);
            return;
        }

        let (duration, easing) = crate::interaction_motion::smooth();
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
        cx.defer(move |cx| {
            if !frame.active.get() {
                return;
            }
            let weak = frame.weak.clone();
            if let Err(error) = window.update(cx, move |_, window, _| schedule_frame(frame, window))
            {
                tracing::warn!(?error, "Could not animate transcript scroll");
                weak.update(cx, |view, cx| finish_scroll(view, reveal_item, cx))
                    .ok();
            }
        });
    }
}

fn row_of(view: &TranscriptView, key: TranscriptMessageKey) -> Option<usize> {
    view.rows.iter().position(|row| row.key() == key)
}

/// Lands the scroll, then lets the view drop or load runs for where it landed.
fn finish_scroll(
    view: &mut TranscriptView,
    reveal_item: Option<TranscriptMessageKey>,
    cx: &mut Context<TranscriptView>,
) {
    if let Some(key) = reveal_item {
        if let Some(index) = row_of(view, key) {
            view.list.scroll_to_reveal_item(index);
        }
    } else {
        view.list.scroll_to_end();
        view.list.set_follow_mode(FollowMode::Tail);
        if let Some(latest) = view.loaded_runs.first() {
            view.advance_tail(latest.metadata.run, cx);
        }
    }
    if view.error.is_none() {
        view.settle_working_set(None, cx);
    }
    cx.notify();
}

struct ScrollFrame {
    weak: gpui::WeakEntity<TranscriptView>,
    active: Rc<Cell<bool>>,
    start: Pixels,
    target: Pixels,
    reveal_item: Option<TranscriptMessageKey>,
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
        let finished = progress >= 1.0;
        let updated = frame.weak.update(cx, |view, cx| {
            let target = if frame.reveal_item.is_none() {
                -view.list.max_offset_for_scrollbar().y
            } else {
                frame.target
            };
            let scroll = interpolate(frame.start, target, eased);
            view.list
                .set_offset_from_scrollbar(point(Pixels::ZERO, scroll));
            if finished {
                frame.active.set(false);
                finish_scroll(view, frame.reveal_item, cx);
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
