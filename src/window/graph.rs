//! The graph of the calls: a box for each function, which opens to show those
//! that it calls, one level at a time.

use super::document::{Document, Page};
use super::{shortened, Action};
use eframe::egui::{self, pos2, vec2, Align2, CornerRadius, Pos2, Rect, RichText, Sense, Shape, Stroke, StrokeKind, TextStyle, Ui};

/// Most boxes that the graph has. A program can call without end.
const MOST: usize = 5000;
const HEIGHT: f32 = 24.0;
/// Between two boxes, one under the other and side by side.
const GAP: (f32, f32) = (44.0, 6.0);
/// Most letters of a name that a box shows.
const LETTERS: usize = 34;
/// Around the names, and for the arrow.
const MARGIN: f32 = 8.0;
const ARROW: f32 = 16.0;

struct Node {
    /// A function that the window can show, by its address.
    addr: Option<u64>,
    name: String,
    /// How many times the box on its left calls it.
    count: usize,
    parent: Option<usize>,
    depth: usize,
    open: bool,
    /// The functions that it calls, once it was opened.
    children: Option<Vec<usize>>,
    /// Whether it calls something.
    calls: bool,
    /// Calls itself, maybe through others: it is already on its left.
    again: bool,
}

/// What a user does with a box.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Wish {
    Turn(usize),
    /// Only shows its source, and keeps what is open.
    Choose(usize),
    Start(u64),
    Show(u64),
}

#[derive(Default)]
pub struct Graph {
    nodes: Vec<Node>,
    /// The row of each box, for those that can be seen.
    rows: Vec<(usize, usize)>,
    chosen: Option<usize>,
    /// Leaves out the functions of libraries.
    own_only: bool,
}

