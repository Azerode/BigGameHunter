//! A part of the text that is selected with the mouse, to copy it.

use eframe::egui::{self, Galley, PointerButton, Pos2, Response, Ui};
use std::ops::Range;

/// The text that has the selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Source,
    Machine,
    /// The source on the side of the graph.
    Graph,
}

/// A place in the text: the line, then the letter.
type Place = (usize, usize);

#[derive(Debug, Clone, PartialEq)]
pub struct Selection {
    pub side: Side,
    from: Place,
    to: Place,
    /// The button of the mouse is still down.
    held: bool,
}

impl Selection {
    /// Whole lines, from the first one.
    pub fn lines(side: Side, count: usize) -> Selection {
        Selection { side, from: (0, 0), to: (count.saturating_sub(1), usize::MAX), held: false }
    }

    fn ends(&self) -> (Place, Place) {
        (self.from.min(self.to), self.from.max(self.to))
    }

    pub fn is_empty(&self) -> bool {
        self.from == self.to
    }

    /// The letters of a line that are inside.
    fn part(&self, line: usize) -> Option<Range<usize>> {
        let (first, last) = self.ends();
        let start = if line == first.0 { first.1 } else { 0 };
        let end = if line == last.0 { last.1 } else { usize::MAX };
        ((first.0..=last.0).contains(&line) && !self.is_empty()).then_some(start..end)
    }

    /// The selected text, from the lines of its side.
    pub fn text<'a>(&self, line: impl Fn(usize) -> &'a str) -> String {
        let (first, last) = self.ends();
        let cut = |l: usize| {
            let part = self.part(l).unwrap_or(0..0);
            line(l).chars().skip(part.start).take(part.end.saturating_sub(part.start)).collect::<String>()
        };
        (first.0..=last.0).map(cut).collect::<Vec<_>>().join("\n")
    }
}

/// What a row needs to be a part of a selection.
pub struct Picker<'a> {
    pub selection: &'a mut Option<Selection>,
    pub side: Side,
    pub line: usize,
}

impl Picker<'_> {
    /// Follows the mouse over a row, and draws the part that is selected.
    /// `start` is where the text of the row is drawn.
    pub fn row(&mut self, ui: &Ui, answer: &Response, start: Pos2, text: &Galley) {
        let letter = |p: Pos2| text.cursor_from_pos(egui::vec2((p.x - start.x).max(0.0), text.size().y / 2.0)).index.into();
        let (down, origin, now, more) = ui.input(|i| (i.pointer.primary_down(), i.pointer.press_origin(), i.pointer.latest_pos(), i.modifiers.shift));
        if let Some(origin) = origin.filter(|_| answer.drag_started_by(PointerButton::Primary)) {
            let place = (self.line, letter(origin));
            *self.selection = Some(Selection { side: self.side, from: place, to: place, held: true });
        }
        if answer.clicked() {
            match self.selection.as_mut().filter(|s| more && s.side == self.side) {
                // As everywhere, Shift moves the end.
                Some(s) => s.to = (self.line, now.map_or(0, letter)),
                None => *self.selection = None,
            }
        }
        let Some(s) = self.selection.as_mut().filter(|s| s.side == self.side) else { return };
        s.held &= down;
        // Above the text, the first row that is seen is meant, and below it the last one.
        let seen = ui.clip_rect();
        if let Some(p) = now.filter(|_| s.held) {
            let y = p.y.clamp(seen.top() + 1.0, seen.bottom() - 1.0);
            if answer.rect.y_range().contains(y) {
                s.to = (self.line, letter(p));
                follow(ui, p);
            } else if y > answer.rect.bottom() && self.line > s.to.0 {
                s.to = (self.line, usize::MAX);
            }
        }
        if let Some(part) = s.part(self.line) {
            let x = |letter: usize| start.x + text.pos_from_cursor(egui::text::CCursor::new(letter).into()).left();
            // The end of a line that goes on is selected too.
            let end = if part.end == usize::MAX { start.x + text.size().x + 5.0 } else { x(part.end) };
            let area = egui::Rect::from_x_y_ranges(x(part.start)..=end, answer.rect.y_range());
            ui.painter().rect_filled(area, 0.0, ui.visuals().selection.bg_fill.gamma_multiply(0.8));
        }
    }
}

/// Moves the text when the mouse goes past its border.
fn follow(ui: &Ui, mouse: Pos2) {
    let seen = ui.clip_rect();
    let past = |p: f32, low: f32, high: f32| (low - p).max(0.0) - (p - high).max(0.0);
    let by = egui::vec2(past(mouse.x, seen.left(), seen.right()), past(mouse.y, seen.top(), seen.bottom()));
    if by != egui::Vec2::ZERO {
        ui.scroll_with_delta(by * 0.4);
        ui.ctx().request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_of_the_text_is_cut() {
        let lines = ["int main(void)", "{", "    return é;", "}"];
        let text = |from, to| Selection { side: Side::Source, from, to, held: false }.text(|l| lines[l]);
        assert_eq!(text((0, 4), (0, 8)), "main");
        assert_eq!(text((0, 8), (0, 4)), "main", "from the right to the left");
        assert_eq!(text((0, 9), (2, 12)), "void)\n{\n    return é");
        assert_eq!(text((1, 0), (1, 0)), "");
        assert_eq!(Selection::lines(Side::Source, 4).text(|l| lines[l]), lines.join("\n"));
    }
}
