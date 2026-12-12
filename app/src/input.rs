//! A one-line text field, since GPUI doesn't come with one.
// No IME yet.

use crate::u;
use gpui::{
    ClickEvent, ClipboardItem, Context, EventEmitter, FocusHandle, HighlightStyle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    Hsla, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Render, ScrollHandle, ShapedLine, SharedString, StatefulInteractiveElement, Styled, StyledText, TextRun, Window, canvas, div, prelude::FluentBuilder, rgb,
};
use std::{cell::RefCell, rc::Rc, time::Duration};

pub enum InputEvent {
    Submit,
}

pub struct TextInput {
    focus: FocusHandle,
    pub text: String,
    pub placeholder: SharedString,
    pub icon: bool,
    pub numeric: bool,
    pub decimal: bool,
    pub compact: bool,
    /// Shows dots instead of the text, for passwords.
    pub secret: bool,
    /// Clear text when Escape is pressed. Modals turn this off so Escape closes the modal.
    pub clear_on_escape: bool,
    /// Multi-line editing box for long text such as series descriptions.
    pub multiline: bool,
    back: usize,
    anchor: Option<usize>,
    dragging: bool,
    blink_on: bool,
    blink_gen: u64,
    blink_task: Option<gpui::Task<()>>,
    shaped: Rc<RefCell<Option<(Pixels, ShapedLine)>>>,
    scroll: ScrollHandle,
}

impl EventEmitter<InputEvent> for TextInput {}

