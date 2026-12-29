//! Glides cards to new spots while a panel slides.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::u;
use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId,
    InteractiveElement, IntoElement, LayoutId, ParentElement, Pixels, Point, Styled, Window, div,
    point, px,
};

/// Keys from here on are single pieces, not cards
pub(crate) const PIECE: usize = 1 << 31;

const SLIDE: Duration = Duration::from_millis(280);

/// Caps one frame, so a slow one doesn't skip ahead
const MOST: Duration = Duration::from_millis(20);

#[derive(Clone, Copy)]
struct Clock {
    slide: usize,
    gone: Duration,
    /// Nothing before the first frame
    last: Option<Instant>,
}

impl Clock {
    fn tick(&mut self, now: Instant) {
        if let Some(last) = self.last {
            self.gone = (self.gone + (now - last).min(MOST)).min(SLIDE);
        }
        self.last = Some(now);
    }
}

thread_local! {
    static CLOCK: Cell<Clock> = const { Cell::new(Clock { slide: 0, gone: SLIDE, last: None }) };
}

/// Gives the slide's number, for `progress_of`
pub(crate) fn start() -> usize {
    let slide = CLOCK.get().slide + 1;
    CLOCK.set(Clock {
        slide,
        gone: Duration::ZERO,
        last: None,
    });
    slide
}

/// Call once per frame, before `progress`
pub(crate) fn tick() {
    let mut clock = CLOCK.get();
    clock.tick(Instant::now());
    CLOCK.set(clock);
}

thread_local! {
    /// The slide, and the page width before it and now
    static ROOM: Cell<(usize, Pixels, Pixels)> = const { Cell::new((0, px(0.), px(0.))) };
}

/// Call once per frame, after `tick`
pub(crate) fn set_room(width: Pixels) {
    let (slide, before, now) = ROOM.get();
    let latest = CLOCK.get().slide;
    ROOM.set((latest, if slide == latest { before } else { now }, width));
}

/// Extra grid width, so arriving cards aren't cut off
pub(crate) fn spill() -> Pixels {
    let (_, before, now) = ROOM.get();
    if progress() < 1. {
        (before - now).max(px(0.))
    } else {
        px(0.)
    }
}

/// How far along the latest slide is
pub(crate) fn progress() -> f32 {
    let t = CLOCK.get().gone.as_secs_f32() / SLIDE.as_secs_f32();
    1. - (1. - t).powi(3)
}

/// The same for one slide, done once another begins
pub(crate) fn progress_of(slide: usize) -> f32 {
    if CLOCK.get().slide == slide {
        progress()
    } else {
        1.
    }
}

fn mix(from: Point<Pixels>, to: Point<Pixels>, t: f32) -> Point<Pixels> {
    if t >= 1. {
        to
    } else {
        point(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t)
    }
}

/// Columns, and how far apart cards sit
#[derive(Clone, Copy, Default)]
struct Shape {
    cols: usize,
    across: Pixels,
    down: Pixels,
}

impl Shape {
    /// Where a card sits, going by the nearest known one
    fn guess(
        &self,
        i: usize,
        known: impl Iterator<Item = (usize, Point<Pixels>)>,
    ) -> Option<Point<Pixels>> {
        let (k, at) = known
            .filter(|(k, _)| *k < PIECE)
            .min_by_key(|(k, _)| (k.abs_diff(i), *k))?;
        let cols = self.cols.max(1);
        let steps = |a: usize, b: usize| a as f32 - b as f32;
        Some(point(
            at.x + self.across * steps(i % cols, k % cols),
            at.y + self.down * steps(i / cols, k / cols),
        ))
    }
}

#[derive(Default)]
struct Spots {
    t: f32,
    /// Where each card was drawn, and where it belongs
    now: HashMap<usize, (Point<Pixels>, Point<Pixels>)>,
    from: HashMap<usize, Point<Pixels>>,
    shape: Shape,
    from_shape: Shape,
}

impl Spots {
    fn came_from(&self, i: usize) -> Option<Point<Pixels>> {
        let guess = || {
            if i < PIECE {
                self.from_shape
                    .guess(i, self.from.iter().map(|(k, p)| (*k, *p)))
            } else {
                None
            }
        };
        self.from.get(&i).copied().or_else(guess)
    }

    fn going_to(&self, i: usize) -> Option<Point<Pixels>> {
        self.shape.guess(i, self.now.iter().map(|(k, p)| (*k, p.1)))
    }
}

#[derive(Default)]
pub(crate) struct Flow {
    spots: Rc<RefCell<Spots>>,
    slide: usize,
    width: f32,
    from_width: f32,
}

