//! Horizontal slider control supporting mouse and touchscreen drag.

use gpui::{
    App, Bounds, DispatchPhase, HitboxBehavior, InteractiveElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, StatefulInteractiveElement, Styled,
    TouchDragEvent, TouchPhase, Window, canvas, div, prelude::FluentBuilder, relative, rgb,
};
use std::cell::Cell;
use std::rc::Rc;

const KNOB_SIZE: f32 = 14.;
const KNOB_RADIUS: f32 = KNOB_SIZE * 0.5;

fn track_bounds(bounds: Bounds<Pixels>, inset: Pixels) -> Bounds<Pixels> {
    let avail = (f32::from(bounds.size.width) - 2. * f32::from(inset)).max(1.);
    let clamped_inset = ((f32::from(bounds.size.width) - avail) * 0.5).max(0.);
    Bounds::new(
        gpui::point(bounds.origin.x + gpui::px(clamped_inset), bounds.origin.y),
        gpui::size(gpui::px(avail), bounds.size.height),
    )
}

/// Maps an x pointer coordinate inside `bounds` to an integer in `min..=max`.
pub fn slider_value(x: Pixels, bounds: Bounds<Pixels>, min: i32, max: i32, snap_zero: bool) -> i32 {
    let w = f32::from(bounds.size.width).max(1.);
    let t = (f32::from(x - bounds.origin.x) / w).clamp(0., 1.);
    let v = (min as f32 + t * (max - min) as f32).round() as i32;
    if snap_zero && min <= 0 && max >= 0 && v.abs() <= 2 {
        0
    } else {
        v.clamp(min, max)
    }
}

/// Interactive slider bar with live drag updates and optional release commit callback.
#[allow(clippy::too_many_arguments)]
pub fn slider(
    id: &'static str,
    label: &'static str,
    value: i32,
    min: i32,
    max: i32,
    snap_zero: bool,
    accent: u32,
    display: String,
    active: Rc<Cell<Option<&'static str>>>,
    on_change: Rc<dyn Fn(i32, &mut Window, &mut App)>,
    on_commit: Option<Rc<dyn Fn(&mut Window, &mut App)>>,
) -> gpui::Div {
    let span = (max - min).max(1) as f32;
    let frac = ((value - min) as f32 / span).clamp(0., 1.);
    let zero_frac = if min < 0 && max > 0 {
        (-min as f32 / span).clamp(0., 1.)
    } else {
        0.
    };
    let fill_left = frac.min(zero_frac);
    let fill_width = (frac - zero_frac).abs();
    let knob_r = crate::u(KNOB_RADIUS);

    let hit = canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            let track = track_bounds(bounds, knob_r);
            let act = active.clone();
            let ch = on_change.clone();
            let hb_down = hitbox.clone();
            window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture
                    && ev.button == MouseButton::Left
                    && hb_down.is_hovered_at(ev.position, window)
                {
                    cx.stop_propagation();
                    act.set(Some(id));
                    ch(
                        slider_value(ev.position.x, track, min, max, snap_zero),
                        window,
                        cx,
                    );
                }
            });
            let act = active.clone();
            let ch = on_change.clone();
            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && act.get() == Some(id) {
                    if ev.pressed_button == Some(MouseButton::Left) {
                        ch(
                            slider_value(ev.position.x, track, min, max, snap_zero),
                            window,
                            cx,
                        );
                    } else {
                        act.set(None);
                    }
                }
            });
            let act = active.clone();
            let commit_up = on_commit.clone();
            window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture
                    && ev.button == MouseButton::Left
                    && act.get() == Some(id)
                {
                    act.set(None);
                    cx.stop_propagation();
                    if let Some(cb) = &commit_up {
                        cb(window, cx);
                    }
                }
            });
            let act = active;
            let ch = on_change;
            let commit_touch = on_commit;
            let hb_touch = hitbox;
            window.on_mouse_event(move |ev: &TouchDragEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    match ev.phase {
                        TouchPhase::Started
                            if hb_touch.is_hovered_at(ev.start_position, window) =>
                        {
                            window.prevent_default();
                            cx.stop_propagation();
                            act.set(Some(id));
                            ch(
                                slider_value(ev.position.x, track, min, max, snap_zero),
                                window,
                                cx,
                            );
                        }
                        TouchPhase::Moved if act.get() == Some(id) => {
                            cx.stop_propagation();
                            ch(
                                slider_value(ev.position.x, track, min, max, snap_zero),
                                window,
                                cx,
                            );
                        }
                        TouchPhase::Ended | TouchPhase::Cancelled if act.get() == Some(id) => {
                            act.set(None);
                            cx.stop_propagation();
                            if let Some(cb) = &commit_touch {
                                cb(window, cx);
                            }
                        }
                        _ => {}
                    }
                }
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full();

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(crate::u(2.))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(crate::u(13.))
                        .text_color(rgb(crate::theme().on_surface_variant))
                        .child(label),
                )
                .child(
                    div()
                        .font_family(crate::fonts::mono())
                        .text_size(crate::u(12.))
                        .text_color(rgb(crate::theme().on_surface))
                        .child(display),
                ),
        )
        .child(
            div()
                .id(id)
                .relative()
                .w_full()
                .h(crate::u(28.))
                .px(knob_r)
                .cursor_pointer()
                .flex()
                .items_center()
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .relative()
                        .w_full()
                        .h_full()
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .w_full()
                                .h(crate::u(4.))
                                .rounded_full()
                                .bg(rgb(crate::theme().outline_variant)),
                        )
                        .when(fill_width > 0., |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .left(relative(fill_left))
                                    .w(relative(fill_width))
                                    .h(crate::u(4.))
                                    .rounded_full()
                                    .bg(rgb(accent)),
                            )
                        })
                        .child(
                            div()
                                .absolute()
                                .left(relative(frac))
                                .ml(crate::u(-KNOB_RADIUS))
                                .size(crate::u(KNOB_SIZE))
                                .rounded_full()
                                .bg(rgb(accent))
                                .border_2()
                                .border_color(rgb(crate::theme().surface_container_high)),
                        ),
                )
                .child(hit),
        )
}

