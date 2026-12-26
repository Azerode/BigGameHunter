//! Windows whose description is in a file of the program: which class each one
//! is, and the methods that answer its events. The compiler gives a number to
//! each element that has an answer, and writes a method, `Connect`, that
//! receives the number with the element.

use super::baml::{self, Element};
use super::code::{Body, Insn, Op, Operand};
use super::resources::{Entry, Lists};
use super::setup::{Id, Object, Setup};
use super::{Assembly, FieldRef, Member, MethodRef, TypeId};
use crate::outline::quoted;

pub struct Window {
    /// Its class.
    pub own: usize,
    root: Element,
    /// The methods that connect its elements to their answers.
    pub connect: Vec<usize>,
}

/// Instructions of `Connect` that are followed for one element.
const LONGEST: usize = 10_000;

/// All the windows of a program that have a description.
pub fn windows(a: &Assembly, lists: &Lists) -> Vec<Window> {
    let mut out: Vec<Window> = Vec::new();
    let files = lists.iter().filter(|l| l.0.ends_with(".g")).flat_map(|l| l.1).filter(|f| f.0.ends_with(".baml"));
    for (_, file) in files {
        let Entry::File(bytes) = file else { continue };
        let Some(root) = baml::read(bytes) else { continue };
        let Some(own) = (0..a.types.len()).find(|t| a.type_title(TypeId::Own(*t)).replace('+', ".") == root.kind.replace('+', ".")) else { continue };
        if out.iter().all(|w| w.own != own) {
            let connect = a.types[own].methods.clone().filter(|m| a.methods[*m].name.rsplit('.').next() == Some("Connect") && a.methods[*m].signature.params.len() == 2);
            out.push(Window { own, connect: connect.collect(), root });
        }
    }
    out
}

/// Adds the elements of a window to what the code puts together.
pub fn add(a: &Assembly, window: &Window, setup: &mut Setup) {
    let bodies: Vec<Body> = window.connect.iter().filter_map(|m| a.body(*m)).collect();
    let mut waiting: Vec<(&Element, Option<Id>)> = vec![(&window.root, None)];
    while let Some((element, parent)) = waiting.pop() {
        let mut properties = element.properties.clone();
        if let Some(text) = &element.text {
            properties.insert(0, ("Text".into(), quoted(text)));
        }
        let new = setup.add(Object { kind: element.kind.clone(), maker: window.own, text: element.shown().map(|t| on_screen(&t, &element.kind)), properties, described: true, ..Object::default() });
        let id = match parent {
            None => {
                let own = setup.of_type(a, window.own);
                setup.objects[new].kind.clear();
                setup.join(own, new);
                own
            }
            Some(parent) => {
                setup.put(new, parent);
                name(a, window.own, element, new, setup);
                new
            }
        };
        let answers = element.connection.iter().flat_map(|c| bodies.iter().flat_map(|b| answers(a, b, *c)));
        for (event, method) in answers.collect::<Vec<_>>() {
            setup.answer(id, &event, method);
        }
        waiting.extend(element.children.iter().rev().map(|c| (c, Some(id))));
    }
}

/// A text as the screen shows it: a line under a letter marks the key that does
/// the same.
fn on_screen(text: &str, kind: &str) -> String {
    if !["MenuItem", "Button", "RepeatButton", "ToggleButton", "RadioButton", "CheckBox", "Label", "TabItem", "GroupBox", "Expander"].contains(&baml::short(kind)) {
        return text.to_string();
    }
    let plain = text.replace("__", "\0");
    plain.replacen('_', "", 1).replace('\0', "_")
}

/// Gives an element its name, and what the code does with the field that has it.
fn name(a: &Assembly, own: usize, element: &Element, id: Id, setup: &mut Setup) {
    if element.name.is_empty() {
        return;
    }
    match a.types[own].fields.clone().find(|f| a.fields[*f].name == element.name) {
        Some(field) => {
            let place = setup.of_field(a, field);
            setup.join(place, id);
        }
        // The names inside a template have no field.
        None => setup.objects[id].field = Some((own, element.name.clone())),
    }
}

