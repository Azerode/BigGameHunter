//! Writes the description of a window as the compiler of XAML does. No compiler
//! of XAML works everywhere.

pub struct Writer(Vec<u8>);

fn text(t: &str) -> Vec<u8> {
    [&[t.len() as u8][..], t.as_bytes()].concat()
}

fn short(n: i16) -> [u8; 2] {
    n.to_le_bytes()
}

impl Writer {
    fn new() -> Writer {
        let name: Vec<u8> = "MSBAML".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let versions = [0u8, 0, 96, 0].repeat(3);
        Writer([&12u32.to_le_bytes()[..], &name, &versions, &[1, 0, 255, 255, 255, 255, 0]].concat())
    }

    /// A record whose size is fixed.
    fn put(&mut self, kind: u8, parts: &[&[u8]]) -> &mut Writer {
        self.0.push(kind);
        parts.iter().for_each(|p| self.0.extend_from_slice(p));
        self
    }

    /// A record that starts with its size.
    fn sized(&mut self, kind: u8, parts: &[&[u8]]) -> &mut Writer {
        let all = parts.concat();
        assert!(all.len() < 127);
        self.put(kind, &[&[all.len() as u8 + 1], &all])
    }

    fn start(&mut self, ty: i16) -> &mut Writer {
        self.put(3, &[&short(ty), &[0]])
    }

    fn end(&mut self) -> &mut Writer {
        self.put(4, &[])
    }

    fn property(&mut self, id: i16, value: &str) -> &mut Writer {
        self.sized(36, &[&short(id), &text(value), &short(-1)])
    }

    fn connection(&mut self, id: u32) -> &mut Writer {
        self.put(45, &[&id.to_le_bytes()])
    }

    fn type_info(&mut self, id: i16, name: &str) -> &mut Writer {
        self.sized(29, &[&short(id), &short(0), &text(name)])
    }

    fn attribute(&mut self, id: i16, owner: i16, name: &str) -> &mut Writer {
        self.sized(31, &[&short(id), &short(owner), &[0], &text(name)])
    }

    fn string(&mut self, id: i16, value: &str) -> &mut Writer {
        self.sized(32, &[&short(id), &text(value)])
    }
}

/// The place of a word in the list of names that WPF has numbers for.
fn number(list: &str, name: &str) -> i16 {
    let all = include_str!("../../src/dotnet/known.txt");
    let section = all.split(&format!("[{list}]")).nth(1).unwrap().split('[').next().unwrap();
    -(section.split_whitespace().position(|w| w == name).unwrap_or_else(|| panic!("no {name}")) as i16 + 1)
}

/// The window of `tests/dotnet/Markup.cs`.
pub fn window() -> Vec<u8> {
    let ty = |name: &str| number("types", name);
    let of = |name: &str| number("properties", name);
    let mut w = Writer::new();
    w.type_info(0, "Notes.MainWindow").start(0).connection(1);
    w.attribute(0, ty("Window"), "Title").property(0, "My \"notes\"");
    w.attribute(1, ty("FrameworkElement"), "Name");
    // Resources, whose keys come before the values.
    w.attribute(2, ty("FrameworkElement"), "Resources").put(13, &[&short(2)]);
    w.attribute(10, ty("SolidColorBrush"), "Color");
    w.attribute(3, ty("Style"), "TargetType").attribute(4, ty("Setter"), "Value").attribute(11, ty("Setter"), "Property");
    w.string(0, "Accent").string(1, "Row");
    w.put(37, &[&0u32.to_le_bytes()]);
    w.sized(38, &[&short(0), &0u32.to_le_bytes(), &[1, 0]]);
    let mut accent = Writer(Vec::new());
    accent.start(ty("SolidColorBrush")).sized(6, &[&short(10), &short(744), &[1], &0xffff_0000u32.to_le_bytes()]).end();
    w.sized(38, &[&short(1), &(accent.0.len() as u32).to_le_bytes(), &[1, 0]]);
    // The style of a row uses the first resource by number.
    w.put(55, &[&[0], &short(0)]);
    w.0.append(&mut accent.0);
    w.start(ty("Style")).connection(5).put(34, &[&short(3), &short(ty("Button"))]);
    w.start(ty("Setter")).sized(6, &[&short(11), &short(137), &short(of("Control.Background"))]);
    w.put(56, &[&short(4), &short(0)]).end().end().put(14, &[]);
    // What the window shows.
    w.start(ty("Grid"));
    w.start(ty("Menu")).start(ty("MenuItem")).attribute(5, ty("HeaderedItemsControl"), "Header").property(5, "_File");
    w.start(ty("MenuItem")).connection(2).property(5, "_Open").end().end().end();
    w.start(ty("Button")).connection(3).property(1, "more").attribute(6, ty("Grid"), "Row").property(6, "1");
    w.sized(6, &[&short(of("UIElement.Visibility")), &short(195), &2u32.to_le_bytes()]);
    // `Content="{Binding Path, Mode=OneWay}"`
    w.put(7, &[&short(of("ContentControl.Content"))]).start(ty("Binding"));
    w.put(42, &[]).sized(16, &[&text("Path")]).put(43, &[]);
    w.attribute(7, ty("Binding"), "Mode").property(7, "OneWay").end().put(8, &[]).end();
    w.start(ty("TextBox")).connection(4).property(1, "text");
    w.attribute(8, ty("Control"), "Foreground").string(2, "Colour").put(35, &[&short(8), &short(189), &short(2)]);
    w.attribute(9, ty("Control"), "Background").put(35, &[&short(9), &short(602), &short(-(28 + 232))]).end();
    w.start(ty("TextBlock")).sized(16, &[&text("Some   words")]).end();
    w.end().end().put(2, &[]);
    w.0
}

/// A list of resources, in the format of `ResourceWriter`.
pub fn resources(files: &[(&str, Vec<u8>)], texts: &[(&str, &str)]) -> Vec<u8> {
    let long = |n: usize| (n as u32).to_le_bytes();
    let (mut names, mut places, mut data) = (Vec::new(), Vec::new(), Vec::new());
    let files = files.iter().map(|(name, bytes)| (*name, [&[0x21][..], &long(bytes.len()), bytes].concat()));
    let texts = texts.iter().map(|(name, value)| (*name, [&[1][..], &text(value)].concat()));
    let all: Vec<(&str, Vec<u8>)> = files.chain(texts).collect();
    for (name, value) in &all {
        let units: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
        places.extend(long(names.len()));
        names.extend([&[units.len() as u8][..], &units, &long(data.len())].concat());
        data.extend(value);
    }
    let mut out = [&0xbeef_caceu32.to_le_bytes()[..], &long(1), &long(0), &long(2), &long(all.len()), &long(0)].concat();
    out.resize(out.len().next_multiple_of(8), b'P');
    // Numbers made from the names, which are not read.
    out.extend(vec![0; 4 * all.len()]);
    out.extend(places);
    let start = out.len() + 4 + names.len();
    [out, long(start).to_vec(), names, data].concat()
}
