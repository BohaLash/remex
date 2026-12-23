//! Scope selectors such as `source.python string - comment`.

use crate::scope::{ScopeStack, scope_names};

#[derive(Clone, Debug, PartialEq)]
enum Expr {
    /// Scope names that must appear in this order; empty matches anything.
    Path(Vec<String>),
    Or(Vec<Expr>),
    And(Box<Expr>, Box<Expr>),
    Without(Box<Expr>, Box<Expr>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Selector(Expr);

struct Parser<'a> {
    rest: &'a str,
}

impl Parser<'_> {
    fn peek(&mut self) -> Option<char> {
        self.rest = self.rest.trim_start();
        self.rest.chars().next()
    }

    fn eat(&mut self, c: char) -> bool {
        let hit = self.peek() == Some(c);
        if hit {
            self.rest = &self.rest[1..];
        }
        hit
    }

    fn list(&mut self, depth: usize) -> Expr {
        let mut alts = vec![self.chain(depth)];
        while self.eat(',') {
            alts.push(self.chain(depth));
        }
        if alts.len() == 1 { alts.pop().unwrap() } else { Expr::Or(alts) }
    }

    fn chain(&mut self, depth: usize) -> Expr {
        let mut left = self.term(depth);
        loop {
            left = match self.peek() {
                Some('-') => {
                    self.eat('-');
                    Expr::Without(Box::new(left), Box::new(self.term(depth)))
                }
                Some('&') => {
                    self.eat('&');
                    Expr::And(Box::new(left), Box::new(self.term(depth)))
                }
                Some('|') => {
                    self.eat('|');
                    Expr::Or(vec![left, self.term(depth)])
                }
                Some(c) if c != ',' && c != ')' => {
                    let before = self.rest.len();
                    let right = self.term(depth);
                    if self.rest.len() == before {
                        self.rest = "";
                        return left;
                    }
                    Expr::And(Box::new(left), Box::new(right))
                }
                _ => return left,
            }
        }
    }

    fn term(&mut self, depth: usize) -> Expr {
        if depth < 50 && self.eat('(') {
            let inner = self.list(depth + 1);
            self.eat(')');
            return inner;
        }
        let mut path = Vec::new();
        while let Some(c) = self.peek() {
            // A minus only negates at the start of a word.
            if matches!(c, ',' | '-' | '&' | '|' | '(' | ')') {
                break;
            }
            let end = self.rest.find(|c: char| c.is_whitespace() || ",&|()".contains(c));
            let (word, rest) = self.rest.split_at(end.unwrap_or(self.rest.len()));
            path.push(word.trim_end_matches('.').to_owned());
            self.rest = rest;
            // Sublime Text ends at such a bracket, so `text.(html|xml)` is `text`.
            if rest.starts_with('(') {
                self.rest = "";
            }
        }
        Expr::Path(path)
    }
}

fn components(name: &str) -> f64 {
    (name.bytes().filter(|&b| b == b'.').count() + 1) as f64
}

fn matches(selector: &str, scope: &str) -> bool {
    scope.strip_prefix(selector).is_some_and(|r| r.is_empty() || r.starts_with('.'))
}

impl Expr {
    fn score(&self, stack: &[&str]) -> Option<f64> {
        match self {
            Expr::Path(path) => {
                let mut score = 0.0;
                let mut top = stack.len();
                for sel in path.iter().rev() {
                    let i = stack[..top].iter().rposition(|s| matches(sel, s))?;
                    // Deeper scopes outweigh any number of components above.
                    score += components(sel) * 2.0 * 8f64.powi(i as i32);
                    top = i;
                }
                Some(score)
            }
            Expr::Or(alts) => alts.iter().filter_map(|a| a.score(stack)).reduce(f64::max),
            Expr::And(a, b) => Some(a.score(stack)?.max(b.score(stack)?)),
            Expr::Without(a, b) => {
                let s = a.score(stack)?;
                b.score(stack).is_none().then_some(s)
            }
        }
    }
}

impl Selector {
    pub fn new(text: &str) -> Selector {
        Selector(Parser { rest: text }.list(0))
    }

    /// `None` if the selector does not match, else a number that is higher
    /// for more specific matches. An empty selector matches with 0.
    pub fn score_names(&self, stack: &[&str]) -> Option<f64> {
        self.0.score(stack)
    }

    pub fn score(&self, stack: ScopeStack) -> Option<f64> {
        self.score_names(&scope_names(stack))
    }

    pub fn matches(&self, stack: ScopeStack) -> bool {
        self.score(stack).is_some()
    }

    pub fn matches_names(&self, stack: &[&str]) -> bool {
        self.score_names(stack).is_some()
    }
}
