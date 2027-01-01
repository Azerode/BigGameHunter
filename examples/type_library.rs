//! Writes the type libraries of `.ocx`, `.dll` and `.tlb` files as text, in the
//! form that `src/packs/vb6/libraries.txt` has:
//!
//! ```text
//! cargo run --example type_library -- mscomctl.ocx
//! ```

fn main() {
    for file in std::env::args().skip(1) {
        let bytes = std::fs::read(&file).expect("a file that can be read");
        bgh::typelib::read(&bytes).iter().for_each(|l| print!("{}", l.write()));
    }
}
