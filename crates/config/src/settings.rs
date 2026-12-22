//! Layered settings: later layers override earlier ones.

use crate::value::{Map, Value};
use std::sync::Arc;

#[derive(Clone, Default)]
pub struct Settings {
    layers: Vec<Arc<Map>>,
    /// Values set on this object alone, e.g. through `view.settings()`.
    own: Map,
}

impl Settings {
    pub fn new(layers: Vec<Arc<Map>>) -> Settings {
        Settings { layers, own: Map::new() }
    }

    pub fn set_layers(&mut self, layers: Vec<Arc<Map>>) {
        self.layers = layers;
    }

    pub fn layers(&self) -> &[Arc<Map>] {
        &self.layers
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.own.get(key).or_else(|| self.layers.iter().rev().find_map(|l| l.get(key)))
    }

    pub fn set(&mut self, key: &str, value: Value) {
        self.own.insert(key, value);
    }

    pub fn erase(&mut self, key: &str) {
        self.own.remove(key);
    }

    pub fn own(&self) -> &Map {
        &self.own
    }

    pub fn set_own(&mut self, own: Map) {
        self.own = own;
    }

    pub fn str(&self, key: &str) -> Option<&str> {
        self.get(key)?.as_str()
    }

    pub fn bool(&self, key: &str, default: bool) -> bool {
        self.get(key).and_then(Value::as_bool).unwrap_or(default)
    }

    pub fn int(&self, key: &str, default: i64) -> i64 {
        self.get(key).and_then(Value::as_i64).unwrap_or(default)
    }

    pub fn float(&self, key: &str, default: f64) -> f64 {
        self.get(key).and_then(Value::as_f64).unwrap_or(default)
    }

    pub fn strings(&self, key: &str) -> Vec<String> {
        self.get(key).map_or(&[][..], Value::items).iter().filter_map(Value::to_text).collect()
    }

    /// Everything merged into one map.
    pub fn flatten(&self) -> Map {
        let mut all = Map::new();
        for l in &self.layers {
            all.extend((**l).clone());
        }
        all.extend(self.own.clone());
        all
    }
}
