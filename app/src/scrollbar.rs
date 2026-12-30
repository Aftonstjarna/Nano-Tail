//! Interactive vertical scrollbar supporting `ScrollHandle`, `UniformListScrollHandle`, and `ListState`.

use crate::u;
use gpui::{
    Bounds, Corners, DispatchPhase, HitboxBehavior, Hsla, IntoElement, ListState, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollHandle, Styled, TouchDragEvent,
    TouchPhase, UniformListScrollHandle, canvas, fill, point, px, rgb, size,
};
use std::cell::Cell;

pub const STRIP_W: f32 = 14.;
const THUMB_W: f32 = 6.;
const THUMB_RIGHT_INSET: f32 = 4.;
const TRACK_PAD_Y: f32 = 6.;
const MIN_THUMB_H: f32 = 32.;

thread_local! {
    static ACTIVE_DRAG: Cell<Option<(&'static str, f32)>> = const { Cell::new(None) };
}

#[derive(Clone)]
pub enum ScrollTarget {
    Handle(ScrollHandle),
    Uniform(UniformListScrollHandle),
    List(ListState),
}

impl ScrollTarget {
    fn metrics(&self) -> (Bounds<Pixels>, Pixels, Pixels) {
        match self {
            Self::Handle(h) => (
                h.bounds(),
                (-h.offset().y).max(px(0.)),
                h.max_offset().y.max(px(0.)),
            ),
            Self::Uniform(u_handle) => {
                let h = u_handle.0.borrow().base_handle.clone();
                (
                    h.bounds(),
                    (-h.offset().y).max(px(0.)),
                    h.max_offset().y.max(px(0.)),
                )
            }
            Self::List(l) => (
                l.viewport_bounds(),
                (-l.scroll_px_offset_for_scrollbar().y).max(px(0.)),
                l.max_offset_for_scrollbar().y.max(px(0.)),
            ),
        }
    }

    fn set_fraction(&self, frac: f32) {
        let frac = frac.clamp(0., 1.);
        let (_, _, max_y) = self.metrics();
        match self {
            Self::Handle(h) => {
                let cur = h.offset();
                h.set_offset(point(cur.x, -max_y * frac));
            }
            Self::Uniform(u_handle) => {
                let h = u_handle.0.borrow().base_handle.clone();
                let cur = h.offset();
                h.set_offset(point(cur.x, -max_y * frac));
            }
            Self::List(l) => l.set_offset_from_scrollbar(point(px(0.), -max_y * frac)),
        }
    }

    fn drag_started(&self) {
        if let Self::List(l) = self {
            l.scrollbar_drag_started();
        }
    }

    fn drag_ended(&self) {
        if let Self::List(l) = self {
            l.scrollbar_drag_ended();
        }
    }
}

/// Computes `(track_top, track_h, thumb_top, thumb_h)` in logical pixels, or `None` when the view does not scroll.
pub fn thumb_geometry(
    view_top: f32,
    view_h: f32,
    top_inset: f32,
    scroll_y: f32,
    max_y: f32,
    pad_y: f32,
    min_thumb_h: f32,
) -> Option<(f32, f32, f32, f32)> {
    if max_y <= 0.5 || view_h <= 0. {
        return None;
    }
    let inset = top_inset.max(0.);
    let track_top = view_top + inset + pad_y;
    let track_h = view_h - inset - 2. * pad_y;
    if track_h <= 4. {
        return None;
    }
    let content_visible = (view_h - inset).max(1.);
    let frac_visible = (content_visible / (content_visible + max_y)).clamp(0., 1.);
    let thumb_h = (track_h * frac_visible).max(min_thumb_h).min(track_h);
    let frac = (scroll_y / max_y).clamp(0., 1.);
    let thumb_top = track_top + (track_h - thumb_h) * frac;
    Some((track_top, track_h, thumb_top, thumb_h))
}

/// Maps a pointer drag coordinate to a `0..=1` scroll fraction given the grab offset inside the thumb.
pub fn drag_fraction(
    pointer_y: f32,
    grab_offset: f32,
    track_top: f32,
    track_h: f32,
    thumb_h: f32,
) -> f32 {
    let travel = track_h - thumb_h;
    if travel <= 0.5 {
        return 0.;
    }
    ((pointer_y - grab_offset - track_top) / travel).clamp(0., 1.)
}

/// Renders an interactive vertical scrollbar overlay along the right edge of its container.
pub fn vertical(id: &'static str, target: ScrollTarget, top_inset: Pixels) -> impl IntoElement {
    let thumb_w = u(THUMB_W);
    let right_inset = u(THUMB_RIGHT_INSET);
    let pad_y = f32::from(u(TRACK_PAD_Y));
    let min_thumb_h = f32::from(u(MIN_THUMB_H));
    let idle: Hsla = rgb(crate::theme().on_surface_faint).into();
    let active: Hsla = rgb(crate::theme().primary).into();

    let t_prepaint = target.clone();
    canvas(
        move |bounds, window, _| {
            let (_, _, max_y) = t_prepaint.metrics();
            (max_y > px(0.5))
                .then(|| window.insert_hitbox(bounds, HitboxBehavior::BlockMouseExceptScroll))
        },
        move |bounds, hitbox, window, _| {
            let Some(hitbox) = hitbox else {
                if ACTIVE_DRAG.with(|a| a.get().is_some_and(|(cur, _)| cur == id)) {
                    ACTIVE_DRAG.with(|a| a.set(None));
                    target.drag_ended();
                }
                return;
            };
            let (_, scroll_y, max_y) = target.metrics();
            let Some((track_top, track_h, thumb_top, thumb_h)) = thumb_geometry(
                f32::from(bounds.origin.y),
                f32::from(bounds.size.height),
                f32::from(top_inset),
                f32::from(scroll_y),
                f32::from(max_y),
                pad_y,
                min_thumb_h,
            ) else {
                if ACTIVE_DRAG.with(|a| a.get().is_some_and(|(cur, _)| cur == id)) {
                    ACTIVE_DRAG.with(|a| a.set(None));
                    target.drag_ended();
                }
                return;
            };

            let dragging = ACTIVE_DRAG.with(|a| a.get().is_some_and(|(cur, _)| cur == id));
            let hovered = hitbox.is_hovered(window);
            let color = if dragging || hovered {
                active.opacity(0.9)
            } else {
                idle.opacity(0.68)
            };
            let mut quad = fill(
                Bounds::new(
                    point(bounds.right() - right_inset - thumb_w, px(thumb_top)),
                    size(thumb_w, px(thumb_h)),
                ),
                color,
            );
            quad.corner_radii = Corners::all(thumb_w * 0.5);
            window.paint_quad(quad);

            let in_track =
                move |py: f32| py >= track_top - pad_y && py <= track_top + track_h + pad_y;

            let t_down = target.clone();
            let hb_down = hitbox.clone();
            window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                let py = f32::from(ev.position.y);
                if phase == DispatchPhase::Capture
                    && ev.button == MouseButton::Left
                    && hb_down.is_hovered(window)
                    && bounds.contains(&ev.position)
                    && in_track(py)
                {
                    cx.stop_propagation();
                    let grab = if py >= thumb_top && py <= thumb_top + thumb_h {
                        py - thumb_top
                    } else {
                        let center = thumb_h * 0.5;
                        t_down.set_fraction(drag_fraction(py, center, track_top, track_h, thumb_h));
                        center
                    };
                    ACTIVE_DRAG.with(|a| a.set(Some((id, grab))));
                    t_down.drag_started();
                    window.refresh();
                }
            });

            let t_move = target.clone();
            let hb_move = hitbox.clone();
            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                match ACTIVE_DRAG.with(|a| a.get()) {
                    Some((cur, grab)) if cur == id => {
                        if ev.pressed_button == Some(MouseButton::Left) {
                            cx.stop_propagation();
                            t_move.set_fraction(drag_fraction(
                                f32::from(ev.position.y),
                                grab,
                                track_top,
                                track_h,
                                thumb_h,
                            ));
                            window.refresh();
                        } else {
                            ACTIVE_DRAG.with(|a| a.set(None));
                            t_move.drag_ended();
                        }
                    }
                    _ if hb_move.is_hovered(window) != hovered => window.refresh(),
                    _ => {}
                }
            });

            let t_up = target.clone();
            window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture
                    && ev.button == MouseButton::Left
                    && ACTIVE_DRAG.with(|a| a.get().is_some_and(|(cur, _)| cur == id))
                {
                    ACTIVE_DRAG.with(|a| a.set(None));
                    t_up.drag_ended();
                    cx.stop_propagation();
                    window.refresh();
                }
            });

            let t_touch = target;
            let hb_touch = hitbox;
            window.on_mouse_event(move |ev: &TouchDragEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                match ev.phase {
                    TouchPhase::Started
                        if hb_touch.is_hovered_at(ev.start_position, window)
                            && in_track(f32::from(ev.start_position.y)) =>
                    {
                        window.prevent_default();
                        cx.stop_propagation();
                        let py = f32::from(ev.position.y);
                        let grab = if py >= thumb_top && py <= thumb_top + thumb_h {
                            py - thumb_top
                        } else {
                            let center = thumb_h * 0.5;
                            t_touch.set_fraction(drag_fraction(
                                py, center, track_top, track_h, thumb_h,
                            ));
                            center
                        };
                        ACTIVE_DRAG.with(|a| a.set(Some((id, grab))));
                        t_touch.drag_started();
                        window.refresh();
                    }
                    TouchPhase::Moved => {
                        if let Some((cur, grab)) = ACTIVE_DRAG.with(|a| a.get())
                            && cur == id
                        {
                            cx.stop_propagation();
                            t_touch.set_fraction(drag_fraction(
                                f32::from(ev.position.y),
                                grab,
                                track_top,
                                track_h,
                                thumb_h,
                            ));
                            window.refresh();
                        }
                    }
                    TouchPhase::Ended | TouchPhase::Cancelled => {
                        if ACTIVE_DRAG.with(|a| a.get().is_some_and(|(cur, _)| cur == id)) {
                            ACTIVE_DRAG.with(|a| a.set(None));
                            t_touch.drag_ended();
                            cx.stop_propagation();
                            window.refresh();
                        }
                    }
                    _ => {}
                }
            });
        },
    )
    .absolute()
    .top_0()
    .bottom_0()
    .right_0()
    .w(u(STRIP_W))
}