impl TextInput {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        TextInput {
            focus: cx.focus_handle(),
            text: String::new(),
            placeholder: placeholder.into(),
            icon: true,
            numeric: false,
            decimal: false,
            compact: false,
            secret: false,
            clear_on_escape: true,
            multiline: false,
            back: 0,
            anchor: None,
            dragging: false,
            blink_on: true,
            blink_gen: 0,
            blink_task: None,
            shaped: Rc::default(),
            scroll: ScrollHandle::new(),
        }
    }

    pub fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.text = text.into();
        self.back = 0;
        self.anchor = None;
        cx.notify();
    }

    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        if window.last_input_was_touch() {
            window.request_virtual_keyboard();
        }
        self.reset_blink(cx);
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.text.clear();
        self.back = 0;
        self.anchor = None;
        cx.notify();
    }

    /// Drives the 2 Hz cursor blink with a timer instead of a per-frame display animation.
    fn reset_blink(&mut self, cx: &mut Context<Self>) {
        self.blink_on = true;
        self.blink_gen = self.blink_gen.wrapping_add(1);
        let stamp = self.blink_gen;
        self.blink_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(500)).await;
                let keep = this
                    .update(cx, |this, cx| {
                        if this.blink_gen != stamp {
                            return false;
                        }
                        this.blink_on = !this.blink_on;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        }));
    }

    fn byte_at(&self, back: usize) -> usize {
        let n = self.text.chars().count();
        self.text.char_indices().nth(n - back.min(n)).map_or(self.text.len(), |(i, _)| i)
    }

    fn caret(&self) -> usize {
        self.byte_at(self.back)
    }

    fn selection(&self) -> Option<(usize, usize)> {
        let (a, b) = (self.byte_at(self.anchor?), self.caret());
        (a != b).then_some((a.min(b), a.max(b)))
    }

    /// What's drawn, which is dots for a secret.
    fn shown(&self) -> String {
        if self.secret { "•".repeat(self.text.chars().count()) } else { self.text.clone() }
    }

    fn back_at(&self, x: Pixels) -> usize {
        let at = self.shaped.borrow().as_ref().map(|(left, line)| line.closest_index_for_x(x - *left));
        let shown = self.shown();
        at.filter(|&i| shown.is_char_boundary(i)).map_or(0, |i| shown[i..].chars().count())
    }

    fn delete_selection(&mut self) -> bool {
        let Some((a, b)) = self.selection() else { return false };
        self.text.replace_range(a..b, "");
        self.back = self.text[a..].chars().count();
        self.anchor = None;
        true
    }

    fn insert(&mut self, s: &str) {
        self.delete_selection();
        let at = self.caret();
        self.text.insert_str(at, s);
    }

    fn filter_numeric(&self, s: &str) -> String {
        if self.decimal {
            let mut has_dot = match self.selection() {
                Some((a, b)) => self.text[..a].contains('.') || self.text[b..].contains('.'),
                None => self.text.contains('.'),
            };
            s.chars()
                .map(|c| if c == ',' { '.' } else { c })
                .filter(|&c| {
                    if c.is_ascii_digit() {
                        true
                    } else if c == '.' && !has_dot {
                        has_dot = true;
                        true
                    } else {
                        false
                    }
                })
                .collect()
        } else if self.numeric {
            s.chars().filter(char::is_ascii_digit).collect()
        } else {
            s.to_string()
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let len = self.text.chars().count();
        self.back = self.back.min(len);
        if let Some((a, b)) = self.selection() {
            let collapsed = match k.key.as_str() {
                "backspace" | "delete" => self.delete_selection().then_some(self.back),
                "left" => Some(self.text[a..].chars().count()),
                "home" => Some(len),
                "right" => Some(self.text[b..].chars().count()),
                "end" => Some(0),
                _ => None,
            };
            if let Some(back) = collapsed {
                (self.back, self.anchor) = (back, None);
                self.reset_blink(cx);
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }
        let mut keep_selection = false;
        match (k.key.as_str(), k.modifiers.platform || k.modifiers.control) {
            ("escape", _) if !self.clear_on_escape => return,
            ("backspace", true) | ("escape", _) => {
                self.text.clear();
                self.back = 0;
            }
            ("backspace", false) => {
                let at = self.caret();
                if let Some(c) = self.text[..at].chars().next_back() {
                    self.text.remove(at - c.len_utf8());
                }
            }
            ("delete", _) => {
                let at = self.caret();
                if at < self.text.len() {
                    self.text.remove(at);
                    self.back = self.back.saturating_sub(1);
                }
            }
            ("left", false) => self.back = (self.back + 1).min(len),
            ("right", false) => self.back = self.back.saturating_sub(1),
            ("up", false) if self.multiline => {
                let next = move_caret_vertical(&self.text, self.caret(), true);
                self.back = self.text[next..].chars().count();
            }
            ("down", false) if self.multiline => {
                let next = move_caret_vertical(&self.text, self.caret(), false);
                self.back = self.text[next..].chars().count();
            }
            ("home", false) if self.multiline => {
                let next = line_start_byte(&self.text, self.caret());
                self.back = self.text[next..].chars().count();
            }
            ("end", false) if self.multiline => {
                let next = line_end_byte(&self.text, self.caret());
                self.back = self.text[next..].chars().count();
            }
            ("left", true) | ("home", _) => self.back = len,
            ("right", true) | ("end", _) => self.back = 0,
            ("enter", false) if self.multiline => self.insert("\n"),
            ("enter", _) => cx.emit(InputEvent::Submit),
            ("a", true) => {
                keep_selection = len > 0;
                (self.anchor, self.back) = (keep_selection.then_some(len), 0);
            }
            ("c", true) => {
                if let Some((a, b)) = self.selection() {
                    cx.write_to_clipboard(ClipboardItem::new_string(self.text[a..b].to_string()));
                }
                keep_selection = true;
            }
            ("x", true) => {
                if let Some((a, b)) = self.selection() {
                    cx.write_to_clipboard(ClipboardItem::new_string(self.text[a..b].to_string()));
                    self.delete_selection();
                }
            }
            ("v", true) => {
                if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    let clip = if self.multiline {
                        t.replace("\r\n", "\n").replace('\r', "\n")
                    } else {
                        self.filter_numeric(t.lines().next().unwrap_or(""))
                    };
                    if !clip.is_empty() {
                        self.insert(&clip);
                    }
                }
            }
            (_, false) => match &k.key_char {
                Some(ch) if !ch.chars().any(char::is_control) => {
                    if self.numeric || self.decimal {
                        let filtered = self.filter_numeric(ch);
                        if filtered.is_empty() {
                            return;
                        }
                        self.insert(&filtered);
                    } else {
                        let flip = cfg!(target_os = "macos") && window.capslock().on && ch.chars().count() == 1 && ch.chars().all(char::is_alphabetic);
                        if flip {
                            let flipped: String = ch.chars().flat_map(|c| if c.is_uppercase() { c.to_lowercase().collect::<Vec<_>>() } else { c.to_uppercase().collect() }).collect();
                            self.insert(&flipped);
                        } else {
                            self.insert(ch);
                        }
                    }
                }
                _ => return,
            },
            _ => return,
        }
        if !keep_selection {
            self.anchor = None;
        }
        self.reset_blink(cx);
        cx.stop_propagation();
        cx.notify();
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        if focused && self.blink_task.is_none() {
            self.reset_blink(cx);
        } else if !focused && self.blink_task.is_some() {
            self.blink_task = None;
            self.blink_on = true;
            self.blink_gen = self.blink_gen.wrapping_add(1);
        }
        let selection = self.selection();
        if self.multiline {
            return self.render_multiline(focused, selection, cx).into_any_element();
        }
        let (from, to) = selection.unwrap_or((self.caret(), self.caret()));
        let shown = self.shown();
        // Moves a byte offset in the text onto the dots.
        let at = |b: usize| if self.secret { self.text[..b].chars().count() * '•'.len_utf8() } else { b };
        let part = |range: std::ops::Range<usize>| SharedString::from(shown[range].to_string());
        let (before, middle, after) = (part(0..at(from)), part(at(from)..at(to)), part(at(to)..shown.len()));
        div()
            .id("input")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                this.back = this.back_at(ev.position.x);
                (this.anchor, this.dragging) = (Some(this.back), true);
                this.reset_blink(cx);
                cx.notify();
            }))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if this.dragging && ev.pressed_button == Some(MouseButton::Left) {
                    this.back = this.back_at(ev.position.x);
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| {
                let cleared_anchor = this.anchor == Some(this.back);
                let changed = this.dragging || cleared_anchor;
                this.dragging = false;
                if cleared_anchor {
                    this.anchor = None;
                }
                if changed {
                    cx.notify();
                }
            }))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| {
                let cleared_anchor = this.anchor == Some(this.back);
                let changed = this.dragging || cleared_anchor;
                this.dragging = false;
                if cleared_anchor {
                    this.anchor = None;
                }
                if changed {
                    cx.notify();
                }
            }))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.focus(window, cx)))
            .h(u(if self.compact { 30. } else { 40. }))
            .px(u(if self.compact { 12. } else { 16. }))
            .rounded(u(if self.compact { 15. } else { 20. }))
            .border_1()
            .border_color(rgb(if focused { 0x5A544B } else { crate::theme().outline }))
            .bg(rgb(crate::theme().input_bg))
            .flex()
            .items_center()
            .gap_2()
            .cursor_text()
            .children(self.icon.then(crate::search_icon))
            .child({
                let blink_on = self.blink_on;
                let caret = move || {
                    div().flex_none().w(u(2.)).h(u(18.)).bg(rgb(crate::theme().primary)).opacity(if blink_on { 1. } else { 0. })
                };
                let empty = self.text.is_empty();
                let highlight: Hsla = rgb(crate::theme().primary).into();
                let (shaped, text) = (self.shaped.clone(), SharedString::from(shown.clone()));
                let measure = canvas(|_, _, _| (), move |bounds, _, window, _| {
                    if text.is_empty() {
                        *shaped.borrow_mut() = None;
                        return;
                    }
                    let style = window.text_style();
                    let run = TextRun { len: text.len(), font: style.font(), color: style.color, background_color: None, underline: None, strikethrough: None };
                    let line = window.text_system().shape_line(text, style.font_size.to_pixels(window.rem_size()), &[run], None);
                    *shaped.borrow_mut() = Some((bounds.origin.x, line));
                })
                .absolute()
                .size_full();
                let plain = |s: SharedString| div().flex_none().text_color(rgb(crate::theme().on_surface)).child(s);
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .child(measure)
                    .children((focused && empty).then(caret))
                    .children(empty.then(|| div().flex_none().text_color(rgb(crate::theme().on_surface_faint)).child(self.placeholder.clone())))
                    .children((!empty).then(|| plain(before)))
                    .children(selection.map(|_| plain(middle).bg(highlight.opacity(0.35))))
                    .children((focused && !empty && selection.is_none()).then(caret))
                    .children((!empty).then(|| plain(after)))
            })
            .into_any_element()
    }
}

