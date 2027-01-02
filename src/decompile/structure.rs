//! Rebuilds `if`, loops and `switch` from jumps.
//!
//! Every block is written exactly once, at the place its dominator gives it.
//! A jump that no structured statement can express becomes a `goto`, so the
//! result always has the behaviour of the original.

use super::graph::Dominators;
use super::ir::*;
use super::simplify::not;
use std::collections::{BTreeMap, BTreeSet};

/// Statements of C. The origins are those of the condition or of the result.
#[derive(Debug, Clone)]
pub enum Node {
    Stmt(Stmt),
    If(Expr, Vec<Node>, Vec<Node>, Origins),
    While(Expr, Vec<Node>, Origins),
    DoWhile(Vec<Node>, Expr, Origins),
    For(Option<Stmt>, Expr, Stmt, Vec<Node>, Origins),
    Loop(Vec<Node>),
    /// A loop that the runtime counts, from the call that starts it.
    Repeat(Box<Call>, Vec<Node>, Origins),
    Switch(Expr, Vec<Case>, Origins),
    /// What is protected, then what each `catch` receives and does.
    Try(Vec<Node>, Vec<Catch>),
    Break,
    Continue,
    Return(Option<Expr>, Origins),
    Goto(BlockId),
    Label(BlockId),
    /// The call before never returns. Only there while the blocks are put
    /// together.
    Stop,
}

#[derive(Debug, Clone)]
pub struct Case {
    pub values: Vec<i64>,
    pub default: bool,
    pub body: Vec<Node>,
}

#[derive(Debug, Clone)]
pub struct Catch {
    /// Its number in `Func::caught`.
    pub number: usize,
    /// The variable for what was caught.
    pub var: Option<VarId>,
    pub body: Vec<Node>,
}

/// Where `break` and `continue` lead at the current place.
#[derive(Clone, Copy)]
struct Place {
    on_break: Option<BlockId>,
    on_continue: Option<BlockId>,
}

struct Builder<'a> {
    func: &'a Func,
    dom: Dominators,
    /// Number of predecessors, without the jumps back to a loop start.
    forward: Vec<usize>,
    /// Blocks of the loop that starts at each block.
    loops: Vec<Option<BTreeSet<BlockId>>>,
    latches: Vec<Vec<BlockId>>,
    emitted: Vec<bool>,
    /// Blocks written after a loop, or as part of its header.
    deferred: BTreeSet<BlockId>,
    labels: BTreeSet<BlockId>,
    exits: &'a Exits,
}

/// Where chosen loops end, when the usual choice reads worse. Both blocks are
/// known by their address, which stays the same when blocks are copied.
pub type Exits = BTreeMap<u64, u64>;

/// Structures the function with the loop ends that need the fewest `goto`.
pub fn structure(func: &Func) -> Vec<Node> {
    let nodes = structure_with(func, &Exits::new());
    if count_gotos(&nodes) == 0 {
        return nodes;
    }
    structure_with(func, &choose_exits(&outline(func)).0)
}

/// A function with the same jumps, where the content of most statements is
/// gone: it needs as many `goto`, and is faster to copy and to structure.
pub fn outline(func: &Func) -> Func {
    let mut out = Func::new(func.addr, func.word);
    let copy = |b: &Block| {
        // The only statement of a block can move a loop forward.
        let matters = |s: &Stmt| b.stmts.len() == 1 || matches!(s, Stmt::Asm(..)) || super::tries::received(s).is_some();
        let stmt = |s: &Stmt| if matters(s) { s.clone() } else { Stmt::Eval(Expr::Const(0, 1), Origins::default()) };
        Block { addr: b.addr, phis: Vec::new(), stmts: b.stmts.iter().map(stmt).collect(), term: b.term.clone(), from: Origins::default() }
    };
    out.blocks = func.blocks.iter().map(copy).collect();
    out
}

/// The `goto` that a function needs with these loop ends.
pub fn gotos_with(func: &Func, exits: &Exits) -> usize {
    count_gotos(&all_nodes(&mut Builder::new(func, exits)))
}

