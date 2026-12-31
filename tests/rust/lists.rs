//! Lists and texts that a program makes, changes and reads.

use std::fmt::Write;

pub struct Item {
    name: String,
    price: u32,
    tags: Vec<u16>,
}

#[inline(never)]
fn numbers(list: &mut Vec<u32>, count: u32) {
    for i in 0..count {
        list.push(i * 3);
    }
}

#[inline(never)]
fn sum(list: &Vec<u32>) -> u32 {
    list.iter().sum()
}

#[inline(never)]
fn make(count: u32) -> Vec<u32> {
    let mut list = Vec::new();
    for i in 0..count {
        if i % 7 != 3 {
            list.push(i);
        }
    }
    list
}

#[inline(never)]
fn names(list: &mut Vec<String>, name: &str) {
    list.push(name.to_string());
    list.push(String::from("end"));
}

#[inline(never)]
fn join(list: &[String]) -> String {
    let mut out = String::new();
    for s in list {
        out.push_str(s);
        out.push(',');
    }
    out
}

#[inline(never)]
fn show(item: &Item) -> String {
    let mut out = format!("{} costs {}", item.name, item.price);
    for t in &item.tags {
        write!(out, " #{t}").unwrap();
    }
    out
}

/// The compiler writes these characters without a function that copies them.
#[inline(never)]
fn greet(out: &mut String, name: &str) {
    out.push_str("hi, ");
    out.push_str(name);
}

#[inline(never)]
fn item(name: &str, price: u32) -> Item {
    Item { name: name.to_owned(), price, tags: vec![1, 2, 3] }
}

#[inline(never)]
fn same(a: &String, b: &String) -> bool {
    a == b
}

#[inline(never)]
fn last(mut list: Vec<String>) -> Option<String> {
    list.pop()
}

fn main() {
    let mut list = make(20);
    numbers(&mut list, 5);
    println!("{} {}", list.len(), sum(&list));
    let mut words = Vec::new();
    names(&mut words, "one");
    println!("{}", join(&words));
    let i = item("pen", 3);
    println!("{}", show(&i));
    println!("{}", same(&words[0], &i.name));
    println!("{:?}", last(words));
    let mut text = String::new();
    greet(&mut text, &i.name);
    println!("{text}");
}