impl TextInput {
    fn render_multiline(&mut self, focused: bool, selection: Option<(usize, usize)>, cx: &mut Context<Self>) -> impl IntoElement {
        let caret_byte = self.caret();
        let blink_on = self.blink_on;
        let highlight: Hsla = rgb(crate::theme().primary).into();
        let sel_bg = highlight.opacity(0.35);
        let caret_color = if blink_on { highlight } else { gpui::transparent_black() };

        let mut line_rows = Vec::new();
        let mut offset = 0usize;
        for (ix, line_str) in self.text.split('\n').enumerate() {
            let line_start = offset;
            let line_end = line_start + line_str.len();
            offset = line_end + 1;

            let show_caret = focused && selection.is_none() && caret_byte >= line_start && caret_byte <= line_end;
            let local_caret = caret_byte.saturating_sub(line_start).min(line_str.len());
            let mut rendered = String::with_capacity(line_str.len() + 4);
            let mut styles = Vec::new();

            if show_caret {
                rendered.push_str(&line_str[..local_caret]);
                let c_start = rendered.len();
                rendered.push('▎');
                let c_end = rendered.len();
                rendered.push_str(&line_str[local_caret..]);
                styles.push((
                    c_start..c_end,
                    HighlightStyle { color: Some(caret_color), ..Default::default() },
                ));
            } else if line_str.is_empty() {
                rendered.push(' ');
            } else {
                rendered.push_str(line_str);
            }

            if let Some((sel_a, sel_b)) = selection {
                let s = sel_a.max(line_start);
                let e = sel_b.min(line_end);
                if s < e {
                    styles.push((
                        (s - line_start)..(e - line_start),
                        HighlightStyle { background_color: Some(sel_bg), ..Default::default() },
                    ));
                }
            }

            let target_back = self.text[line_end..].chars().count();
            let text_elem = StyledText::new(SharedString::from(rendered)).with_highlights(styles);
            line_rows.push(
                div()
                    .id(("multiline-row", ix))
                    .w_full()
                    .min_h(u(20.))
                    .text_size(u(13.5))
                    .line_height(gpui::relative(1.45))
                    .text_color(rgb(crate::theme().on_surface))
                    .child(text_elem)
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| {
                        this.back = target_back;
                        this.anchor = None;
                        this.focus(window, cx);
                        cx.stop_propagation();
                        cx.notify();
                    })),
            );
        }

        let empty = self.text.is_empty();
        div()
            .id("multiline-input")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.focus(window, cx)))
            .relative()
            .w_full()
            .min_h(u(112.))
            .max_h(u(184.))
            .rounded(u(12.))
            .border_1()
            .border_color(rgb(if focused { 0x5A544B } else { crate::theme().outline }))
            .bg(rgb(crate::theme().input_bg))
            .cursor_text()
            .child(
                div()
                    .id("multiline-scroll")
                    .w_full()
                    .min_h(u(112.))
                    .max_h(u(184.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px(u(14.))
                    .py(u(10.))
                    .pr(u(18.))
                    .flex()
                    .flex_col()
                    .gap(u(2.))
                    .when(empty && !focused, |d| {
                        d.child(div().text_size(u(13.5)).text_color(rgb(crate::theme().on_surface_faint)).child(self.placeholder.clone()))
                    })
                    .when(!(empty && !focused), |d| d.children(line_rows))
                    .when(empty && focused, |d| {
                        d.child(div().text_size(u(12.5)).text_color(rgb(crate::theme().on_surface_faint)).child(self.placeholder.clone()))
                    }),
            )
            .child(crate::scrollbar::vertical(
                "multiline-sb",
                crate::scrollbar::ScrollTarget::Handle(self.scroll.clone()),
                u(2.),
            ))
    }
}

