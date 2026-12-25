//! What the code of a .NET program puts together: menus, buttons, timers, web
//! addresses, and the methods that answer them. Each method is read once from
//! its first instruction to its last, following the values on the stack.

use super::code::{Body, Insn, Op, Operand, Protection};
use super::lift::Role;
use super::signature::Signature;
use super::{Assembly, FieldRef, Member, MethodRef, Type, TypeId};
use std::collections::BTreeMap;

/// Place of an object in the list.
pub type Id = usize;

#[derive(Debug, Clone, PartialEq)]
enum Value {
    Unknown,
    Object(Id),
    Text(String),
    Int(i64),
    /// A method of the program, alone or as the answer to something.
    Function(usize),
    /// A field of a library, such as the name of an event.
    Named(String),
}

/// Something that the code makes or receives. All the objects that a field
/// ever has are one.
#[derive(Debug, Clone, Default)]
pub struct Object {
    /// Full name of its type.
    pub kind: String,
    /// The type of the program that has the field, and the field or property.
    pub field: Option<(usize, String)>,
    /// The type whose code makes it.
    pub maker: usize,
    /// It is an object of this type of the program.
    pub own: Option<usize>,
    pub text: Option<String>,
    /// Number of its shortcut on the keyboard.
    pub keys: Option<i64>,
    pub parent: Option<Id>,
    pub answers: Vec<Answers>,
    /// What a list holds, for lists.
    items: Option<Vec<Id>>,
    /// The object that it turned out to be.
    same: Option<Id>,
}

/// A method that answers an event of an object.
#[derive(Debug, Clone, PartialEq)]
pub struct Answers {
    /// Empty for what a command does.
    pub event: String,
    pub method: usize,
}

/// A call that gives an address and the method that answers it.
#[derive(Debug, Clone, PartialEq)]
pub struct Mapped {
    /// `MapGet`.
    pub call: String,
    pub address: String,
    pub method: usize,
    pub maker: usize,
}

#[derive(Default)]
pub struct Setup {
    pub objects: Vec<Object>,
    pub mapped: Vec<Mapped>,
    /// The object of each field, and the one of each type.
    fields: BTreeMap<usize, Id>,
    /// The method that a field holds. Compilers keep there those without an
    /// object.
    methods: BTreeMap<usize, usize>,
    types: BTreeMap<usize, Id>,
}

/// Longest list of parents that is followed.
pub const DEEPEST: usize = 32;

/// Reads all the methods of a program.
pub fn setup(a: &Assembly) -> Setup {
    let mut out = Setup::default();
    for method in 0..a.methods.len() {
        if let Some(body) = a.body(method) {
            Reader { a, method, setup: &mut out, stack: Vec::new(), locals: BTreeMap::new() }.read(&body);
        }
    }
    out
}

impl Setup {
    /// The object that this one is now.
    pub fn find(&self, mut id: Id) -> Id {
        while let Some(next) = self.objects[id].same {
            id = next;
        }
        id
    }

    pub fn get(&self, id: Id) -> &Object {
        &self.objects[self.find(id)]
    }

    fn object(&mut self, id: Id) -> &mut Object {
        let id = self.find(id);
        &mut self.objects[id]
    }

    fn add(&mut self, object: Object) -> Id {
        self.objects.push(object);
        self.objects.len() - 1
    }

    /// Both are the same object from now on.
    fn join(&mut self, one: Id, other: Id) {
        let (one, other) = (self.find(one), self.find(other));
        if one == other {
            return;
        }
        let gone = std::mem::take(&mut self.objects[other]);
        self.objects[other].same = Some(one);
        let kept = &mut self.objects[one];
        // The type of what the code makes says more than that of the field.
        if !gone.kind.is_empty() {
            kept.kind = gone.kind;
        }
        kept.field = kept.field.take().or(gone.field);
        kept.own = kept.own.or(gone.own);
        kept.text = kept.text.take().or(gone.text);
        kept.keys = kept.keys.or(gone.keys);
        kept.parent = kept.parent.or(gone.parent);
        kept.answers.extend(gone.answers);
        kept.items = kept.items.take().or(gone.items);
    }

