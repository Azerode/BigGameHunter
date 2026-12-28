//! The list of functions, with the classes as one more level.

use super::document::{Document, Page};
use super::{left, menu, wishes, Action, Word};
use bgh::project::Project;
use eframe::egui::{self, RichText, Sense, Ui};
use std::collections::BTreeSet;

/// Room for the arrow of a class.
const ARROW: f32 = 16.0;

/// What the list was made for: the filter, whether the functions of libraries
/// are there, and the feature.
pub type Listed = (String, bool, Option<String>);

/// A row of the list of functions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Row {
    /// With the number of its functions in the list.
    Class(usize, usize),
    /// Whether it is under its class.
    Function(usize, bool),
}

impl Row {
    pub fn page(self) -> Page {
        match self {
            Row::Class(c, _) => Page::Class(c),
            Row::Function(f, _) => Page::Function(f),
        }
    }
}

/// The classes with their functions under those that are open, then the
/// functions without a class.
pub fn listed_rows(d: &Document, listed: &[usize], asked: &Listed, open: &BTreeSet<String>) -> Vec<Row> {
    let mut out = Vec::new();
    for (c, g) in d.view.groups.iter().enumerate() {
        let inside = g.members.iter().filter_map(|m| d.function(*m)).filter(|f| listed.binary_search(f).is_ok() && d.class_of(*f) == Some(c));
        let inside: Vec<usize> = inside.collect();
        // Types without methods are only in the source of .NET programs.
        let alone = d.view.managed && g.members.is_empty() && asked.2.is_none() && g.name.to_lowercase().contains(&asked.0);
        if inside.is_empty() && !alone {
            continue;
        }
        out.push(Row::Class(c, inside.len()));
        if open.contains(&g.name) {
            out.extend(inside.into_iter().map(|f| Row::Function(f, true)));
        }
    }
    out.extend(listed.iter().filter(|f| d.class_of(**f).is_none()).map(|f| Row::Function(*f, false)));
    out
}

/// Draws a class in the list. Returns whether its arrow was used.
pub fn class_row(ui: &mut Ui, height: f32, d: &Document, (class, count): (usize, usize), (open, selected): (bool, bool), actions: &mut Vec<Action>) -> bool {
    let g = &d.view.groups[class];
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let room = egui::vec2(ARROW, height);
        let (rect, arrow) = ui.allocate_exact_size(room, Sense::click());
        if count > 0 {
            let color = if arrow.hovered() { ui.visuals().strong_text_color() } else { ui.visuals().text_color() };
            let (c, s) = (rect.center(), 3.5);
            let points = if open { [(-s, -s / 2.0), (s, -s / 2.0), (0.0, s)] } else { [(-s / 2.0, -s), (s, 0.0), (-s / 2.0, s)] };
            let points = points.map(|(x, y)| c + egui::vec2(x, y)).to_vec();
            ui.painter().add(egui::Shape::convex_polygon(points, color, egui::Stroke::NONE));
        }
        let answer = left(ui, height, egui::Button::selectable(selected, RichText::new(&g.name).monospace().strong()).truncate());
        if answer.on_hover_text(format!("{}\n{count} functions. A click shows it whole.", g.name)).clicked() {
            actions.push(Action::Go(Page::Class(class), None));
        }
        arrow.clicked() && count > 0
    })
    .inner
}

/// The name of a function under its class.
fn inside_class(d: &Document, function: usize) -> &str {
    let name = &d.view.functions[function].name;
    let short = d.class_of(function).map_or("", |c| &d.view.groups[c].short);
    let own = name.strip_prefix(short).and_then(|n| n.strip_prefix(if d.view.managed { '.' } else { '_' }));
    match own.unwrap_or(name) {
        "" => name,
        ".ctor" => "constructor",
        ".cctor" => "static constructor",
        own => own,
    }
}

pub fn function_row(ui: &mut Ui, height: f32, d: &Document, (f, inside): (usize, bool), (selected, project): (bool, &Project), actions: &mut Vec<Action>) {
    let function = &d.view.functions[f];
    let mut name = RichText::new(if inside { inside_class(d, f) } else { &function.name }).monospace();
    if !function.own {
        name = name.weak();
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        // Programs without classes keep all the width for the names.
        if !d.view.groups.is_empty() {
            ui.add_space(if inside { 2.0 * ARROW } else { ARROW });
        }
        let answer = left(ui, height, egui::Button::selectable(selected, name).truncate());
        answer.context_menu(|ui| {
            let word = Some(Word { text: function.name.clone(), member: false }).filter(|_| !d.view.managed);
            menu(ui, wishes(d, Page::Function(f), 0, word.as_ref(), project), d.view.managed, &function.name, actions);
        });
        if answer.on_hover_text(format!("{}\n0x{:x}, found by: {}", function.name, function.addr, function.found)).clicked() {
            actions.push(Action::Go(Page::Function(f), None));
        }
    });
}
