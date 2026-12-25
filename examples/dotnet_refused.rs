// Development aid: says why the lambdas, `yield` or `await` of some methods
// were not put back in the source.
//
// cargo run --example dotnet_refused -- FILE.dll...
use bgh::dotnet::Assembly;

fn main() {
    for path in std::env::args().skip(1) {
        let bytes = std::fs::read(&path).expect("readable file");
        let Ok(image) = bgh::image::Image::load(&bytes) else { continue };
        let Ok(a) = Assembly::load(&image) else { continue };
        for (method, why) in bgh::packs::refused(&a) {
            let m = &a.methods[method];
            println!("{why}: {}.{} at {:#x}", a.types[m.owner].name, m.name, a.body(method).map_or(0, |b| b.addr));
        }
    }
}