    fn of_type(&mut self, a: &Assembly, index: usize) -> Id {
        if let Some(id) = self.types.get(&index) {
            return *id;
        }
        let id = self.add(Object { kind: a.type_title(TypeId::Own(index)), own: Some(index), maker: index, ..Object::default() });
        self.types.insert(index, id);
        id
    }

    fn of_field(&mut self, a: &Assembly, index: usize) -> Id {
        if let Some(id) = self.fields.get(&index) {
            return *id;
        }
        let f = &a.fields[index];
        let name = f.name.strip_prefix('<').and_then(|n| n.split_once('>')).map_or(f.name.as_str(), |n| n.0);
        let id = self.add(Object { kind: kind(a, &f.ty), field: Some((f.owner, name.trim_start_matches('_').to_string())), maker: f.owner, ..Object::default() });
        self.fields.insert(index, id);
        id
    }

    fn put(&mut self, child: Id, parent: Id) {
        let (child, parent) = (self.find(child), self.find(parent));
        if child != parent {
            self.objects[child].parent = Some(parent);
        }
    }

    fn answer(&mut self, id: Id, event: &str, method: usize) {
        let new = Answers { event: event.to_string(), method };
        let all = &mut self.object(id).answers;
        if !all.contains(&new) {
            all.push(new);
        }
    }

    /// The objects that contain this one, the closest first.
    pub fn above(&self, id: Id) -> Vec<&Object> {
        let mut out = Vec::new();
        let mut next = self.get(id).parent;
        while let Some(id) = next.filter(|_| out.len() < DEEPEST) {
            let object = self.get(id);
            out.push(object);
            next = object.parent;
        }
        out
    }
}

/// Full name of a type, without what it is made for.
fn kind(a: &Assembly, ty: &Type) -> String {
    match ty {
        Type::Named(id, _) => a.type_title(*id),
        _ => String::new(),
    }
}

struct Reader<'s, 'a> {
    a: &'s Assembly<'a>,
    method: usize,
    setup: &'s mut Setup,
    stack: Vec<Value>,
    locals: BTreeMap<usize, Value>,
}

impl Reader<'_, '_> {
    fn read(&mut self, body: &Body) {
        // What the stack holds where a jump arrives.
        let mut waiting: BTreeMap<u32, Vec<Value>> = BTreeMap::new();
        for c in &body.clauses {
            if !matches!(c.kind, Protection::Finally | Protection::Fault) {
                waiting.insert(c.handler.0, vec![Value::Unknown]);
            }
            if let Protection::Filter(at) = c.kind {
                waiting.insert(at, vec![Value::Unknown]);
            }
        }
        let mut ended = false;
        for i in &body.code {
            let arrived = waiting.remove(&i.at);
            if ended {
                self.stack = arrived.unwrap_or_default();
            }
            self.step(i);
            let jumps = match &i.operand {
                Operand::Jump(to) => std::slice::from_ref(to),
                Operand::Jumps(all) => all,
                _ => &[],
            };
            for to in jumps.iter().filter(|to| **to > i.at) {
                waiting.entry(*to).or_insert_with(|| self.stack.clone());
            }
            ended = i.op.ends();
        }
    }

    fn pop(&mut self) -> Value {
        self.stack.pop().unwrap_or(Value::Unknown)
    }

    fn take(&mut self, count: usize) -> Vec<Value> {
        let mut out: Vec<Value> = (0..count).map(|_| self.pop()).collect();
        out.reverse();
        out
    }

    fn owner(&self) -> usize {
        self.a.methods[self.method].owner
    }

    fn make(&mut self, ty: &Type) -> Id {
        let maker = self.owner();
        self.setup.add(Object { kind: kind(self.a, ty), maker, ..Object::default() })
    }

