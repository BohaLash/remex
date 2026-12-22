//! Loading `.sublime-syntax` files into an unresolved form.

use remex_config::{Map, Value};
use std::collections::HashMap;
use std::sync::Arc;

/// Reference to a context, possibly in another syntax.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum CtxRef {
    Local(String),
    /// `scope:source.js#name`
    Scope(String, Option<String>),
    /// `Packages/X/Y.sublime-syntax#name`
    File(String, Option<String>),
}

impl CtxRef {
    pub fn parse(s: &str) -> CtxRef {
        let split = |s: &str| match s.split_once('#') {
            Some((a, b)) => (a.to_owned(), Some(b.to_owned())),
            None => (s.to_owned(), None),
        };
        if let Some(rest) = s.strip_prefix("scope:") {
            let (scope, ctx) = split(rest);
            CtxRef::Scope(scope, ctx)
        } else if s.contains(".sublime-syntax") || s.starts_with("Packages/") {
            let (mut path, mut ctx) = split(s);
            // `C#` packages contain the separator in their path.
            if let Some(i) = s.find(".sublime-syntax") {
                path = s[..i + 15].to_owned();
                ctx = s[i + 15..].strip_prefix('#').map(str::to_owned);
            }
            CtxRef::File(path, ctx)
        } else {
            CtxRef::Local(s.to_owned())
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    None,
    Push(Vec<CtxRef>),
    Set(Vec<CtxRef>),
    Embed {
        target: CtxRef,
        scope: Option<String>,
        escape: Option<String>,
        escape_captures: Vec<(usize, String)>,
    },
    Branch {
        point: String,
        targets: Vec<CtxRef>,
    },
    Fail(String),
}

#[derive(Clone, Debug)]
pub struct RawMatch {
    pub regex: String,
    pub scope: String,
    pub captures: Vec<(usize, String)>,
    pub pop: usize,
    pub action: Action,
    pub with_prototype: Option<String>,
}

#[derive(Clone, Debug)]
pub enum RawPattern {
    Match(Arc<RawMatch>),
    Include { target: CtxRef, apply_prototype: bool },
}

#[derive(Clone, Debug, Default)]
pub struct RawContext {
    pub meta_scope: String,
    pub meta_content_scope: String,
    pub include_prototype: Option<bool>,
    /// Number of scopes to clear, `usize::MAX` for all.
    pub clear_scopes: usize,
    pub prepend: bool,
    pub append: bool,
    pub patterns: Vec<RawPattern>,
}

#[derive(Clone, Debug, Default)]
pub struct Grammar {
    pub scope: String,
    pub version: i64,
    pub extends: Vec<String>,
    pub variables: HashMap<String, String>,
    pub contexts: HashMap<String, RawContext>,
    /// The unmerged definitions this grammar was combined from, oldest first.
    pub(crate) layers: Vec<Arc<Layer>>,
}

/// What a single file contributes.
#[derive(Debug)]
pub(crate) struct Layer {
    version: i64,
    variables: HashMap<String, String>,
    contexts: HashMap<String, RawContext>,
}

impl RawContext {
    /// Applies a context with `meta_prepend` or `meta_append`.
    fn amend(&mut self, new: &RawContext) {
        if !new.meta_scope.is_empty() {
            self.meta_scope.clone_from(&new.meta_scope);
        }
        if !new.meta_content_scope.is_empty() {
            self.meta_content_scope.clone_from(&new.meta_content_scope);
        }
        self.include_prototype = new.include_prototype.or(self.include_prototype);
        if new.clear_scopes > 0 {
            self.clear_scopes = new.clear_scopes;
        }
        let at = if new.prepend { 0 } else { self.patterns.len() };
        self.patterns.splice(at..at, new.patterns.iter().cloned());
    }
}

struct Loader {
    contexts: HashMap<String, RawContext>,
    /// Makes names of inline contexts unique across inheritance.
    prefix: String,
    anonymous: usize,
}

fn captures(v: Option<&Value>) -> Vec<(usize, String)> {
    let Some(m) = v.and_then(Value::as_object) else { return vec![] };
    let mut out: Vec<_> =
        m.iter().filter_map(|(k, v)| Some((k.parse().ok()?, v.as_str()?.to_owned()))).collect();
    out.sort();
    out
}

impl Loader {
    fn anonymous(&mut self, items: &[Value]) -> String {
        self.anonymous += 1;
        let name = format!("{}#{}", self.prefix, self.anonymous);
        let ctx = self.context(items);
        self.contexts.insert(name.clone(), ctx);
        name
    }

    /// A single name, a list of names and inline contexts, or one inline
    /// context.
    fn targets(&mut self, v: &Value) -> Vec<CtxRef> {
        match v {
            Value::Array(items) if items.iter().all(|i| matches!(i, Value::Object(_))) => {
                vec![CtxRef::Local(self.anonymous(items))]
            }
            Value::Array(items) => items
                .iter()
                .map(|i| match i {
                    Value::Array(inner) => CtxRef::Local(self.anonymous(inner)),
                    v => CtxRef::parse(&v.to_text().unwrap_or_default()),
                })
                .collect(),
            v => vec![CtxRef::parse(&v.to_text().unwrap_or_default())],
        }
    }

    fn context(&mut self, items: &[Value]) -> RawContext {
        let mut ctx = RawContext::default();
        for item in items {
            let Some(m) = item.as_object() else { continue };
            self.meta(m, &mut ctx);
            if m.contains_key("match") {
                let rule = self.rule(m);
                ctx.patterns.push(RawPattern::Match(Arc::new(rule)));
            } else if let Some(t) = m.get("include").and_then(Value::to_text) {
                ctx.patterns.push(RawPattern::Include {
                    target: CtxRef::parse(&t),
                    apply_prototype: item.bool("apply_prototype").unwrap_or(false),
                });
            }
        }
        ctx
    }

    fn meta(&self, m: &Map, ctx: &mut RawContext) {
        let text = |k: &str| m.get(k).and_then(Value::to_text);
        if let Some(s) = text("meta_scope") {
            ctx.meta_scope = s;
        }
        if let Some(s) = text("meta_content_scope") {
            ctx.meta_content_scope = s;
        }
        if let Some(b) = m.get("meta_include_prototype").and_then(Value::as_bool) {
            ctx.include_prototype = Some(b);
        }
        match m.get("clear_scopes") {
            Some(Value::Bool(true)) => ctx.clear_scopes = usize::MAX,
            Some(Value::Int(n)) => ctx.clear_scopes = *n as usize,
            _ => {}
        }
        ctx.prepend |= m.get("meta_prepend").is_some_and(Value::truthy);
        ctx.append |= m.get("meta_append").is_some_and(Value::truthy);
    }

    fn rule(&mut self, m: &Map) -> RawMatch {
        let text = |k: &str| m.get(k).and_then(Value::to_text);
        let mut pop = match m.get("pop") {
            Some(Value::Bool(b)) => *b as usize,
            Some(Value::Int(n)) => *n as usize,
            _ => 0,
        };
        let action = if let Some(v) = m.get("push") {
            Action::Push(self.targets(v))
        } else if let Some(v) = m.get("set") {
            pop = pop.max(1);
            Action::Set(self.targets(v))
        } else if let Some(v) = m.get("embed") {
            Action::Embed {
                target: self.targets(v).swap_remove(0),
                scope: text("embed_scope"),
                escape: text("escape"),
                escape_captures: captures(m.get("escape_captures")),
            }
        } else if let Some(v) = m.get("branch") {
            Action::Branch { point: text("branch_point").unwrap_or_default(), targets: self.targets(v) }
        } else if let Some(p) = text("fail") {
            Action::Fail(p)
        } else {
            Action::None
        };
        let with_prototype = match m.get("with_prototype") {
            Some(Value::Array(items)) => Some(self.anonymous(items)),
            _ => None,
        };
        RawMatch {
            regex: text("match").unwrap_or_default(),
            scope: text("scope").unwrap_or_default(),
            captures: captures(m.get("captures")),
            pop,
            action,
            with_prototype,
        }
    }
}

impl Grammar {
    pub fn from_value(v: &Value, path: &str) -> Grammar {
        let mut loader = Loader { contexts: HashMap::new(), prefix: path.to_owned(), anonymous: 0 };
        for (name, items) in v.get("contexts").and_then(Value::as_object).into_iter().flat_map(Map::iter) {
            let ctx = loader.context(items.items());
            loader.contexts.insert(name.to_owned(), ctx);
        }
        let extends = match v.get("extends") {
            Some(Value::Array(a)) => a.iter().filter_map(Value::to_text).collect(),
            Some(Value::Str(s)) => vec![s.clone()],
            _ => vec![],
        };
        let variables = v.get("variables").and_then(Value::as_object);
        let mut grammar = Grammar {
            scope: v.str("scope").unwrap_or("").to_owned(),
            version: v.get("version").and_then(Value::as_i64).unwrap_or(1),
            extends,
            variables: variables
                .into_iter()
                .flat_map(Map::iter)
                .filter_map(|(k, v)| Some((k.to_owned(), v.to_text()?)))
                .collect(),
            contexts: loader.contexts,
            layers: vec![],
        };
        grammar.layers.push(grammar.own_layer());
        grammar
    }

    fn own_layer(&self) -> Arc<Layer> {
        let (variables, contexts) = (self.variables.clone(), self.contexts.clone());
        Arc::new(Layer { version: self.version, variables, contexts })
    }

    /// Merges a grammar on top of its parents. With several parents, what
    /// each of them adds to their common origin is applied in order.
    pub fn inherit(self, parents: &[Arc<Grammar>]) -> Grammar {
        let mut layers: Vec<Arc<Layer>> = Vec::new();
        for layer in parents.iter().flat_map(|p| &p.layers) {
            if !layers.iter().any(|l| Arc::ptr_eq(l, layer)) {
                layers.push(layer.clone());
            }
        }
        layers.push(self.own_layer());
        let mut merged = Grammar { variables: HashMap::new(), contexts: HashMap::new(), ..self };
        for l in &layers {
            merged.version = merged.version.max(l.version);
            merged.variables.extend(l.variables.clone());
            for (name, ctx) in &l.contexts {
                match merged.contexts.get_mut(name) {
                    Some(old) if ctx.prepend || ctx.append => old.amend(ctx),
                    _ => {
                        merged.contexts.insert(name.clone(), ctx.clone());
                    }
                }
            }
        }
        merged.layers = layers;
        merged
    }

    /// Expands `{{variables}}`, which may refer to each other.
    pub fn expand(&self, pattern: &str, depth: usize) -> String {
        let mut out = String::with_capacity(pattern.len());
        let mut rest = pattern;
        while let Some(i) = rest.find("{{") {
            let end = rest[i..].find("}}").map(|e| i + e);
            let var = end.and_then(|e| self.variables.get(rest[i + 2..e].trim()));
            match var {
                Some(v) if depth < 40 => {
                    out.push_str(&rest[..i]);
                    out.push_str(&self.expand(v, depth + 1));
                    rest = &rest[end.unwrap() + 2..];
                }
                _ => {
                    out.push_str(&rest[..i + 1]);
                    rest = &rest[i + 1..];
                }
            }
        }
        out.push_str(rest);
        out
    }
}