impl Graph {
    /// Starts again from a function, with the ones that it calls.
    pub fn start(&mut self, d: &Document, function: usize) {
        let f = &d.view.functions[function];
        self.nodes = vec![Node { addr: Some(f.addr), name: f.name.clone(), count: 1, parent: None, depth: 0, open: false, children: None, calls: true, again: false }];
        self.chosen = Some(0);
        self.turn(d, 0);
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// The function of the chosen box.
    pub fn chosen(&self, d: &Document) -> Option<usize> {
        d.function(self.nodes.get(self.chosen?)?.addr?)
    }

    /// The names in the boxes, from top to bottom.
    #[cfg(test)]
    pub fn names(&self) -> Vec<&str> {
        self.rows.iter().map(|r| self.nodes[r.0].name.as_str()).collect()
    }

    /// The same boxes after a change of the program: names can be others.
    pub fn refresh(&mut self, d: &Document) {
        for n in &mut self.nodes {
            if let Some(f) = n.addr.and_then(|a| d.function(a)) {
                n.name.clone_from(&d.view.functions[f].name);
            }
        }
        self.place();
    }

    /// Opens a box, or closes it.
    fn turn(&mut self, d: &Document, node: usize) {
        if self.nodes[node].open {
            self.nodes[node].open = false;
        } else {
            self.open(d, node);
        }
        self.place();
    }

    fn open(&mut self, d: &Document, node: usize) {
        if self.nodes[node].again {
            return;
        }
        // What was open under it still is.
        if self.nodes[node].children.is_some() {
            self.nodes[node].open = self.nodes[node].calls;
            return;
        }
        let Some(function) = self.nodes[node].addr.and_then(|a| d.function(a)) else { return };
        // One box for each function, in the order of the first calls.
        let mut called: Vec<(Option<usize>, String, usize)> = Vec::new();
        let mut known: std::collections::HashMap<(Option<usize>, String), usize> = std::collections::HashMap::new();
        for (name, to, _) in d.callees(function) {
            if self.own_only && to.is_none_or(|f| !d.view.functions[f].own) {
                continue;
            }
            let at = *known.entry((to, name.clone())).or_insert(called.len());
            match called.get_mut(at) {
                Some(c) => c.2 += 1,
                None => called.push((to, name, 1)),
            }
        }
        let mut children = Vec::new();
        for (to, name, count) in called {
            if self.nodes.len() >= MOST {
                break;
            }
            let addr = to.map(|f| d.view.functions[f].addr);
            let again = addr.is_some() && self.line(node).any(|n| self.nodes[n].addr == addr);
            let calls = to.is_some_and(|f| d.calls_something(f));
            children.push(self.nodes.len());
            self.nodes.push(Node { addr, name, count, parent: Some(node), depth: self.nodes[node].depth + 1, open: false, children: None, calls, again });
        }
        self.nodes[node].calls = !children.is_empty();
        self.nodes[node].open = !children.is_empty();
        self.nodes[node].children = Some(children);
    }

    /// A box and those that lead to it.
    fn line(&self, node: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(Some(node), |n| self.nodes[*n].parent)
    }

    /// Gives a row to each box that can be seen. The first function that a box
    /// calls is on the same row, so opening a box never moves it.
    fn place(&mut self) {
        let mut out = Vec::new();
        let mut row = 0;
        let mut stack = if self.nodes.is_empty() { Vec::new() } else { vec![(0, true)] };
        while let Some((n, first)) = stack.pop() {
            row += usize::from(!first);
            out.push((n, row));
            let children = self.nodes[n].children.iter().filter(|_| self.nodes[n].open).flatten().copied();
            let start = stack.len();
            stack.extend(children.enumerate().map(|(i, c)| (c, i == 0)));
            stack[start..].reverse();
        }
        self.rows = out;
        // A box that was closed takes those on its right with it.
        if self.chosen.is_some_and(|c| !self.rows.iter().any(|r| r.0 == c)) {
            self.chosen = None;
        }
    }

    /// Opens every closed box that can be seen.
    fn deeper(&mut self, d: &Document) {
        let closed: Vec<usize> = self.rows.iter().map(|r| r.0).filter(|&n| !self.nodes[n].open && self.nodes[n].calls && !self.nodes[n].again).collect();
        for n in closed {
            if self.nodes.len() < MOST {
                self.open(d, n);
            }
        }
        self.place();
    }

    pub fn ui(&mut self, ui: &mut Ui, d: &Document, actions: &mut Vec<Action>) {
        let Some(root) = self.nodes.first() else {
            ui.label("This program has no function to start from.");
            return;
        };
        let (mut restart, mut deeper) = (None, false);
        let root = root.addr.and_then(|a| d.function(a));
        ui.horizontal(|ui| {
            ui.strong("Graph of the calls");
            if let Page::Function(main) = d.start() {
                let name = &d.view.functions[main].name;
                if root != Some(main) && ui.small_button(format!("Start from {name}")).clicked() {
                    restart = Some(main);
                }
            }
            deeper = ui.small_button("Open one more level").clicked();
            if ui.small_button("Close all").clicked() {
                restart = root;
            }
            if ui.checkbox(&mut self.own_only, "Without the libraries").changed() {
                restart = root;
            }
            if self.nodes.len() >= MOST {
                ui.label(RichText::new("The graph is full: start from another function to see more").weak());
            }
        });
        ui.separator();
        let mut wish = None;
        self.boxes(ui, d, &mut wish);
        if deeper {
            self.deeper(d);
        }
        match wish {
            Some(Wish::Turn(n)) => {
                self.chosen = Some(n);
                self.turn(d, n);
            }
            Some(Wish::Choose(n)) => self.chosen = Some(n),
            Some(Wish::Start(a)) => restart = d.function(a),
            Some(Wish::Show(a)) => actions.extend(d.function(a).map(|f| Action::Go(Page::Function(f), None))),
            None => {}
        }
        if let Some(f) = restart {
            self.start(d, f);
        }
    }

    fn label(&self, node: usize) -> String {
        let n = &self.nodes[node];
        let mut name = shortened(&n.name);
        if let Some((end, _)) = name.char_indices().nth(LETTERS) {
            name.truncate(end);
            name.push('…');
        }
        if n.count > 1 { format!("{name}  ×{}", n.count) } else { name }
    }

    fn boxes(&self, ui: &mut Ui, d: &Document, wish: &mut Option<Wish>) {
        let font = TextStyle::Monospace.resolve(ui.style());
        let letter = ui.painter().layout_no_wrap("m".repeat(10), font.clone(), egui::Color32::WHITE).size().x / 10.0;
        // Each column is as wide as its longest name.
        let mut widths: Vec<f32> = Vec::new();
        for &(n, _) in &self.rows {
            let depth = self.nodes[n].depth;
            widths.resize(widths.len().max(depth + 1), 0.0);
            let width = self.label(n).chars().count() as f32 * letter + 2.0 * MARGIN + ARROW;
            widths[depth] = widths[depth].max(width);
        }
        let mut left = vec![GAP.1];
        widths.iter().for_each(|w| left.push(left[left.len() - 1] + w + GAP.0));
        let step = HEIGHT + GAP.1;
        let size = vec2(left[left.len() - 1], (self.rows.last().map_or(0, |r| r.1) + 1) as f32 * step + GAP.1);
        let mut place = vec![None; self.nodes.len()];
        for &(n, row) in &self.rows {
            let depth = self.nodes[n].depth;
            place[n] = Some(Rect::from_min_size(pos2(left[depth], GAP.1 + row as f32 * step), vec2(widths[depth], HEIGHT)));
        }
        egui::ScrollArea::both().id_salt("graph").auto_shrink(false).show_viewport(ui, |ui, seen| {
            let (area, _) = ui.allocate_exact_size(size.max(seen.size()), Sense::hover());
            let origin = area.min.to_vec2();
            for &(n, _) in &self.rows {
                let Some(rect) = place[n] else { continue };
                if let Some(from) = self.nodes[n].parent.and_then(|p| place[p]) {
                    let (a, b) = (from.right_center(), rect.left_center());
                    if Rect::from_two_pos(a, b).intersects(seen) {
                        link(ui, a + origin, b + origin);
                    }
                }
                if rect.intersects(seen) {
                    self.draw(ui, d, n, rect.translate(origin), wish);
                }
            }
        });
    }

    fn draw(&self, ui: &mut Ui, d: &Document, node: usize, rect: Rect, wish: &mut Option<Wish>) {
        let n = &self.nodes[node];
        let function = n.addr.and_then(|a| d.function(a));
        let own = function.is_some_and(|f| d.view.functions[f].own);
        let opens = n.calls && !n.again;
        let answer = ui.interact(rect, ui.scope_id().with(("box", node)), Sense::click());
        let visuals = ui.visuals();
        let style = if answer.hovered() { visuals.widgets.hovered } else { visuals.widgets.inactive };
        let fill = if self.chosen == Some(node) { visuals.selection.bg_fill } else { style.weak_bg_fill };
        let border = if own { visuals.widgets.hovered.bg_stroke.color } else { visuals.weak_text_color().gamma_multiply(0.4) };
        let color = if self.chosen == Some(node) { visuals.strong_text_color() } else if own { visuals.text_color() } else { visuals.weak_text_color() };
        ui.painter().rect(rect, CornerRadius::same(5), fill, Stroke::new(1.0, border), StrokeKind::Inside);
        let font = TextStyle::Monospace.resolve(ui.style());
        ui.painter().text(rect.left_center() + vec2(MARGIN, 0.0), Align2::LEFT_CENTER, self.label(node), font.clone(), color);
        let mark = rect.right_center() - vec2(MARGIN + 4.0, 0.0);
        if opens {
            triangle(ui, mark, n.open, color);
        } else if n.again {
            ui.painter().text(mark, Align2::CENTER_CENTER, "↑", font, color);
        }
        let mut about = n.name.clone();
        if n.count > 1 {
            about.push_str(&format!("\nCalled {} times by the function on its left", n.count));
        }
        about.push_str(match (function, n.again) {
            (Some(_), true) => "\nIt is already on its left: it calls itself, maybe through others",
            (Some(_), false) if !n.calls => "\nIt calls no other function",
            (Some(_), false) => "\nA click opens it or closes it, a double click shows its source",
            (None, _) => "\nA function of another library",
        });
        let answer = answer.on_hover_text(about);
        let Some(addr) = n.addr else { return };
        answer.context_menu(|ui| {
            if ui.button("Show its source").clicked() {
                *wish = Some(Wish::Show(addr));
            }
            if ui.button("Start the graph from it").clicked() {
                *wish = Some(Wish::Start(addr));
            }
        });
        if answer.double_clicked() {
            *wish = Some(Wish::Show(addr));
        } else if answer.clicked() {
            // To look at a box that is open does not close it. Its arrow does.
            let on_arrow = answer.interact_pointer_pos().is_some_and(|p| p.x > rect.right() - MARGIN - ARROW);
            let look = n.open && self.chosen != Some(node) && !on_arrow;
            *wish = Some(if look { Wish::Choose(node) } else { Wish::Turn(node) });
        }
    }
}

/// A curve from a box to one that it calls.
fn link(ui: &Ui, a: Pos2, b: Pos2) {
    let color = ui.visuals().weak_text_color().gamma_multiply(0.7);
    let bend = vec2(GAP.0 / 2.0, 0.0);
    ui.painter().add(egui::epaint::CubicBezierShape::from_points_stroke([a, a + bend, b - bend, b], false, egui::Color32::TRANSPARENT, Stroke::new(1.2, color)));
}

/// The arrow of something that opens: to the right when it is closed.
pub fn triangle(ui: &Ui, center: Pos2, open: bool, color: egui::Color32) {
    const S: f32 = 3.5;
    let points = if open { [(-S, -S / 2.0), (S, -S / 2.0), (0.0, S)] } else { [(-S / 2.0, -S), (S, 0.0), (-S / 2.0, S)] };
    let points = points.map(|(x, y)| center + vec2(x, y)).to_vec();
    ui.painter().add(Shape::convex_polygon(points, color, Stroke::NONE));
}