    fn step(&mut self, i: &Insn) {
        use Op::*;
        let var = if let Operand::Var(n) = i.operand { usize::from(n) } else { 0 };
        let member = || if let Operand::Token(t) = i.operand { self.a.member(t) } else { None };
        match i.op {
            Ldarg0 if self.a.methods[self.method].signature.instance => {
                let owner = self.owner();
                let id = self.setup.of_type(self.a, owner);
                self.stack.push(Value::Object(id));
            }
            Ldarg0 | Ldarg1 | Ldarg2 | Ldarg3 | LdargS | Ldarg | LdargaS | Ldarga | Sizeof | Arglist | LdcR4 | LdcR8 | Ldnull | Ldtoken => self.stack.push(Value::Unknown),
            Ldloc0 | Ldloc1 | Ldloc2 | Ldloc3 => self.load(i.op as usize - Ldloc0 as usize),
            LdlocS | Ldloc | LdlocaS | Ldloca => self.load(var),
            Stloc0 | Stloc1 | Stloc2 | Stloc3 => self.store(i.op as usize - Stloc0 as usize),
            StlocS | Stloc => self.store(var),
            LdcM1 | Ldc0 | Ldc1 | Ldc2 | Ldc3 | Ldc4 | Ldc5 | Ldc6 | Ldc7 | Ldc8 => self.stack.push(Value::Int(i.op as i64 - Ldc0 as i64)),
            LdcS | Ldc | LdcI8 => self.stack.push(if let Operand::Int(n) = i.operand { Value::Int(n) } else { Value::Unknown }),
            Ldstr => self.stack.push(self.a.string_of(i).map_or(Value::Unknown, |t| Value::Text(String::from_utf16_lossy(&t)))),
            Dup => {
                let top = self.stack.last().cloned().unwrap_or(Value::Unknown);
                self.stack.push(top);
            }
            Ldfld | Ldflda | Ldsfld | Ldsflda => {
                let field = member();
                if matches!(i.op, Ldfld | Ldflda) {
                    self.pop();
                }
                let value = self.field(field);
                self.stack.push(value);
            }
            Stfld | Stsfld => {
                let field = member();
                let value = self.pop();
                if i.op == Stfld {
                    self.pop();
                }
                let Some(Member::Field(FieldRef { own: Some(f), .. })) = field else { return };
                match value {
                    Value::Object(id) => self.keep(f, id),
                    Value::Function(m) => _ = self.setup.methods.insert(f, m),
                    _ => {}
                }
            }
            Ldftn | Ldvirtftn => {
                let method = member();
                if i.op == Ldvirtftn {
                    self.pop();
                }
                self.stack.push(match method {
                    Some(Member::Method(MethodRef { own: Some(m), .. })) => Value::Function(m),
                    _ => Value::Unknown,
                });
            }
            Newarr => {
                self.pop();
                let id = self.make(&Type::Unknown);
                self.setup.object(id).items = Some(Vec::new());
                self.stack.push(Value::Object(id));
            }
            StelemRef | Stelem | StelemI | StelemI1 | StelemI2 | StelemI4 | StelemI8 | StelemR4 | StelemR8 => {
                let all = self.take(3);
                if let (Value::Object(array), Value::Object(item)) = (&all[0], &all[2]) {
                    if let Some(items) = &mut self.setup.object(*array).items {
                        items.push(*item);
                    }
                }
            }
            Castclass | Isinst => {
                let Some(Member::Type(ty)) = member() else { return };
                if self.stack.last() == Some(&Value::Unknown) {
                    self.pop();
                    let id = self.make(&ty);
                    self.stack.push(Value::Object(id));
                }
            }
            Call | Callvirt | Newobj => match member() {
                Some(Member::Method(m)) => self.call(&m, i.op == Newobj),
                _ => self.stack.clear(),
            },
            Calli => {
                let signature = if let Operand::Token(t) = i.operand { self.a.standalone(t) } else { None };
                let Some(Signature { params, returns, instance, .. }) = signature else { return self.stack.clear() };
                self.take(params.len() + usize::from(instance) + 1);
                if returns != Type::Void {
                    self.stack.push(Value::Unknown);
                }
            }
            _ => self.other(i.op),
        }
    }

