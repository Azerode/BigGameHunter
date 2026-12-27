use std::collections::HashMap;
use std::fmt;

#[derive(Debug, Clone)]
pub struct Item {
    name: String,
    price: u32,
    tags: Vec<String>,
}

#[derive(Debug)]
pub enum Problem {
    Empty,
    TooDear { name: String, price: u32 },
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Problem::Empty => write!(f, "empty list"),
            Problem::TooDear { name, price } => write!(f, "{name} costs {price}"),
        }
    }
}

pub trait Shape {
    fn area(&self) -> f64;
    fn name(&self) -> String;
}

pub struct Square {
    side: f64,
}

pub struct Circle {
    radius: f64,
}

impl Shape for Square {
    fn area(&self) -> f64 {
        self.side * self.side
    }
    fn name(&self) -> String {
        "square".to_string()
    }
}

impl Shape for Circle {
    fn area(&self) -> f64 {
        self.radius * self.radius * std::f64::consts::PI
    }
    fn name(&self) -> String {
        "circle".to_string()
    }
}

#[inline(never)]
fn total(items: &[Item], limit: u32) -> Result<u32, Problem> {
    if items.is_empty() {
        return Err(Problem::Empty);
    }
    let mut sum = 0;
    for item in items {
        if item.price > limit {
            return Err(Problem::TooDear { name: item.name.clone(), price: item.price });
        }
        sum += item.price;
    }
    Ok(sum)
}

#[inline(never)]
fn describe(shape: &dyn Shape) -> String {
    format!("{}: {:.2}", shape.name(), shape.area())
}

#[inline(never)]
fn count(words: &[&str]) -> HashMap<String, usize> {
    let mut out = HashMap::new();
    for w in words {
        *out.entry(w.to_lowercase()).or_insert(0) += 1;
    }
    out
}

#[inline(never)]
fn pick(list: &[u32], at: usize) -> u32 {
    list[at] + 1
}

mod store {
    #[inline(never)]
    pub fn find(names: &[String], wanted: &str) -> Option<usize> {
        names.iter().position(|n| n == wanted)
    }
}

fn main() {
    let items = vec![
        Item { name: "pen".into(), price: 3, tags: vec![] },
        Item { name: "book".into(), price: 12, tags: vec!["paper".into()] },
    ];
    match total(&items, 100) {
        Ok(n) => println!("total {n}"),
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    }
    let shapes: Vec<Box<dyn Shape>> = vec![Box::new(Square { side: 2.0 }), Box::new(Circle { radius: 1.0 })];
    for s in &shapes {
        println!("{}", describe(s.as_ref()));
    }
    let args: Vec<String> = std::env::args().collect();
    let words: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let mut found: Vec<_> = count(&words).into_iter().collect();
    found.sort();
    println!("{found:?}");
    println!("{:?} {}", store::find(&args, "go"), pick(&[7, 8, 9], args.len()));
    println!("{:?}", items[1].tags);
}
