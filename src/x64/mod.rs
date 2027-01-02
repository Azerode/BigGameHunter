//! x64 and x86 instruction decoding and printing.

mod decode;
mod format;
mod vex;

pub use crate::machine::*;
pub use decode::decode;
pub use vex::Vex;

pub const RAX: u8 = 0;
pub const RCX: u8 = 1;
pub const RDX: u8 = 2;
pub const RBX: u8 = 3;
pub const RSP: u8 = 4;
pub const RBP: u8 = 5;
pub const RSI: u8 = 6;
pub const RDI: u8 = 7;
