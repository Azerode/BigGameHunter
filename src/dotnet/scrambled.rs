//! Programs whose names were scrambled on purpose.

use super::Assembly;

/// Types that tools add to the programs that they scramble.
const MARKS: &[(&str, &str)] = &[
    ("ConfusedByAttribute", "ConfuserEx"),
    ("DotfuscatorAttribute", "Dotfuscator"),
    ("PoweredByAttribute", "SmartAssembly"),
    ("BabelObfuscatorAttribute", "Babel Obfuscator"),
    ("BabelAttribute", "Babel Obfuscator"),
    ("CryptoObfuscator", "Crypto Obfuscator"),
    ("ObfuscatedByGoliath", "Goliath .NET Obfuscator"),
    ("YanoAttribute", "Yano"),
];

/// Whether nobody would have written a name.
fn odd(name: &str) -> bool {
    let name = name.split('`').next().unwrap_or(name);
    let strange = |c: char| c.is_control() || matches!(c, '\u{200b}'..='\u{206f}' | '\u{e000}'..='\u{f8ff}' | '\u{fff0}'..='\u{ffff}');
    name.chars().count() <= 2 || name.chars().any(strange)
}

impl Assembly<'_> {
    /// What to say about the names of the program, when a tool replaced them.
    pub fn scrambled(&self) -> Option<String> {
        /// A small program can have a few short names of its own.
        const ENOUGH: usize = 10;
        let marked = self.types.iter().find_map(|t| MARKS.iter().find(|m| m.0 == t.name));
        // The compiler makes names with these signs.
        let names: Vec<&str> = self.types.iter().map(|t| t.name.as_str()).filter(|n| !n.contains('<')).collect();
        let strange = names.iter().filter(|n| odd(n)).count();
        match marked {
            Some((_, tool)) => Some(format!("scrambled with {tool}")),
            None if names.len() >= ENOUGH && strange * 2 > names.len() => Some(format!("scrambled: {strange} of {} types have a name that nobody would choose", names.len())),
            None => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_nobody_chooses() {
        for name in ["a", "aB", "\u{200b}x\u{202e}", "a`1", "\u{1}\u{2}\u{3}"] {
            assert!(odd(name), "{name:?}");
        }
        for name in ["Dog", "Été", "Program", "Map`2", "名前空間"] {
            assert!(!odd(name), "{name:?}");
        }
    }
}