fn line_start_byte(text: &str, caret: usize) -> usize {
    let caret = caret.min(text.len());
    text[..caret].rfind('\n').map_or(0, |i| i + 1)
}

fn line_end_byte(text: &str, caret: usize) -> usize {
    let caret = caret.min(text.len());
    text[caret..].find('\n').map_or(text.len(), |i| caret + i)
}

fn move_caret_vertical(text: &str, caret: usize, up: bool) -> usize {
    let caret = caret.min(text.len());
    let cur_start = line_start_byte(text, caret);
    let cur_end = line_end_byte(text, caret);
    let col = text[cur_start..caret].chars().count();
    let (target_start, target_end) = if up {
        if cur_start == 0 {
            return 0;
        }
        let end = cur_start - 1;
        (line_start_byte(text, end), end)
    } else {
        if cur_end == text.len() {
            return text.len();
        }
        let start = cur_end + 1;
        (start, line_end_byte(text, start))
    };
    target_start
        + text[target_start..target_end]
            .char_indices()
            .nth(col)
            .map_or(target_end - target_start, |(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_bounds_and_vertical_movement() {
        let s = "hello\nworld!\nhi";
        // Caret on 'w' + 4 chars ("worl|d!") => byte 10.
        assert_eq!(line_start_byte(s, 10), 6);
        assert_eq!(line_end_byte(s, 10), 12);
        // Up to line 0 col 4 ("hell|o").
        assert_eq!(move_caret_vertical(s, 10, true), 4);
        // Down to line 2 ("hi") clamped at end.
        assert_eq!(move_caret_vertical(s, 10, false), s.len());
        // Up from top line clamps to start.
        assert_eq!(move_caret_vertical(s, 3, true), 0);
        // Down from bottom line clamps to end.
        assert_eq!(move_caret_vertical(s, 14, false), s.len());
    }
}