/// Tries the other ends of each loop that has several. Also returns the number of
/// `goto` that are left.
pub fn choose_exits(func: &Func) -> (Exits, usize) {
    let mut exits = Exits::new();
    let mut best = gotos_with(func, &exits);
    if best == 0 {
        return (exits, best);
    }
    let mut attempts = 40_000 / (func.blocks.len() + 20);
    let loops = Builder::new(func, &exits).loops;
    for (h, body) in loops.iter().enumerate() {
        let Some(body) = body else { continue };
        let mut ends: Vec<BlockId> =
            body.iter().flat_map(|&b| func.blocks[b].term.targets()).filter(|t| !body.contains(t)).collect();
        ends.sort_unstable();
        ends.dedup();
        if ends.len() < 2 {
            continue;
        }
        for t in ends {
            if attempts == 0 || best == 0 {
                return (exits, best);
            }
            attempts -= 1;
            let head = func.blocks[h].addr;
            let old = exits.insert(head, func.blocks[t].addr);
            let gotos = gotos_with(func, &exits);
            if gotos < best {
                best = gotos;
            } else if let Some(old) = old {
                exits.insert(head, old);
            } else {
                exits.remove(&head);
            }
        }
    }
    (exits, best)
}

impl<'a> Builder<'a> {
    fn new(func: &'a Func, exits: &'a Exits) -> Builder<'a> {
    let dom = Dominators::new(func);
    let count = func.blocks.len();
    let preds = func.predecessors();
    let mut forward = vec![0; count];
    let mut latches = vec![Vec::new(); count];
    for b in 0..count {
        for &p in &preds[b] {
            if dom.dominates(b, p) {
                latches[b].push(p);
            } else {
                forward[b] += 1;
            }
        }
    }
    let loops = (0..count)
        .map(|h| {
            if latches[h].is_empty() {
                return None;
            }
            let mut body = BTreeSet::from([h]);
            let mut queue = latches[h].clone();
            while let Some(b) = queue.pop() {
                if body.insert(b) {
                    queue.extend(&preds[b]);
                }
            }
            Some(body)
        })
        .collect();
    Builder {
        func,
        dom,
        forward,
        loops,
        latches,
        emitted: vec![false; count],
        deferred: BTreeSet::new(),
        labels: BTreeSet::new(),
        exits,
    }
    }
}

pub fn structure_with(func: &Func, exits: &Exits) -> Vec<Node> {
    let mut builder = Builder::new(func, exits);
    let mut nodes = all_nodes(&mut builder);
    tidy(&mut nodes, &builder.labels);
    without_stops(&mut nodes);
    nodes
}

/// The statements of a whole function, before they are tidied up.
fn all_nodes(builder: &mut Builder) -> Vec<Node> {
    let count = builder.func.blocks.len();
    let place = Place { on_break: None, on_continue: None };
    let mut nodes = builder.tree(0, None, place);
    // Every block has a place, but a jump target must never be lost.
    while let Some(b) = (0..count).find(|&b| !builder.emitted[b] && builder.labels.contains(&b)) {
        nodes.push(Node::Label(b));
        nodes.extend(builder.tree(b, None, place));
    }
    nodes
}