#[cfg(test)]
mod tests {
    use super::{drag_fraction, thumb_geometry};

    #[test]
    fn thumb_geometry_hides_when_content_fits_and_scales_otherwise() {
        assert_eq!(thumb_geometry(0., 600., 0., 0., 0., 6., 32.), None);
        assert_eq!(thumb_geometry(0., 600., 0., 0., 0.4, 6., 32.), None);
        // Too little room after top_inset leaves unusable track.
        assert_eq!(thumb_geometry(0., 50., 45., 0., 400., 6., 32.), None);

        // Normal scroll: 600 viewport, 600 max -> half visible -> thumb_h ~ half of track (588 * 0.5 = 294).
        let (track_top, track_h, thumb_top, thumb_h) =
            thumb_geometry(10., 600., 0., 0., 600., 6., 32.).unwrap();
        assert_eq!(track_top, 16.);
        assert_eq!(track_h, 588.);
        assert_eq!(thumb_top, 16.);
        assert!((thumb_h - 294.).abs() < 0.01);

        // Minimum thumb height enforced on very long content.
        let (_, _, thumb_top_end, thumb_h_min) =
            thumb_geometry(0., 600., 0., 50_000., 50_000., 6., 32.).unwrap();
        assert_eq!(thumb_h_min, 32.);
        assert!((thumb_top_end - (6. + (588. - 32.))).abs() < 0.01);

        // top_inset shifts track_top down and shortens track_h.
        let (t_top, t_h, th_top, _) = thumb_geometry(0., 600., 64., 0., 600., 6., 32.).unwrap();
        assert_eq!(t_top, 70.);
        assert_eq!(t_h, 524.);
        assert_eq!(th_top, 70.);
    }

    #[test]
    fn drag_fraction_clamps_across_track_bounds() {
        assert_eq!(drag_fraction(0., 16., 10., 500., 100.), 0.);
        assert_eq!(drag_fraction(26., 16., 10., 500., 100.), 0.);
        assert!((drag_fraction(226., 16., 10., 500., 100.) - 0.5).abs() < 0.001);
        assert_eq!(drag_fraction(426., 16., 10., 500., 100.), 1.);
        assert_eq!(drag_fraction(999., 16., 10., 500., 100.), 1.);
        assert_eq!(drag_fraction(100., 10., 10., 100., 100.), 0.);
    }
}
