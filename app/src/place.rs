//! Keeps your place when a grid's columns change.

use crate::covers::{CARD_H, CARD_W};
use crate::u;
use gpui::{Pixels, UniformListScrollHandle, Window, point, px};

/// Redraws, as the page's height can change too
pub(crate) const SETTLE: u8 = 2;

/// Height of a row, `under` being below the cover
pub(crate) fn row(card_w: f32, under: Pixels) -> Pixels {
    (u(card_w * CARD_H / CARD_W + crate::browse::GAP) + under).ceil()
}

#[derive(Clone, Copy)]
struct Held {
    /// The top row's first card, and how far it scrolled
    item: usize,
    past: f32,
    opened: Option<usize>,
    /// Back at this height, you get the exact spot
    row: f32,
}

impl Held {
    fn top(off: f32, row: f32, cols: usize, opened: Option<usize>) -> Self {
        let first = (off / row).floor().max(0.);
        Held {
            item: first as usize * cols,
            past: off - first * row,
            opened,
            row,
        }
    }

    /// Where to scroll to with rows this tall
    fn offset(&self, cols: usize, row: f32, count: usize, view: f32) -> f32 {
        let to = self.reveal((self.item / cols) as f32 * row + self.past, cols, row, view);
        to.min(count.div_ceil(cols) as f32 * row - view).max(0.)
    }

    /// Moves just enough to show the opened card
    fn reveal(&self, from: f32, cols: usize, row: f32, view: f32) -> f32 {
        match self.opened {
            Some(i) if row != self.row => {
                let top = (i / cols) as f32 * row;
                from.max(top + row - view).min(top)
            }
            _ => from,
        }
    }
}

#[derive(Default)]
pub(crate) struct Place {
    cols: usize,
    row: f32,
    held: Option<Held>,
    /// Anywhere else means you scrolled
    rest: Option<f32>,
    settle: u8,
    opened: Option<usize>,
}

impl Place {
    /// Keeps the clicked card in view
    pub fn opened(&mut self, item: usize) {
        self.opened = Some(item);
    }

    /// Call on every draw, before the grid
    pub fn keep(
        &mut self,
        grid: &UniformListScrollHandle,
        cols: usize,
        row: Pixels,
        count: usize,
        window: &Window,
    ) {
        let row = f32::from(row);
        let (was_cols, was_row) = (self.cols, self.row);
        (self.cols, self.row) = (cols, row);
        let state = grid.0.borrow();
        let Some(size) = state.last_item_size.filter(|_| was_cols > 0) else {
            return;
        };
        let view = f32::from(size.item.height);
        let at = state.base_handle.offset();
        let off = -f32::from(at.y);
        if self.settle == 0
            && self.held.is_some()
            && (*self.rest.get_or_insert(off) - off).abs() > 0.1
        {
            self.held = None;
        }
        if let Some(i) = self.opened.take() {
            self.held = Some(Held::top(off, was_row, was_cols, Some(i)));
            self.rest = Some(off);
        }
        let changed = (cols, row) != (was_cols, was_row);
        if changed {
            self.held
                .get_or_insert_with(|| Held::top(off, was_row, was_cols, None));
            self.settle = SETTLE;
        }
        if let Some(held) = self.held.filter(|_| self.settle > 0) {
            self.settle -= 1;
            self.rest = None;
            // Room for a header that wraps
            let to = if changed {
                held.offset(cols, row, count, view - f32::from(u(80.)))
            } else {
                held.reveal(off, cols, row, view)
            };
            state.base_handle.set_offset(point(at.x, px(-to)));
            window.request_animation_frame();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_and_closing_the_panel_lands_where_you_were() {
        // From 5 columns to 3 and back
        let held = Held::top(4. * 300. + 20., 300., 5, Some(20));
        let narrow = held.offset(3, 310., 300, 900.);
        assert!((6. * 310. ..7. * 310.).contains(&narrow), "{narrow}");
        assert_eq!(held.offset(5, 300., 300, 900.), 1220.);
    }

    #[test]
    fn the_opened_card_stays_whole_on_screen() {
        for i in 0..15 {
            let to = Held::top(0., 300., 5, Some(i)).offset(3, 310., 300, 900.);
            let top = (i / 3) as f32 * 310.;
            assert!(top >= to && top + 310. <= to + 900., "{i}: {to}");
        }
    }

    #[test]
    fn a_short_grid_stays_at_its_top() {
        assert_eq!(Held::top(0., 300., 5, None).offset(3, 310., 4, 900.), 0.);
    }
}