impl Builder<'_> {
    fn is_plain_return(&self, b: BlockId) -> Option<Node> {
        let block = &self.func.blocks[b];
        match &block.term {
            Term::Return(values) if block.stmts.is_empty() && values.iter().all(|v| v.nodes() <= 2) => {
                Some(Node::Return(values.first().cloned(), block.from.clone()))
            }
            _ => None,
        }
    }

    fn jump(&mut self, t: BlockId, next: Option<BlockId>, place: Place) -> Vec<Node> {
        if next == Some(t) {
            return Vec::new();
        }
        if place.on_break == Some(t) {
            return vec![Node::Break];
        }
        if place.on_continue == Some(t) {
            return vec![Node::Continue];
        }
        if self.forward[t] == 1 && !self.emitted[t] && !self.deferred.contains(&t) {
            return self.tree(t, next, place);
        }
        if let Some(node) = self.is_plain_return(t) {
            return vec![node];
        }
        self.labels.insert(t);
        vec![Node::Goto(t)]
    }

    fn tree(&mut self, b: BlockId, next: Option<BlockId>, place: Place) -> Vec<Node> {
        self.emitted[b] = true;
        if self.loops[b].is_some() {
            self.loop_from(b, next, place)
        } else {
            self.with_merges(b, next, place)
        }
    }

    /// Writes a block, then the blocks where its branches meet again.
    fn with_merges(&mut self, b: BlockId, next: Option<BlockId>, place: Place) -> Vec<Node> {
        let mut merges: Vec<BlockId> = self.dom.children[b]
            .iter()
            .copied()
            .filter(|&c| self.forward[c] != 1 && !self.deferred.contains(&c))
            .collect();
        merges.sort_by_key(|&c| self.dom.position[c]);
        let mut out = Vec::new();
        // The start of a `catch` has what it receives.
        let received = |s: &Stmt| super::tries::received(s).is_some();
        out.extend(self.func.blocks[b].stmts.iter().filter(|s| !received(s)).map(|s| Node::Stmt(s.clone())));
        if let Term::Switch(e, cases, default) = &self.func.blocks[b].term {
            let targets: BTreeSet<BlockId> = cases.iter().map(|c| c.1).collect();
            let mut after: Vec<BlockId> =
                merges.iter().copied().filter(|m| !targets.contains(m) && m != default).collect();
            if merges.contains(default) && !targets.contains(default) {
                // The default case is what follows the switch, unless other
                // code follows it.
                let reaches = after.first().is_some_and(|&a| self.dom.position[a] > self.dom.position[*default]);
                if !reaches {
                    after.insert(0, *default);
                }
            }
            let follow = after.first().copied().or(next);
            out.push(self.switch(b, e, cases, *default, follow, place));
            self.append_merges(&mut out, &after, next, place);
            return out;
        }
        let first = merges.first().copied().or(next);
        let from = self.func.blocks[b].from.clone();
        match &self.func.blocks[b].term {
            Term::Jump(t) => out.extend(self.jump(*t, first, place)),
            Term::Branch(c, yes, no) => {
                let a = self.jump(*yes, first, place);
                let b = self.jump(*no, first, place);
                out.extend(make_if(c.clone(), a, b, &from));
            }
            Term::Return(values) => out.push(Node::Return(values.first().cloned(), from)),
            Term::Covered { body, caught, .. } => {
                let body = self.jump(*body, first, place);
                let catches = caught.iter().filter_map(|&c| {
                    let (number, var) = self.func.blocks[c].stmts.iter().find_map(super::tries::received)?;
                    Some(Catch { number, var, body: self.jump(c, first, place) })
                });
                let catches = catches.collect();
                out.push(Node::Try(body, catches));
            }
            Term::Try(t, _) => out.extend(self.jump(*t, first, place)),
            Term::Stop if !out.is_empty() => out.push(Node::Stop),
            Term::Switch(..) | Term::Stop => {}
        }
        self.append_merges(&mut out, &merges, next, place);
        out
    }

    fn append_merges(&mut self, out: &mut Vec<Node>, merges: &[BlockId], next: Option<BlockId>, place: Place) {
        for (i, &m) in merges.iter().enumerate() {
            let following = merges.get(i + 1).copied().or(next);
            out.push(Node::Label(m));
            out.extend(self.tree(m, following, place));
        }
    }

    fn switch(
        &mut self,
        b: BlockId,
        e: &Expr,
        cases: &[(i64, BlockId)],
        default: BlockId,
        follow: Option<BlockId>,
        place: Place,
    ) -> Node {
        let place = Place { on_break: follow, ..place };
        let mut targets: Vec<BlockId> = Vec::new();
        for t in cases.iter().map(|c| c.1).chain([default]) {
            if !targets.contains(&t) && follow != Some(t) {
                targets.push(t);
            }
        }
        targets.sort_by_key(|&t| self.dom.position[t]);
        // Keep the numeric order when no case runs into the next one.
        let falls = targets.iter().any(|&t| self.forward[t] > 1);
        if !falls {
            let first = |t: &BlockId| cases.iter().find(|c| c.1 == *t).map_or(i64::MAX, |c| c.0);
            targets.sort_by_key(first);
        }
        let mut out = Vec::new();
        for (i, &t) in targets.iter().enumerate() {
            let next = targets.get(i + 1).copied().or(follow);
            let own = self.dom.idom[t] == b && !self.emitted[t] && !self.deferred.contains(&t);
            let mut body = Vec::new();
            if own {
                if self.forward[t] > 1 {
                    body.push(Node::Label(t));
                }
                body.extend(self.tree(t, next, place));
            } else {
                body.extend(self.jump(t, None, place));
            }
            let values = cases.iter().filter(|c| c.1 == t).map(|c| c.0).collect();
            out.push(Case { values, default: t == default, body });
        }
        if let Some(last) = out.last_mut() {
            if !ends(&last.body) {
                last.body.push(Node::Break);
            }
        }
        Node::Switch(e.clone(), out, self.func.blocks[b].from.clone())
    }

    /// The block where execution continues after the loop.
    fn loop_exit(&self, h: BlockId, body: &BTreeSet<BlockId>) -> Option<BlockId> {
        if let Some(&end) = self.exits.get(&self.func.blocks[h].addr) {
            let mut targets = body.iter().flat_map(|&b| self.func.blocks[b].term.targets());
            if let Some(t) = targets.find(|&t| !body.contains(&t) && self.func.blocks[t].addr == end) {
                return Some(t);
            }
        }
        let outside = |b: BlockId| self.func.blocks[b].term.targets().into_iter().find(|t| !body.contains(t));
        if matches!(self.func.blocks[h].term, Term::Branch(..)) {
            if let Some(t) = outside(h) {
                return Some(t);
            }
        }
        if let [latch] = self.latches[h][..] {
            if let Some(t) = outside(latch) {
                return Some(t);
            }
        }
        let mut exits: Vec<BlockId> = body.iter().filter_map(|&b| outside(b)).collect();
        exits.sort_by_key(|&t| self.dom.position[t]);
        exits.retain(|&t| self.is_plain_return(t).is_none());
        // No `break` of a `switch` leaves the loop, so a case that returns stays there.
        let in_case = |t: BlockId| self.forward[t] == 1 && body.iter().any(|&b| matches!(self.func.blocks[b].term, Term::Switch(..)) && self.func.blocks[b].term.targets().contains(&t));
        exits.retain(|&t| !(matches!(self.func.blocks[t].term, Term::Return(_)) && in_case(t)));
        let count = |t: BlockId| exits.iter().filter(|&&x| x == t).count();
        exits.iter().copied().max_by_key(|&t| (count(t), self.dom.position[t]))
    }

    fn loop_from(&mut self, h: BlockId, next: Option<BlockId>, place: Place) -> Vec<Node> {
        let body = self.loops[h].clone().unwrap_or_default();
        let exit = self.loop_exit(h, &body);
        // The loop writes its exit block only if nothing outside leads to it.
        let own_exit = exit.filter(|&e| !self.emitted[e] && body.contains(&self.dom.idom[e]) && !self.deferred.contains(&e));
        self.deferred.extend(own_exit);

        let func = self.func;
        let header_exits = matches!(func.blocks[h].term, Term::Branch(..))
            && exit.is_some_and(|e| func.blocks[h].term.targets().contains(&e));
        let mut tail = None;
        if let [latch] = self.latches[h][..] {
            if latch != h && !self.deferred.contains(&latch) {
                let block = &func.blocks[latch];
                match &block.term {
                    // `for`: the last block only advances the loop variable.
                    Term::Jump(_) if header_exits && func.blocks[h].stmts.is_empty() => {
                        if let (Term::Branch(c, ..), [step @ Stmt::Assign(v, e, _)]) =
                            (&func.blocks[h].term, &block.stmts[..])
                        {
                            if c.any(&mut |e| *e == Expr::Var(*v)) && !e.has_call() {
                                tail = Some((latch, Some(step.clone()), None));
                            }
                        }
                    }
                    // `do ... while`: the last block only holds the condition.
                    Term::Branch(c, yes, _) if !header_exits && block.stmts.is_empty() => {
                        let targets = block.term.targets();
                        if targets.contains(&h) && exit.is_some_and(|e| targets.contains(&e)) {
                            let c = if *yes == h { c.clone() } else { not(c) };
                            tail = Some((latch, None, Some(c)));
                        }
                    }
                    _ => {}
                }
            }
        }
        if let Some((latch, ..)) = tail {
            self.deferred.insert(latch);
            self.emitted[latch] = true;
        }
        let end = tail.as_ref().map_or(h, |t| t.0);
        let inside = Place { on_break: exit, on_continue: Some(end) };
        let mut nodes = self.with_merges(h, Some(end), inside);
        if tail.is_some() {
            // An inner loop can also lead to the end of this one.
            nodes.push(Node::Label(end));
        }
        // A jump to the start of the loop from an unusual place needs a label.
        let mut out = vec![Node::Label(h)];
        let leaves_at = |n: Option<&Node>| match n {
            Some(Node::If(c, a, b, from)) if b.is_empty() && matches!(a[..], [Node::Break]) => Some((not(c), from.clone())),
            _ => None,
        };
        let node = match tail {
            Some((latch, _, Some(c))) => Node::DoWhile(nodes, c, func.blocks[latch].from.clone()),
            Some((_, Some(step), _)) => match leaves_at(nodes.first()) {
                Some((c, from)) => {
                    nodes.remove(0);
                    Node::For(None, c, step, nodes, from)
                }
                None => {
                    // Should not happen; keep the meaning anyway.
                    Node::For(None, Expr::int(1, 1), step, nodes, Origins::default())
                }
            },
            _ => {
                if let Some((c, from)) = leaves_at(nodes.first()) {
                    nodes.remove(0);
                    Node::While(c, nodes, from)
                } else if let Some((c, from)) = leaves_at(nodes.last()).filter(|_| !has_continue(&nodes)) {
                    nodes.pop();
                    Node::DoWhile(nodes, c, from)
                } else {
                    Node::Loop(nodes)
                }
            }
        };
        out.push(node);
        match (own_exit, exit) {
            (Some(e), _) => {
                self.deferred.remove(&e);
                if !self.emitted[e] {
                    out.push(Node::Label(e));
                    out.extend(self.tree(e, next, place));
                }
            }
            (None, Some(e)) => out.extend(self.jump(e, next, place)),
            _ => {}
        }
        out
    }
}

