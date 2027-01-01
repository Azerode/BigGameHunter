//! A small type library, as the file of a control has one. No free tool that
//! every machine has makes them, so this writes one by hand.

/// Identifier of the interface of the class `Gauge`, as the file keeps it.
pub const GAUGE: [u32; 4] = [0x5ca1_ab1e, 0x4c4c_1111, 0x2222_9a9a, 0x3333_4444];

/// What has the type of an integer, and what tells whether a member worked.
const INT: u32 = 0x8000_0003;
const STATUS: u32 = 0x8019_0019;
/// What a member does.
const CALL: u32 = 1;
const GET: u32 = 2;
const PUT: u32 = 4;
/// Marks a parameter that receives the result.
const RESULT: u32 = 8 | 2;

/// Words, at the end of some bytes.
fn words(out: &mut Vec<u8>, values: &[u32]) {
    out.extend(values.iter().flat_map(|v| v.to_le_bytes()));
}

/// Names follow each other. Gives the place of each one.
fn names(list: &[&str]) -> (Vec<u8>, Vec<u32>) {
    let (mut out, mut places) = (Vec::new(), Vec::new());
    for name in list {
        places.push(out.len() as u32);
        words(&mut out, &[u32::MAX, 0, name.len() as u32]);
        out.extend(name.bytes());
        out.resize(out.len().next_multiple_of(4), 0x57);
    }
    (out, places)
}

/// The library `Gauges` with one class:
///
/// ```text
/// property Level As Long
/// Sub Reset(Target As Gauge)
/// property Zero As Long, which only has a number: 7
/// ```
pub fn library() -> Vec<u8> {
    const TYPE: usize = 0x64;
    const TABLES: usize = 15;
    let (names, at) = names(&["Gauges", "IGauge", "Gauge", "Level", "Reset", "Zero"]);
    // A pointer to an integer, the interface itself, and a pointer to it.
    let mut composed = Vec::new();
    words(&mut composed, &[26, INT, 29, 0, 26, 8]);
    // Two identifiers, each with two words that say where it is used.
    let mut identifiers = Vec::new();
    words(&mut identifiers, &[GAUGE, [0; 4]].concat());
    words(&mut identifiers, &[0, 0]);
    // The class leads to its interface.
    let mut links = Vec::new();
    words(&mut links, &[0, 1, u32::MAX, u32::MAX]);

    let function = |place: u32, action: u32, parameter: [u32; 3]| [24 + 12, STATUS, 0, place, action << 3, 1, parameter[0], parameter[1], parameter[2]];
    let functions = [
        function(0x1c, GET, [0, u32::MAX, RESULT]),
        function(0x20, PUT, [INT, u32::MAX, 1]),
        function(0x24, CALL, [16, u32::MAX, 1]),
    ];
    let variable = [20, INT, 0, 0, 0];
    let mut members = Vec::new();
    words(&mut members, &[(36 * functions.len() + 20) as u32]);
    functions.iter().for_each(|f| words(&mut members, f));
    words(&mut members, &variable);
    words(&mut members, &[1, 1, 2, 7]);
    words(&mut members, &[at[3], at[3], at[4], at[5]]);

    let start = 0x54 + 4 * 2 + 16 * TABLES;
    let mut contents: [Vec<u8>; TABLES] = Default::default();
    contents[0] = vec![0; 2 * TYPE];
    (contents[3], contents[5], contents[7], contents[9]) = (links, identifiers, names, composed);
    let mut list = Vec::new();
    let mut place = start;
    for c in &contents {
        words(&mut list, &[place as u32, c.len() as u32, u32::MAX, 0xf]);
        place += c.len();
    }
    // The members are after the tables.
    let types = [
        // An interface that answers to numbers and has a table.
        vec![(0, 4), (4, place as u32), (0x18, 1 << 16 | 3), (0x2c, 0), (0x30, 0x40), (0x34, at[1]), (0x54, u32::MAX)],
        vec![(0, 5), (0x2c, u32::MAX), (0x34, at[2]), (0x4c, 1), (0x54, 0)],
    ];
    for (i, values) in types.iter().enumerate() {
        for (offset, value) in values {
            contents[0][i * TYPE + offset..][..4].copy_from_slice(&u32::to_le_bytes(*value));
        }
    }
    let mut out = vec![0; 0x54];
    out[..8].copy_from_slice(b"MSFT\x02\x00\x01\x00");
    out[0x20] = 2;
    out[0x38..0x3c].copy_from_slice(&at[0].to_le_bytes());
    words(&mut out, &[0, TYPE as u32]);
    out.extend(list);
    contents.iter().for_each(|c| out.extend(c));
    out.extend(members);
    out
}
