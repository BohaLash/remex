//! Converts TextMate grammars (`.tmLanguage`) into the native form.

use crate::grammar::{Action, CtxRef, Grammar, RawContext, RawMatch, RawPattern};
use remex_config::{Map, Value};
use std::collections::HashMap;
use std::sync::Arc;

struct Converter {
    contexts: HashMap<String, RawContext>,
    count: usize,
}

fn captures(rule: &Value, keys: &[&str]) -> Vec<(usize, String)> {
    let Some(m) = keys.iter().find_map(|k| rule.get(k)?.as_object()) else { return vec![] };
    let mut out: Vec<_> =
        m.iter().filter_map(|(k, v)| Some((k.parse().ok()?, v.str("name")?.to_owned()))).collect();
    out.sort();
    out
}

fn simple(regex: &str, pop: usize, captures: Vec<(usize, String)>) -> RawMatch {
    RawMatch {
        regex: regex.to_owned(),
        scope: String::new(),
        captures,
        pop,
        action: Action::None,
        with_prototype: None,
    }
}

impl Converter {
    fn add(&mut self, ctx: RawContext) -> String {
        self.count += 1;
        let name = format!("#tm{}", self.count);
        self.contexts.insert(name.clone(), ctx);
        name
    }

    fn patterns(&mut self, rules: Option<&Value>) -> Vec<RawPattern> {
        rules.map_or(&[][..], Value::items).iter().filter_map(|r| self.rule(r)).collect()
    }

    fn rule(&mut self, r: &Value) -> Option<RawPattern> {
        if r.get("disabled").is_some_and(Value::truthy) {
            return None;
        }
        if let Some(target) = r.str("include") {
            let target = match target {
                "$self" | "$base" => CtxRef::Local("main".into()),
                t => match t.split_once('#') {
                    Some(("", repo)) => CtxRef::Local(format!("repo {repo}")),
                    Some((scope, repo)) => CtxRef::Scope(scope.into(), Some(format!("repo {repo}"))),
                    None => CtxRef::Scope(t.into(), None),
                },
            };
            return Some(RawPattern::Include { target, apply_prototype: false });
        }
        let name = r.str("name").unwrap_or("").to_owned();
        if let Some(regex) = r.str("match") {
            let mut m = simple(regex, 0, captures(r, &["captures"]));
            m.scope = name;
            return Some(RawPattern::Match(Arc::new(m)));
        }
        if let Some(begin) = r.str("begin") {
            let end = match (r.str("end"), r.str("while")) {
                (Some(e), _) => e.to_owned(),
                (None, Some(w)) => format!("^(?!{w})"),
                _ => return None,
            };
            let end = simple(&end, 1, captures(r, &["endCaptures", "captures"]));
            let end = RawPattern::Match(Arc::new(end));
            let mut patterns = self.patterns(r.get("patterns"));
            let last = r.get("applyEndPatternLast").is_some_and(Value::truthy);
            patterns.insert(if last { patterns.len() } else { 0 }, end);
            let ctx = self.add(RawContext {
                meta_scope: name,
                meta_content_scope: r.str("contentName").unwrap_or("").to_owned(),
                patterns,
                ..Default::default()
            });
            let mut m = simple(begin, 0, captures(r, &["beginCaptures", "captures"]));
            m.action = Action::Push(vec![CtxRef::Local(ctx)]);
            return Some(RawPattern::Match(Arc::new(m)));
        }
        let patterns = self.patterns(r.get("patterns"));
        let group = self.add(RawContext { patterns, ..Default::default() });
        Some(RawPattern::Include { target: CtxRef::Local(group), apply_prototype: false })
    }
}

pub fn convert(v: &Value) -> Grammar {
    let mut c = Converter { contexts: HashMap::new(), count: 0 };
    let patterns = c.patterns(v.get("patterns"));
    c.contexts.insert("main".into(), RawContext { patterns, ..Default::default() });
    for (name, rule) in v.get("repository").and_then(Value::as_object).into_iter().flat_map(Map::iter) {
        let patterns = c.rule(rule).into_iter().collect();
        c.contexts.insert(format!("repo {name}"), RawContext { patterns, ..Default::default() });
    }
    Grammar {
        scope: v.str("scopeName").unwrap_or("").to_owned(),
        version: 1,
        contexts: c.contexts,
        ..Default::default()
    }
}