/// True when execution never reaches the end of these statements.
pub fn ends(nodes: &[Node]) -> bool {
    match nodes.last() {
        Some(Node::Break | Node::Continue | Node::Return(..) | Node::Goto(_) | Node::Stop) => true,
        Some(Node::If(_, a, b, _)) => ends(a) && ends(b),
        Some(Node::Try(a, list)) => ends(a) && list.iter().all(|c| ends(&c.body)),
        _ => false,
    }
}

fn make_if(c: Expr, mut a: Vec<Node>, mut b: Vec<Node>, from: &Origins) -> Vec<Node> {
    if a.is_empty() && b.is_empty() {
        return if c.has_call() { vec![Node::Stmt(Stmt::Eval(c, from.clone()))] } else { Vec::new() };
    }
    if a.is_empty() {
        return vec![Node::If(not(&c), b, a, from.clone())];
    }
    if b.is_empty() {
        return vec![Node::If(c, a, b, from.clone())];
    }
    // Leave early instead of nesting the rest in an `else`.
    let (first, second) = (ends(&a), ends(&b));
    if first && (!second || size(&a) <= size(&b)) {
        let mut out = vec![Node::If(c, a, Vec::new(), from.clone())];
        out.append(&mut b);
        return out;
    }
    if second {
        let mut out = vec![Node::If(not(&c), b, Vec::new(), from.clone())];
        out.append(&mut a);
        return out;
    }
    vec![Node::If(c, a, b, from.clone())]
}