    /// The instructions that only matter for the number of values.
    fn other(&mut self, op: Op) {
        use Op::*;
        let (taken, given) = match op {
            Pop | Brfalse | BrfalseS | Brtrue | BrtrueS | Switch | StargS | Starg | Throw | Initobj | Endfilter => (1, 0),
            BeqS | BgeS | BgtS | BleS | BltS | BneUnS | BgeUnS | BgtUnS | BleUnS | BltUnS | Beq | Bge | Bgt | Ble | Blt | BneUn | BgeUn | BgtUn | BleUn | BltUn => (2, 0),
            StindRef | StindI1 | StindI2 | StindI4 | StindI8 | StindR4 | StindR8 | StindI | Stobj | Cpobj => (2, 0),
            Cpblk | Initblk => (3, 0),
            Add | Sub | Mul | Div | DivUn | Rem | RemUn | And | Or | Xor | Shl | Shr | ShrUn | Ceq | Cgt | CgtUn | Clt | CltUn => (2, 1),
            AddOvf | AddOvfUn | MulOvf | MulOvfUn | SubOvf | SubOvfUn => (2, 1),
            Ldelema | LdelemI1 | LdelemU1 | LdelemI2 | LdelemU2 | LdelemI4 | LdelemU4 | LdelemI8 | LdelemI | LdelemR4 | LdelemR8 | LdelemRef | Ldelem => (2, 1),
            // What is behind an address, or in an object, is the same thing.
            LdindRef | Ldobj | Box | Unbox | UnboxAny => (0, 0),
            Neg | Not | Ldlen | Localloc | Ckfinite | Mkrefany | Refanyval | Refanytype => (1, 1),
            LdindI1 | LdindU1 | LdindI2 | LdindU2 | LdindI4 | LdindU4 | LdindI8 | LdindI | LdindR4 | LdindR8 => (1, 1),
            // Numbers stay what they are for all that matters here, and the
            // others have nothing on the stack.
            _ => (0, 0),
        };
        self.take(taken);
        self.stack.extend((0..given).map(|_| Value::Unknown));
    }

    fn load(&mut self, local: usize) {
        self.stack.push(self.locals.get(&local).cloned().unwrap_or(Value::Unknown));
    }

    fn store(&mut self, local: usize) {
        let value = self.pop();
        self.locals.insert(local, value);
    }

    fn field(&mut self, field: Option<Member>) -> Value {
        match field {
            Some(Member::Field(FieldRef { own: Some(f), .. })) => match self.setup.methods.get(&f) {
                Some(m) => Value::Function(*m),
                None => Value::Object(self.setup.of_field(self.a, f)),
            },
            Some(Member::Field(f)) => Value::Named(f.name),
            _ => Value::Unknown,
        }
    }

    fn keep(&mut self, field: usize, id: Id) {
        let place = self.setup.of_field(self.a, field);
        self.setup.join(place, id);
    }

    /// The field behind a property of the program.
    fn behind(&self, method: usize, name: &str) -> Option<usize> {
        let names = [format!("<{name}>k__BackingField"), format!("_{name}")];
        let mut fields = self.a.types[self.a.methods[method].owner].fields.clone();
        fields.find(|f| names.iter().any(|n| n.eq_ignore_ascii_case(&self.a.fields[*f].name)))
    }

    fn call(&mut self, m: &MethodRef, new: bool) {
        let args = self.take(m.signature.params.len());
        let object = if m.signature.instance && !new { self.pop() } else { Value::Unknown };
        let given = if new { self.created(m, &args) } else { self.called(m, &object, &args) };
        if new || m.signature.returns != Type::Void {
            self.stack.push(given);
        }
    }