impl Flow {
    /// Call on every draw. Gives the card width for now.
    pub fn begin(&mut self, cols: usize, card_w: f32, gap: f32, down: Pixels) -> f32 {
        let (slide, t) = (CLOCK.get().slide, progress());
        let mut s = self.spots.borrow_mut();
        let was = std::mem::take(&mut s.now);
        if slide != self.slide {
            self.slide = slide;
            self.from_width = self.width;
            s.from_shape = s.shape;
            s.from = was.into_iter().map(|(k, (drawn, _))| (k, drawn)).collect();
        }
        if t >= 1. {
            s.from.clear();
        }
        s.t = t;
        s.shape = Shape {
            cols,
            across: u(card_w + gap),
            down,
        };
        self.width = if s.from.is_empty() {
            card_w
        } else {
            self.from_width + (card_w - self.from_width) * t
        };
        self.width
    }

    pub fn piece(&self, i: usize, child: impl IntoElement) -> Glide {
        Glide {
            i,
            leaving: false,
            spots: self.spots.clone(),
            child: child.into_any_element(),
        }
    }

    /// A card in a slot of its final width
    pub fn card(&self, i: usize, slot: f32, child: impl IntoElement) -> Glide {
        self.piece(i, div().w(u(slot)).flex_none().child(child))
    }

    /// The cards that were on screen
    pub fn before(&self) -> Vec<usize> {
        let mut cards: Vec<usize> = self
            .spots
            .borrow()
            .from
            .keys()
            .copied()
            .filter(|&k| k < PIECE)
            .collect();
        cards.sort_unstable();
        cards
    }

    /// Goes over the grid, for cards on their way out
    pub fn leaving(&self, cards: Vec<(usize, AnyElement)>) -> Option<impl IntoElement + use<>> {
        (!cards.is_empty()).then(|| {
            div()
                .id("leaving")
                .absolute()
                .inset_0()
                .overflow_hidden()
                .children(cards.into_iter().map(|(i, card)| {
                    Glide {
                        i,
                        leaving: true,
                        spots: self.spots.clone(),
                        child: div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .child(card)
                            .into_any_element(),
                    }
                }))
        })
    }
}

pub(crate) struct Glide {
    i: usize,
    leaving: bool,
    spots: Rc<RefCell<Spots>>,
    child: AnyElement,
}

impl Element for Glide {
    type RequestLayoutState = ();
    /// Whether it's drawn at all
    type PrepaintState = bool;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let at = {
            let mut s = self.spots.borrow_mut();
            // The grid already drew this one
            if self.leaving && s.now.contains_key(&self.i) {
                return false;
            }
            let to = if self.leaving {
                s.going_to(self.i)
            } else {
                Some(bounds.origin)
            };
            let Some(to) = to else { return false };
            let at = mix(s.came_from(self.i).unwrap_or(to), to, s.t);
            s.now.insert(self.i, (at, to));
            at
        };
        window.with_element_offset(at - bounds.origin, |window| self.child.prepaint(window, cx));
        true
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        drawn: &mut bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        if *drawn {
            self.child.paint(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_we_never_drew_comes_from_where_it_would_have_been() {
        let shape = Shape {
            cols: 3,
            across: px(100.),
            down: px(300.),
        };
        let known = [
            (4, point(px(150.), px(20.))),
            (PIECE, point(px(0.), px(0.))),
        ];
        assert_eq!(
            shape.guess(9, known.into_iter()),
            Some(point(px(50.), px(620.)))
        );
        assert_eq!(
            shape.guess(0, known.into_iter()),
            Some(point(px(50.), px(-280.)))
        );
        assert_eq!(shape.guess(0, [].into_iter()), None);
    }

    #[test]
    fn a_slow_frame_does_not_skip_the_slide() {
        let mut clock = Clock {
            slide: 1,
            gone: Duration::ZERO,
            last: None,
        };
        let start = Instant::now();
        clock.tick(start);
        assert_eq!(clock.gone, Duration::ZERO);
        clock.tick(start + Duration::from_millis(200));
        assert_eq!(clock.gone, MOST);
        for i in 0..40 {
            clock.tick(start + Duration::from_millis(210 + i * 8));
        }
        assert_eq!(clock.gone, SLIDE);
    }

    #[test]
    fn cards_start_where_they_were_and_end_where_they_belong() {
        let (a, b) = (point(px(10.), px(20.)), point(px(110.), px(0.)));
        assert_eq!(
            (mix(a, b, 0.), mix(a, b, 0.5), mix(a, b, 1.)),
            (a, point(px(60.), px(10.)), b)
        );
    }
}