/// Takes out the marks after the calls that never return.
fn without_stops(nodes: &mut Vec<Node>) {
    nodes.retain(|n| !matches!(n, Node::Stop));
    for n in nodes {
        match n {
            Node::If(_, a, b, _) => {
                without_stops(a);
                without_stops(b);
            }
            Node::While(_, a, _) | Node::DoWhile(a, ..) | Node::For(_, _, _, a, _) | Node::Loop(a) | Node::Repeat(_, a, _) => without_stops(a),
            Node::Switch(_, cases, _) => cases.iter_mut().for_each(|c| without_stops(&mut c.body)),
            Node::Try(a, list) => {
                without_stops(a);
                list.iter_mut().for_each(|c| without_stops(&mut c.body));
            }
            _ => {}
        }
    }
}

pub fn count_gotos(nodes: &[Node]) -> usize {
    nodes
        .iter()
        .map(|n| match n {
            Node::Goto(_) => 1,
            Node::If(_, a, b, _) => count_gotos(a) + count_gotos(b),
            Node::While(_, a, _) | Node::DoWhile(a, ..) | Node::For(_, _, _, a, _) | Node::Loop(a) | Node::Repeat(_, a, _) => count_gotos(a),
            Node::Switch(_, cases, _) => cases.iter().map(|c| count_gotos(&c.body)).sum(),
            Node::Try(a, list) => count_gotos(a) + list.iter().map(|c| count_gotos(&c.body)).sum::<usize>(),
            _ => 0,
        })
        .sum()
}

