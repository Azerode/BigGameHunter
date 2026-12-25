//! Text of the intermediate code, as `ildasm` and the documentation write it.

use super::code::{Insn, Op, Operand};
use super::given::Item;
use super::signature::{Signature, Type};
use super::{Assembly, Member};
use std::fmt::Write as _;

impl Assembly<'_> {
    pub fn show_type(&self, t: &Type) -> String {
        let simple = match t {
            Type::Void => "void",
            Type::Bool => "bool",
            Type::Char => "char",
            Type::I1 => "int8",
            Type::U1 => "uint8",
            Type::I2 => "int16",
            Type::U2 => "uint16",
            Type::I4 => "int32",
            Type::U4 => "uint32",
            Type::I8 => "int64",
            Type::U8 => "uint64",
            Type::R4 => "float32",
            Type::R8 => "float64",
            Type::I => "native int",
            Type::U => "native uint",
            Type::Text => "string",
            Type::Object | Type::Dynamic => "object",
            Type::Reference => "typedref",
            Type::Null => "null",
            Type::Unknown => "?",
            Type::Var(n) => return format!("!{n}"),
            Type::MethodVar(n) => return format!("!!{n}"),
            Type::Array(t, rank) => return format!("{}[{}]", self.show_type(t), ",".repeat(*rank as usize - 1)),
            Type::Ref(t) => return format!("{}&", self.show_type(t)),
            Type::Pointer(t) => return format!("{}*", self.show_type(t)),
            Type::Function(s) => return format!("method {}", self.show_signature("*", s)),
            Type::Named(id, args) => {
                let args: Vec<String> = args.iter().map(|a| self.show_type(a)).collect();
                let args = if args.is_empty() { String::new() } else { format!("<{}>", args.join(", ")) };
                return format!("{}{args}", self.type_title(*id));
            }
        };
        simple.to_string()
    }

    fn show_signature(&self, name: &str, s: &Signature) -> String {
        format!("{} {name}{}", self.show_type(&s.returns), self.show_params(s))
    }

    /// `(string, int32)`.
    pub fn show_params(&self, s: &Signature) -> String {
        let params: Vec<String> = s.params.iter().map(|p| self.show_type(p)).collect();
        format!("({})", params.join(", "))
    }

    pub fn show_member(&self, member: &Member) -> String {
        let owner = |t: &Type| if *t == Type::Unknown { String::new() } else { format!("{}::", self.show_type(t)) };
        match member {
            Member::Type(t) => self.show_type(t),
            Member::Field(f) => format!("{} {}{}", self.show_type(&f.ty), owner(&f.owner), f.own.map_or(f.name.as_str(), |i| self.item_name(Item::Field(i)))),
            Member::Method(m) => {
                let args: Vec<String> = m.args.iter().map(|a| self.show_type(a)).collect();
                let args = if args.is_empty() { String::new() } else { format!("<{}>", args.join(", ")) };
                self.show_signature(&format!("{}{}{args}", owner(&m.owner), m.own.map_or(m.name.as_str(), |i| self.method_name(i))), &m.signature)
            }
        }
    }

    /// The text that an instruction uses.
    pub fn string_of(&self, i: &Insn) -> Option<Vec<u16>> {
        if let Operand::Text(t) = i.operand { Some(self.tables.user_text(t)) } else { None }
    }

    /// One instruction. Jumps show the address where they lead.
    pub fn show(&self, start: u64, i: &Insn) -> String {
        let place = |at: u32| format!("0x{:x}", start + u64::from(at));
        let mut out = i.op.name().to_string();
        let _ = match &i.operand {
            Operand::None => Ok(()),
            Operand::Int(n) => write!(out, " {n}"),
            Operand::Float(n) => write!(out, " {n:?}"),
            Operand::Var(n) => write!(out, " {n}"),
            Operand::Jump(t) => write!(out, " {}", place(*t)),
            Operand::Jumps(t) => write!(out, " ({})", t.iter().map(|t| place(*t)).collect::<Vec<_>>().join(", ")),
            Operand::Text(t) => write!(out, " {:?}", String::from_utf16_lossy(&self.tables.user_text(*t))),
            Operand::Token(t) if i.op == Op::Calli => match self.standalone(*t) {
                Some(s) => write!(out, " {}", self.show_signature("*", &s)),
                None => write!(out, " 0x{t:08x}"),
            },
            Operand::Token(t) => match self.member(*t) {
                Some(m) => write!(out, " {}", self.show_member(&m)),
                None => write!(out, " 0x{t:08x}"),
            },
        };
        out
    }
}
