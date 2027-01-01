//! The controls and the libraries that other makers wrote: the most common ones,
//! and those whose files the user has.

use super::members;
use super::reader::Reader;
use crate::image::Image;
use crate::objects::Objects;
use crate::outline::Control;
use crate::typelib::{Id, Library};
use std::collections::{BTreeSet, HashSet};
use std::sync::OnceLock;

const COMMON: &str = include_str!("libraries.txt");
/// The library that the others take fonts and pictures from.
const BASE: &str = "stdole";

/// Members that the container gives to every control, whoever made it, and
/// those whose number Windows decided. The numbers of the first ones were
/// checked with real programs.
const SHARED: &[(i32, &str)] = &[
    (0x8001_0003_u32 as i32, "Left"),
    (0x8001_0004_u32 as i32, "Top"),
    (0x8001_0005_u32 as i32, "Width"),
    (0x8001_0006_u32 as i32, "Height"),
    (0x8001_0007_u32 as i32, "Visible"),
    (0x8001_1002_u32 as i32, "Move"),
    (-4, "_NewEnum"),
    (-501, "BackColor"),
    (-502, "BackStyle"),
    (-503, "BorderColor"),
    (-504, "BorderStyle"),
    (-505, "BorderWidth"),
    (-507, "DrawMode"),
    (-508, "DrawStyle"),
    (-509, "DrawWidth"),
    (-510, "FillColor"),
    (-511, "FillStyle"),
    (-512, "Font"),
    (-513, "ForeColor"),
    (-514, "Enabled"),
    (-515, "hWnd"),
    (-516, "TabStop"),
    (-517, "Text"),
    (-518, "Caption"),
    (-520, "Appearance"),
    (-521, "MousePointer"),
    (-522, "MouseIcon"),
    (-523, "Picture"),
    (-525, "ReadyState"),
    (-550, "Refresh"),
    (-551, "DoClick"),
    (-552, "AboutBox"),
];

/// The ones that are methods.
const METHODS: &[&str] = &["Move", "_NewEnum", "Refresh", "DoClick", "AboutBox"];

fn common() -> &'static [Library] {
    static TABLE: OnceLock<Vec<Library>> = OnceLock::new();
    TABLE.get_or_init(|| Library::parse(COMMON).expect("a list of libraries"))
}

/// Adds the classes of the libraries that the program uses.
pub fn add(image: &Image, forms: &[Control], objects: &mut Objects) {
    objects.shared.extend(SHARED.iter().map(|(number, name)| (*number, (*name, METHODS.contains(name)))));
    // What the user gave is more complete.
    let all: Vec<&Library> = image.types.iter().chain(common()).collect();
    let wanted: HashSet<Id> = all.iter().flat_map(|l| &l.classes).map(|c| c.id).collect();
    let found = mentioned(image, &wanted);
    let mut kinds = BTreeSet::new();
    let mut waiting: Vec<&Control> = forms.iter().collect();
    while let Some(c) = waiting.pop() {
        waiting.extend(&c.children);
        kinds.extend(c.kind.split_once('.').map(|k| k.0));
    }
    let used = |l: &Library| l.name == BASE || kinds.contains(l.name.as_str()) || l.classes.iter().any(|c| found.contains(&c.id));
    objects.add(&all.into_iter().filter(|l| used(l)).collect::<Vec<_>>());
}

/// The controls that the program uses, each with the identifiers under which its
/// code knows them: that of the control, and one that the compiler made for this
/// program.
pub fn controls(r: &Reader, header: u64, objects: &mut Objects) {
    /// Places in the description of a control.
    const NAME: u64 = 0x2c;
    const IDENTIFIERS: [u64; 3] = [0x58, 0x68, 0x78];
    let Some(mut entry) = r.address(header + 0x50) else { return };
    for _ in 0..r.u16(header + 0x46).unwrap_or(0) {
        let (Some(size), Some(name)) = (r.u32(entry).filter(|s| *s > IDENTIFIERS[2]), r.u32(entry + NAME)) else { break };
        let ids: Vec<Id> = IDENTIFIERS.iter().filter_map(|at| r.image.bytes_at(entry + at).first_chunk().copied()).filter(|id| *id != [0; 16]).collect();
        if let Some(name) = Some(name).filter(|n| *n < size).and_then(|n| r.name_at(entry + n)) {
            let known = objects.kinds.get(&name).or_else(|| ids.iter().find_map(|id| objects.identifiers.get(id))).copied();
            let class = known.unwrap_or_else(|| members::class_named(objects, name.rsplit('.').next().unwrap_or_default()));
            objects.kinds.insert(name, class);
            for id in ids {
                objects.identifiers.entry(id).or_insert(class);
            }
        }
        entry += size;
    }
}

/// The identifiers that are somewhere in the program.
fn mentioned(image: &Image, wanted: &HashSet<Id>) -> HashSet<Id> {
    // Most places are excluded by two bytes, without a search.
    let mut starts = vec![false; 1 << 16];
    wanted.iter().for_each(|id| starts[usize::from(u16::from_le_bytes([id[0], id[1]]))] = true);
    let places = image.sections.iter().flat_map(|s| s.data.windows(16));
    let likely = places.filter(|w| starts[usize::from(u16::from_le_bytes([w[0], w[1]]))]);
    likely.filter_map(|w| wanted.get(w)).copied().collect()
}