#[cfg(test)]
mod tests {
    use super::{KNOB_RADIUS, slider_value, track_bounds};
    use gpui::{Bounds, point, px, size};

    #[test]
    fn slider_value_maps_clamps_and_snaps_zero() {
        let b = Bounds::new(point(px(100.), px(0.)), size(px(200.), px(28.)));
        assert_eq!(slider_value(px(50.), b, -75, 100, true), -75);
        assert_eq!(slider_value(px(100.), b, -75, 100, true), -75);
        assert_eq!(slider_value(px(300.), b, -75, 100, true), 100);
        assert_eq!(slider_value(px(350.), b, -75, 100, true), 100);
        // -75..=100 crosses zero around t = 75/175 -> x = 185.7
        assert_eq!(slider_value(px(185.), b, -75, 100, true), 0);
        assert_eq!(slider_value(px(188.), b, -75, 100, true), 0);
        assert_eq!(slider_value(px(200.), b, 0, 255, false), 128);
    }

    #[test]
    fn track_bounds_insets_horizontally_so_knob_stays_inside_slider() {
        let outer = Bounds::new(point(px(100.), px(0.)), size(px(200.), px(28.)));
        let track = track_bounds(outer, px(KNOB_RADIUS));
        assert_eq!(track.origin.x, px(107.));
        assert_eq!(track.size.width, px(186.));
        assert_eq!(track.size.height, px(28.));

        assert_eq!(slider_value(px(100.), track, 25, 200, false), 25);
        assert_eq!(slider_value(px(107.), track, 25, 200, false), 25);
        assert_eq!(slider_value(px(293.), track, 25, 200, false), 200);
        assert_eq!(slider_value(px(300.), track, 25, 200, false), 200);
        // Exact midpoint of 25..=200 is 112.5 -> rounds to 113.
        assert_eq!(slider_value(px(200.), track, 25, 200, false), 113);

        // Very narrow container clamps track width to >= 1px without panicking or going negative.
        let narrow = Bounds::new(point(px(10.), px(0.)), size(px(10.), px(28.)));
        let narrow_track = track_bounds(narrow, px(KNOB_RADIUS));
        assert_eq!(narrow_track.size.width, px(1.));
        assert_eq!(narrow_track.origin.x, px(14.5));
    }
}