/// The events of the element that has a number, with the methods that answer.
fn answers(a: &Assembly, body: &Body, connection: i64) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    let (mut event, mut method) = (None, None);
    let mut state = State { connection, stack: Vec::new(), locals: [None; 4] };
    let mut next = 0;
    for _ in 0..LONGEST {
        let Some(i) = body.code.get(next) else { break };
        let member = if let Operand::Token(t) = i.operand { a.member(t) } else { None };
        match (i.op, member) {
            (Op::Ret | Op::Throw, _) => break,
            // The name of an event that is not one of the class.
            (Op::Ldsfld, Some(Member::Field(FieldRef { name, .. }))) => event = name.strip_suffix("Event").map(str::to_string),
            (Op::Ldftn | Op::Ldvirtftn, Some(Member::Method(MethodRef { own: Some(m), .. }))) => method = Some(m),
            (Op::Call | Op::Callvirt, Some(Member::Method(m))) => {
                let added = m.name.strip_prefix("add_").map(str::to_string);
                if added.is_some() || ["AddHandler", "set_Handler"].contains(&m.name.as_str()) {
                    out.extend(added.or(event.take()).zip(method.take()));
                }
            }
            _ => {}
        }
        next = match state.step(i) {
            Some(to) => match body.code.binary_search_by_key(&to, |i| i.at) {
                Ok(at) => at,
                Err(_) => break,
            },
            None => next + 1,
        };
    }
    out
}

/// Numbers that decide where the code goes. The rest is not known.
struct State {
    connection: i64,
    stack: Vec<Option<i64>>,
    locals: [Option<i64>; 4],
}

impl State {
    fn pop(&mut self) -> Option<i64> {
        self.stack.pop().flatten()
    }

    /// Runs an instruction, and gives the place where it jumps.
    fn step(&mut self, i: &Insn) -> Option<u32> {
        use Op::*;
        match i.op {
            Ldarg1 => self.stack.push(Some(self.connection)),
            LdcM1 | Ldc0 | Ldc1 | Ldc2 | Ldc3 | Ldc4 | Ldc5 | Ldc6 | Ldc7 | Ldc8 => self.stack.push(Some(i.op as i64 - Ldc0 as i64)),
            LdcS | Ldc => self.stack.push(if let Operand::Int(n) = i.operand { Some(n) } else { None }),
            Ldloc0 | Ldloc1 | Ldloc2 | Ldloc3 => self.stack.push(self.locals[i.op as usize - Ldloc0 as usize]),
            Stloc0 | Stloc1 | Stloc2 | Stloc3 => self.locals[i.op as usize - Stloc0 as usize] = self.pop(),
            Dup => self.stack.push(self.stack.last().copied().flatten()),
            Sub | Add | Ceq => {
                let (right, left) = (self.pop(), self.pop());
                let value = left.zip(right).map(|(l, r)| match i.op {
                    Sub => l.wrapping_sub(r),
                    Add => l.wrapping_add(r),
                    _ => i64::from(l == r),
                });
                self.stack.push(value);
            }
            Switch => {
                let value = self.pop()?;
                let Operand::Jumps(all) = &i.operand else { return None };
                return all.get(usize::try_from(value).ok()?).copied();
            }
            Br | BrS | Leave | LeaveS => return self.jump(i),
            Brtrue | BrtrueS | Brfalse | BrfalseS => {
                let value = self.pop()?;
                return self.jump(i).filter(|_| (value != 0) == matches!(i.op, Brtrue | BrtrueS));
            }
            Beq | BeqS | BneUn | BneUnS | Bgt | BgtS | Bge | BgeS | Blt | BltS | Ble | BleS => {
                let (right, left) = (self.pop(), self.pop());
                let (left, right) = left.zip(right)?;
                let goes = match i.op {
                    Beq | BeqS => left == right,
                    BneUn | BneUnS => left != right,
                    Bgt | BgtS => left > right,
                    Bge | BgeS => left >= right,
                    Blt | BltS => left < right,
                    _ => left <= right,
                };
                return self.jump(i).filter(|_| goes);
            }
            Nop => {}
            // What follows does not depend on the number.
            _ => self.stack.clear(),
        }
        None
    }

    fn jump(&self, i: &Insn) -> Option<u32> {
        if let Operand::Jump(to) = i.operand { Some(to) } else { None }
    }
}