fn size(nodes: &[Node]) -> usize {
    nodes
        .iter()
        .map(|n| match n {
            Node::If(_, a, b, _) => 1 + size(a) + size(b),
            Node::While(_, a, _) | Node::DoWhile(a, ..) | Node::For(_, _, _, a, _) | Node::Loop(a) | Node::Repeat(_, a, _) => 1 + size(a),
            Node::Switch(_, cases, _) => 1 + cases.iter().map(|c| size(&c.body)).sum::<usize>(),
            Node::Try(a, list) => 1 + size(a) + list.iter().map(|c| size(&c.body)).sum::<usize>(),
            _ => 1,
        })
        .sum()
}

/// Looks for a `continue` that belongs to the loop around these statements.
pub fn has_continue(nodes: &[Node]) -> bool {
    nodes.iter().any(|n| match n {
        Node::Continue => true,
        Node::If(_, a, b, _) => has_continue(a) || has_continue(b),
        Node::Switch(_, cases, _) => cases.iter().any(|c| has_continue(&c.body)),
        Node::Try(a, list) => has_continue(a) || list.iter().any(|c| has_continue(&c.body)),
        _ => false,
    })
}

/// Finds the assignment that starts a loop variable, when it can move to the
/// loop without changing anything.
fn initializer(before: &[Node], v: VarId) -> Option<usize> {
    let mut later: Vec<&Stmt> = Vec::new();
    for (i, n) in before.iter().enumerate().rev().take(6) {
        let Node::Stmt(s @ Stmt::Assign(x, e, _)) = n else { return None };
        if *x == v {
            let safe = !e.has_call() && e.nodes() < 12 && (later.is_empty() || !e.reads_memory());
            let kept = later.iter().all(|s| {
                let changes = matches!(s, Stmt::Assign(y, _, _) if e.any(&mut |e| *e == Expr::Var(*y)));
                !changes && !s.exprs().into_iter().any(|e| e.any(&mut |e| *e == Expr::Var(v)))
            });
            return (safe && kept).then_some(i);
        }
        later.push(s);
    }
    None
}

fn tidy(nodes: &mut Vec<Node>, labels: &BTreeSet<BlockId>) {
    nodes.retain(|n| !matches!(n, Node::Label(b) if !labels.contains(b)));
    // A block that starts a loop and joins two paths is announced twice.
    nodes.dedup_by(|b, a| matches!((a, b), (Node::Label(x), Node::Label(y)) if x == y));
    for n in nodes.iter_mut() {
        match n {
            Node::If(_, a, b, _) => {
                tidy(a, labels);
                tidy(b, labels);
            }
            Node::While(_, a, _) | Node::DoWhile(a, ..) | Node::For(_, _, _, a, _) | Node::Loop(a) | Node::Repeat(_, a, _) => tidy(a, labels),
            Node::Switch(_, cases, _) => cases.iter_mut().for_each(|c| tidy(&mut c.body, labels)),
            Node::Try(a, list) => {
                tidy(a, labels);
                list.iter_mut().for_each(|c| tidy(&mut c.body, labels));
            }
            _ => {}
        }
    }
    let mut i = 0;
    while i < nodes.len() {
        // `while` with a loop variable is a `for`.
        if let Node::While(c, body, from) = &mut nodes[i] {
            let step = match body.last() {
                Some(Node::Stmt(s @ Stmt::Assign(v, e, _))) => {
                    let uses = |e: &Expr| e.any(&mut |e| *e == Expr::Var(*v));
                    (uses(c) && uses(e) && !e.has_call() && body.len() > 1 && !has_continue(body)).then(|| s.clone())
                }
                _ => None,
            };
            if let Some(step) = step {
                body.pop();
                let (c, body, from) = (c.clone(), std::mem::take(body), std::mem::take(from));
                nodes[i] = Node::For(None, c, step, body, from);
            }
        }
        if let Node::For(None, _, Stmt::Assign(v, _, _), ..) = &nodes[i] {
            if let Some(at) = initializer(&nodes[..i], *v) {
                if let Node::Stmt(first) = nodes.remove(at) {
                    i -= 1;
                    if let Node::For(init, ..) = &mut nodes[i] {
                        *init = Some(first);
                    }
                }
            }
        }
        i += 1;
    }
}
