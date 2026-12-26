//! Which event each place of a table stands for.

use std::collections::HashMap;

const EVENTS: &str = include_str!("events.txt");

/// Controls of other makers start with places for the system and for the events
/// that every control has.
const EXTERNAL_START: usize = 9;
/// Other objects only have those for the system, which their size leaves out.
const OBJECT_START: usize = 4;

pub struct Events {
    parameters: HashMap<&'static str, usize>,
    /// By the start of the identifier of their events.
    controls: HashMap<u32, (&'static str, Vec<&'static str>)>,
    externals: HashMap<&'static str, Vec<&'static str>>,
}

/// What is known about the events of one control.
pub struct Source<'a> {
    events: &'a Events,
    names: &'a [&'static str],
    /// `CommandButton` and so on, for a control of the language itself.
    pub kind: Option<&'static str>,
    /// Several controls have this name, and the functions first receive which
    /// one it was.
    pub shared: bool,
    /// Place of the first event.
    start: usize,
}

impl Events {
    pub fn read() -> Events {
        let mut all = Events { parameters: HashMap::new(), controls: HashMap::new(), externals: HashMap::new() };
        for line in EVENTS.lines().filter(|l| !l.starts_with('#')) {
            let words: Vec<&'static str> = line.split_whitespace().collect();
            match words[..] {
                ["parameters", count, ref names @ ..] => {
                    let count = count.parse().expect("a number of parameters");
                    all.parameters.extend(names.iter().map(|n| (*n, count)));
                }
                ["control", name, id, ref names @ ..] => {
                    let id = u32::from_str_radix(id, 16).expect("an identifier");
                    all.controls.insert(id, (name, names.to_vec()));
                }
                ["external", name, ref names @ ..] => drop(all.externals.insert(name, names.to_vec())),
                _ => {}
            }
        }
        all
    }

    /// The events of a control, from their identifier or from the class of the control.
    pub fn of(&self, id: u32, class: Option<&str>) -> Source<'_> {
        for (id, shared) in [(id, false), (id.wrapping_sub(1), true)] {
            if let Some((kind, names)) = self.controls.get(&id) {
                return Source { events: self, names, kind: Some(kind), shared, start: 0 };
            }
        }
        match class {
            Some(c) => Source { events: self, names: self.externals.get(c).map_or(&[], Vec::as_slice), kind: None, shared: false, start: EXTERNAL_START },
            // An object that the code follows with `WithEvents`.
            None => Source { events: self, names: &[], kind: None, shared: false, start: OBJECT_START },
        }
    }
}

impl Source<'_> {
    /// The places to read in a table of this size.
    pub fn places(&self, size: usize) -> std::ops::Range<usize> {
        if self.start == OBJECT_START { self.start..self.start + size } else { self.start..size }
    }

    /// Name of the event at a place. `count` is the number of parameters of the
    /// function that answers it, which must agree.
    pub fn name(&self, place: usize, count: Option<usize>) -> String {
        let candidates = place.checked_sub(self.start).and_then(|i| self.names.get(i)).unwrap_or(&"?");
        let agrees = |name: &&str| *name != "?" && (count.is_none() || self.events.parameters.get(name).is_none_or(|p| Some(*p) == count));
        let mut found = candidates.split('|').filter(agrees);
        match (found.next(), found.next()) {
            (Some(name), None) => name.to_string(),
            _ => format!("event{place}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_number_of_parameters_must_agree() {
        let all = Events::read();
        let text = all.of(0x33ad_4ee2, None);
        assert_eq!((text.kind, text.shared), (Some("TextBox"), false));
        assert_eq!(text.name(4, Some(2)), "KeyDown");
        assert_eq!(text.name(4, None), "KeyDown");
        assert_eq!(text.name(4, Some(0)), "event4");
        assert_eq!(text.name(99, Some(0)), "event99");
        let group = all.of(0x33ad_4ee3, None);
        assert_eq!((group.shared, group.name(4, Some(2))), (true, "KeyDown".to_string()));
        let list = all.of(0x33ad_4f12, None);
        assert_eq!((list.name(12, Some(1)), list.name(12, None)), ("ItemCheck".to_string(), "event12".to_string()));
        let view = all.of(7, Some("MSComctlLib.ListView"));
        assert_eq!((view.name(12, Some(1)), view.name(14, Some(2))), ("ItemClick".to_string(), "KeyUp".to_string()));
    }

    #[test]
    fn every_event_has_a_number_of_parameters() {
        let all = Events::read();
        for name in all.controls.values().flat_map(|c| &c.1).chain(all.externals.values().flatten()).flat_map(|n| n.split('|')) {
            assert!(name == "?" || all.parameters.contains_key(name), "{name}");
        }
    }
}
