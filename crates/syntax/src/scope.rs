//! Interned scope names and scope stacks.
//!
//! A stack such as `source.c string.quoted.double.c` is a node in a global
//! tree, so a stack is a single integer: copying and comparing are free, and
//! styles can be cached in a plain vector.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::{LazyLock, RwLock};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Atom(u32);

/// A stack of scopes; the default value is the empty stack.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ScopeStack(pub u32);

#[derive(Default)]
struct Interner {
    atoms: Vec<&'static str>,
    atom_ids: HashMap<&'static str, Atom>,
    /// Parent and top atom of each stack; index 0 is the empty stack.
    nodes: Vec<(ScopeStack, Atom)>,
    node_ids: HashMap<(ScopeStack, Atom), ScopeStack>,
}

static SCOPES: LazyLock<RwLock<Interner>> = LazyLock::new(|| {
    RwLock::new(Interner { nodes: vec![(ScopeStack(0), Atom(0))], atoms: vec![""], ..Default::default() })
});

impl Atom {
    pub fn new(name: &str) -> Atom {
        if let Some(a) = SCOPES.read().unwrap().atom_ids.get(name) {
            return *a;
        }
        let mut s = SCOPES.write().unwrap();
        if let Some(a) = s.atom_ids.get(name) {
            return *a;
        }
        // Scope names live as long as the program and are few.
        let name: &'static str = Box::leak(name.to_owned().into_boxed_str());
        let id = Atom(s.atoms.len() as u32);
        s.atoms.push(name);
        s.atom_ids.insert(name, id);
        id
    }

    /// Splits a `scope:` value, which may name several scopes.
    pub fn list(names: &str) -> Box<[Atom]> {
        names.split_whitespace().map(Atom::new).collect()
    }
}

impl ScopeStack {
    pub fn push(self, atom: Atom) -> ScopeStack {
        // The same few scopes come again and again.
        const SIZE: usize = 512;
        thread_local! {
            static KNOWN: [Cell<(ScopeStack, Atom, ScopeStack)>; SIZE] =
                const { [const { Cell::new((ScopeStack(0), Atom(0), ScopeStack(0))) }; SIZE] };
        }
        let i = (self.0.wrapping_mul(31) ^ atom.0.wrapping_mul(17)) as usize % SIZE;
        KNOWN.with(|known| {
            let (stack, top, result) = known[i].get();
            if (stack, top) == (self, atom) && !result.is_empty() {
                return result;
            }
            let result = self.find_or_add(atom);
            known[i].set((self, atom, result));
            result
        })
    }

    fn find_or_add(self, atom: Atom) -> ScopeStack {
        if let Some(s) = SCOPES.read().unwrap().node_ids.get(&(self, atom)) {
            return *s;
        }
        let mut s = SCOPES.write().unwrap();
        if let Some(id) = s.node_ids.get(&(self, atom)) {
            return *id;
        }
        let id = ScopeStack(s.nodes.len() as u32);
        s.nodes.push((self, atom));
        s.node_ids.insert((self, atom), id);
        id
    }

    pub fn extend(self, atoms: &[Atom]) -> ScopeStack {
        atoms.iter().fold(self, |s, &a| s.push(a))
    }

    pub fn pop(self, n: usize) -> ScopeStack {
        let s = SCOPES.read().unwrap();
        (0..n).fold(self, |id, _| s.nodes[id.0 as usize].0)
    }

    /// Builds a stack from text like `source.c string`.
    pub fn parse(names: &str) -> ScopeStack {
        ScopeStack::default().extend(&Atom::list(names))
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// Scope names from the outermost to the innermost.
pub fn scope_names(mut stack: ScopeStack) -> Vec<&'static str> {
    let s = SCOPES.read().unwrap();
    let mut out = Vec::new();
    while !stack.is_empty() {
        let (parent, atom) = s.nodes[stack.0 as usize];
        out.push(s.atoms[atom.0 as usize]);
        stack = parent;
    }
    out.reverse();
    out
}

/// The stack as Sublime prints it, with a trailing space.
pub fn scope_string(stack: ScopeStack) -> String {
    scope_names(stack).iter().flat_map(|n| [n, " "]).collect()
}
