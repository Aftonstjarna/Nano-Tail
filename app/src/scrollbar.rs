//! The thin draggable bar down the right of anything that scrolls.

use std::cell::Cell;

use crate::theme::rgb;
use gpui::{
    Bounds, Corners, DispatchPhase, HitboxBehavior, Hsla, IntoElement, ListState, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, ScrollHandle, Styled, UniformListScrollHandle, canvas, fill, point, px, size,
};

use crate::{FAINT, u};

/// Anything that scrolls up and down and can say how far
pub(crate) trait Scrolls: Clone + 'static {
    /// The box on screen that scrolls
    fn view(&self) -> Bounds<Pixels>;
    /// The furthest it can go
    fn max(&self) -> Pixels;
    /// How far down it is now
    fn at(&self) -> Pixels;
    fn go(&self, y: Pixels);
    fn held(&self, _on: bool) {}
}

impl Scrolls for ScrollHandle {
    fn view(&self) -> Bounds<Pixels> {
        self.bounds()
    }
    fn max(&self) -> Pixels {
        self.max_offset().y
    }
    fn at(&self) -> Pixels {
        -self.offset().y
    }
    fn go(&self, y: Pixels) {
        self.set_offset(point(self.offset().x, -y));
    }
}

impl Scrolls for UniformListScrollHandle {
    fn view(&self) -> Bounds<Pixels> {
        self.0.borrow().base_handle.view()
    }
    fn max(&self) -> Pixels {
        self.0.borrow().base_handle.max()
    }
    fn at(&self) -> Pixels {
        self.0.borrow().base_handle.at()
    }
    fn go(&self, y: Pixels) {
        self.0.borrow().base_handle.go(y);
    }
}

impl Scrolls for ListState {
    fn view(&self) -> Bounds<Pixels> {
        self.viewport_bounds()
    }
    fn max(&self) -> Pixels {
        self.max_offset_for_scrollbar().y
    }
    fn at(&self) -> Pixels {
        -self.scroll_px_offset_for_scrollbar().y
    }
    fn go(&self, y: Pixels) {
        self.set_offset_from_scrollbar(point(px(0.), -y));
    }
    // Holds the list's height still, so rows measured mid-drag don't move the thumb
    fn held(&self, on: bool) {
        if on { self.scrollbar_drag_started() } else { self.scrollbar_drag_ended() }
    }
}

thread_local! {
    /// The view whose thumb is being dragged, and where on the thumb the pointer holds it
    static DRAG: Cell<Option<(Bounds<Pixels>, Pixels)>> = const { Cell::new(None) };
}

/// The thumb's length and how far down its track it sits
fn thumb(track: Pixels, view: Pixels, max: Pixels, at: Pixels, least: Pixels) -> (Pixels, Pixels) {
    let len = (track * (view / (view + max))).max(least).min(track);
    (len, (track - len) * (at / max).clamp(0., 1.))
}

/// Goes after the thing it scrolls, and shows only when there is more to see
pub(crate) fn scrollbar(scroll: impl Scrolls) -> impl IntoElement {
    canvas(
        move |_, window, _| {
            let (view, max) = (scroll.view(), scroll.max());
            (max > px(0.)).then(|| {
                let strip = Bounds::new(point(view.right() - u(12.), view.top()), size(u(12.), view.size.height));
                (window.insert_hitbox(strip, HitboxBehavior::BlockMouseExceptScroll), view, max, scroll)
            })
        },
        |_, shown, window, _| {
            let Some((hit, view, max, scroll)) = shown else { return };
            let inset = u(4.);
            let track = view.size.height - inset * 2.;
            let (len, down) = thumb(track, view.size.height, max, scroll.at(), u(32.));
            let top = view.top() + inset + down;
            let hot = DRAG.get().is_some_and(|(v, _)| v == view) || hit.is_hovered(window);
            let width = u(if hot { 8. } else { 5. });
            let colour: Hsla = rgb(FAINT).into();
            let mut bar = fill(Bounds::new(point(view.right() - width - u(2.), top), size(width, len)), colour.opacity(if hot { 0.8 } else { 0.45 }));
            bar.corner_radii = Corners::all(width / 2.);
            window.paint_quad(bar);

            // Keeps the held spot of the thumb under the pointer
            let follow = {
                let scroll = scroll.clone();
                move |y: Pixels, grab: Pixels| scroll.go(max * ((y - grab - view.top() - inset) / (track - len).max(px(1.))).clamp(0., 1.))
            };
            window.on_mouse_event({
                let (hit, scroll, follow) = (hit.clone(), scroll.clone(), follow.clone());
                move |e: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && e.button == MouseButton::Left && hit.is_hovered(window) {
                        // A click beside the thumb jumps its middle there
                        let grab = if e.position.y >= top && e.position.y <= top + len { e.position.y - top } else { len / 2. };
                        DRAG.set(Some((view, grab)));
                        scroll.held(true);
                        follow(e.position.y, grab);
                        cx.stop_propagation();
                        window.refresh();
                    }
                }
            });
            window.on_mouse_event({
                let scroll = scroll.clone();
                move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    match DRAG.get() {
                        Some((v, grab)) if v == view => {
                            if e.pressed_button == Some(MouseButton::Left) {
                                follow(e.position.y, grab);
                                cx.stop_propagation();
                            } else {
                                DRAG.set(None);
                                scroll.held(false);
                            }
                            window.refresh();
                        }
                        // Repaint as the pointer comes and goes, to widen the thumb
                        _ if hit.is_hovered(window) != hot => window.refresh(),
                        _ => {}
                    }
                }
            });
            window.on_mouse_event(move |e: &MouseUpEvent, phase, window, _| {
                if phase == DispatchPhase::Capture && e.button == MouseButton::Left && DRAG.get().is_some_and(|(v, _)| v == view) {
                    DRAG.set(None);
                    scroll.held(false);
                    window.refresh();
                }
            });
        },
    )
    // No size, so it never adds to what the parent has to scroll
    .absolute()
    .top_0()
    .left_0()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumb_stays_on_its_track() {
        let (track, view, max) = (px(392.), px(400.), px(1600.));
        assert_eq!(thumb(track, view, max, px(0.), px(32.)).1, px(0.));
        let (len, down) = thumb(track, view, max, max, px(32.));
        assert_eq!(len + down, track);
        // A view shorter than the smallest thumb fills the track and no more
        assert_eq!(thumb(px(20.), px(28.), max, max, px(32.)), (px(20.), px(0.)));
    }
}
