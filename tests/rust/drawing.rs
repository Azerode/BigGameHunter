use std::fmt;
use std::hint::black_box;

/// What a drawing goes to. Which one is only known when the program runs.
pub trait Canvas {
    fn put(&mut self, text: &str) -> bool;
    fn scale(&self) -> f64;
}

pub struct Screen {
    lines: u32,
}

pub struct Paper {
    text: String,
    zoom: f64,
}

impl Canvas for Screen {
    fn put(&mut self, text: &str) -> bool {
        self.lines += 1;
        println!("{} {text}", self.lines);
        true
    }
    fn scale(&self) -> f64 {
        f64::from(self.lines) * 0.5
    }
}

impl Canvas for Paper {
    fn put(&mut self, text: &str) -> bool {
        self.text.push_str(text);
        self.text.len() < 100
    }
    fn scale(&self) -> f64 {
        self.zoom
    }
}

pub enum Order {
    Move(i32, i32),
    Line(i32),
    Title(String),
    Clear,
    Repeat(u8),
    Stop,
}

impl fmt::Display for Order {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Order::Stop => f.write_str("the end"),
            Order::Move(x, y) => write!(f, "moves by {x} and {y}"),
            _ => write!(f, "draws"),
        }
    }
}

/// The compiler knows that there are only six orders, and does not check it.
#[inline(never)]
fn draw(canvas: &mut dyn Canvas, order: &Order) -> bool {
    match order {
        Order::Move(x, y) => canvas.put(&format!("move {x} {y}")),
        Order::Line(n) => canvas.put(&format!("line {n}")),
        Order::Title(t) => canvas.put(t),
        Order::Clear => canvas.put("clear"),
        Order::Repeat(n) => (0..*n).all(|_| canvas.put("again")),
        Order::Stop => canvas.put("stop"),
    }
}

#[inline(never)]
fn width(canvas: &dyn Canvas) -> f64 {
    canvas.scale() * 72.0
}

/// Texts of 16 letters and more, and shorter ones.
#[inline(never)]
fn price(paper: &str) -> u32 {
    match paper {
        "black and white." => 3,
        "book" => 5,
        "photographic paper" => 12,
        _ => 1,
    }
}

fn main() {
    let count = std::env::args().count() as i32;
    let mut canvases: Vec<Box<dyn Canvas>> = vec![Box::new(Screen { lines: 0 }), Box::new(Paper { text: String::new(), zoom: 2.0 })];
    let orders = black_box(vec![Order::Move(count, 2), Order::Line(3), Order::Title("title".into()), Order::Clear, Order::Repeat(2), Order::Stop]);
    for canvas in &mut canvases {
        for order in &orders {
            if !draw(canvas.as_mut(), order) {
                println!("{order}");
            }
        }
        println!("width {}", width(canvas.as_ref()));
    }
    println!("price {}", price(black_box("book")));
    if count > 100 {
        panic!("too many words");
    }
}
