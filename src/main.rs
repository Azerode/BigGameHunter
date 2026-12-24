fn main() {
    let bytes = std::fs::read(std::env::args().nth(1).unwrap()).unwrap();
    let run = move || {
        let p = bgh::model::Program::analyse(bgh::image::Image::load(&bytes).unwrap());
        for f in bgh::decompile::decompile(&p, None).files {
            println!("{}", f.text);
        }
    };
    std::thread::Builder::new().stack_size(1 << 28).spawn(run).unwrap().join().unwrap();
}
