//! Where a program goes when something is thrown. Compilers describe it in
//! tables, since nothing in the normal code leads there.

/// Calls that go to the same place when they throw.
#[derive(Debug, Clone, Default)]
pub struct Region {
    /// Addresses of the last byte of these calls.
    pub start: u64,
    pub end: u64,
    /// In the order in which the program tries them.
    pub catches: Vec<Catch>,
    /// Code that destroys objects, when it comes before any catch or without one.
    pub cleaning: Option<u64>,
}

/// One type that is caught.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Catch {
    /// The type, as the author wrote it. Nothing for all of them.
    pub what: Option<String>,
    pub place: Start,
}

/// How the code of a catch starts.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Start {
    /// Several catches can start at the same address: this number chooses.
    Shared { address: u64, number: u64 },
    /// A function that uses the variables of the one around it. `object` tells
    /// where they have what is caught, and `copied` whether it is a copy.
    /// When it gives a number, `next` are the places where the function can go on.
    Apart { address: u64, object: Option<i64>, copied: bool, next: Vec<u64> },
}

/// Where the code goes from one call when something is thrown and caught.
#[derive(Debug, Clone, PartialEq)]
pub struct Way {
    pub catch: Catch,
    /// The code of the `catch`.
    pub start: u64,
    /// Instructions between the place in the tables and this code.
    pub path: Vec<u64>,
}

/// What a program says about its exceptions.
#[derive(Debug, Clone, Default)]
pub struct Exceptions {
    /// In the order of their addresses.
    pub regions: Vec<Region>,
    /// Functions that only destroy objects before an exception goes on.
    pub cleaners: Vec<u64>,
}

impl Exceptions {
    /// What happens when a call throws, by the address after it.
    pub fn after(&self, next: u64) -> Option<&Region> {
        let at = next.wrapping_sub(1);
        let i = self.regions.partition_point(|r| r.start <= at);
        // Regions of the same function do not cover each other.
        self.regions[..i].last().filter(|r| at < r.end)
    }
}

/// What a function of the runtime does about exceptions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Gives the object that was caught, at the start of a catch.
    Begin,
    End,
    /// Gives memory for an object to throw.
    Prepare,
    /// Throws the object of its first argument.
    Throw,
    /// Throws again what was caught.
    Again,
    /// Goes on after the cleaning.
    Resume,
}