    /// A new object, with what its constructor receives.
    fn created(&mut self, m: &MethodRef, args: &[Value]) -> Value {
        // Delegates are the method that they call.
        if let [_, Value::Function(f)] = args {
            return Value::Function(*f);
        }
        let id = self.make(&m.owner);
        self.receive(id, args);
        Value::Object(id)
    }

    /// What constructors, and methods that make an item, do with arguments.
    fn receive(&mut self, id: Id, args: &[Value]) {
        for arg in args {
            match arg {
                Value::Text(t) if self.setup.object(id).text.is_none() => self.setup.object(id).text = Some(t.clone()),
                Value::Function(f) => {
                    let event = if self.setup.get(id).kind.ends_with("Timer") { "Tick" } else { "Click" };
                    let command = self.setup.get(id).kind.contains("Command");
                    self.setup.answer(id, if command { "" } else { event }, *f);
                }
                Value::Object(items) => self.contain(id, *items),
                Value::Int(n) if self.setup.get(id).kind.ends_with("MenuItem") => self.setup.object(id).keys = Some(*n),
                _ => {}
            }
        }
    }

    /// Puts an object, or those of a list, in another one.
    fn contain(&mut self, parent: Id, given: Id) {
        match self.setup.object(given).items.take() {
            Some(items) => items.into_iter().for_each(|i| self.setup.put(i, parent)),
            None => self.setup.put(given, parent),
        }
    }

    fn called(&mut self, m: &MethodRef, object: &Value, args: &[Value]) -> Value {
        let property = self.a.property_of(m);
        if let (Some(own), Some((name, role))) = (m.own, &property) {
            let Some(field) = self.behind(own, name) else { return Value::Unknown };
            return match (role, args) {
                (Role::Get, []) => Value::Object(self.setup.of_field(self.a, field)),
                (Role::Set, [Value::Object(id)]) => {
                    self.keep(field, *id);
                    Value::Unknown
                }
                _ => Value::Unknown,
            };
        }
        if m.own.is_some() {
            return Value::Unknown;
        }
        if m.name.starts_with("Map") {
            let text = args.iter().find_map(|a| if let Value::Text(t) = a { Some(t.clone()) } else { None });
            let method = args.iter().find_map(|a| if let Value::Function(f) = a { Some(*f) } else { None });
            if let (Some(address), Some(method)) = (text, method) {
                let maker = self.owner();
                self.setup.mapped.push(Mapped { call: m.name.clone(), address, method, maker });
            }
        }
        let id = match object {
            Value::Object(id) => *id,
            // Something that nothing tells apart from others can still have an
            // answer.
            _ if args.iter().any(|a| matches!(a, Value::Function(_))) => self.make(&m.owner),
            _ => return Value::Unknown,
        };
        match (property.as_ref().map(|p| (p.0.as_str(), p.1)), args) {
            (Some((event, Role::Add)), [Value::Function(f)]) => self.setup.answer(id, event, *f),
            (Some(("Text" | "Header" | "Content" | "Title", Role::Set)), [Value::Text(t)]) => self.setup.object(id).text = Some(t.clone()),
            (Some(("ShortcutKeys" | "Shortcut", Role::Set)), [Value::Int(n)]) => self.setup.object(id).keys = Some(*n),
            // A list of what is in an object stands for it.
            (Some(("Items" | "DropDownItems" | "MenuItems" | "Controls" | "Children", Role::Get)), []) => return Value::Object(id),
            (None, [Value::Named(event), Value::Function(f), ..]) if m.name == "AddHandler" => self.setup.answer(id, event.trim_end_matches("Event"), *f),
            (None, [Value::Object(item), ..]) if ["Add", "AddRange"].contains(&m.name.as_str()) => self.contain(id, *item),
            (None, [Value::Text(_), ..]) if m.name == "Add" => {
                let item = self.make(&m.signature.returns);
                self.receive(item, args);
                self.setup.put(item, id);
                return Value::Object(item);
            }
            _ => {}
        }
        Value::Unknown
    }
}
