//! Everything read from packages: settings, key bindings, themes and more.

use crate::keymap::{Keymap, platform_name};
use crate::metadata::Metadata;
use crate::mousemap::Mousemap;
use remex_config::{Map, Packages, Settings, Value};
use remex_syntax::{SyntaxInfo, SyntaxSet};
use remex_theme::{ColorScheme, Theme};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

/// Folders with the user's data.
#[derive(Clone, Debug)]
pub struct Paths {
    pub root: PathBuf,
}

impl Paths {
    /// `REMEX_HOME`, or the usual place of the platform.
    pub fn new() -> Paths {
        // Empty ones count as missing.
        let var = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        // Without `HOME` this asks for the one of the user.
        let home = || std::env::home_dir().unwrap_or_default();
        let root = var("REMEX_HOME").unwrap_or_else(|| {
            if cfg!(target_os = "macos") {
                home().join("Library/Application Support/Remex")
            } else {
                let config = var("XDG_CONFIG_HOME").filter(|p| p.is_absolute());
                config.unwrap_or_else(|| home().join(".config")).join("remex")
            }
        });
        Paths { root }
    }

    pub fn packages(&self) -> PathBuf {
        self.root.join("Packages")
    }

    pub fn installed(&self) -> PathBuf {
        self.root.join("Installed Packages")
    }

    /// Packages that Remex installs itself, as archives.
    pub fn native(&self) -> PathBuf {
        self.root.join("Native Packages")
    }

    pub fn user(&self) -> PathBuf {
        self.packages().join("User")
    }

    pub fn local(&self) -> PathBuf {
        self.root.join("Local")
    }
}

impl Default for Paths {
    fn default() -> Paths {
        Paths::new()
    }
}

/// What ships with the application, prepared at build time.
#[derive(Clone, Default)]
pub struct Bundle {
    pub packages: Option<Arc<remex_config::zip::Zip>>,
    pub syntaxes: Vec<SyntaxInfo>,
}

type SchemeCache = RefCell<HashMap<String, Option<Rc<ColorScheme>>>>;

pub struct Prefs {
    pub paths: Paths,
    pub bundle: Bundle,
    pub packages: Arc<Packages>,
    pub syntaxes: Arc<SyntaxSet>,
    pub metadata: Arc<Metadata>,
    pub keymap: Keymap,
    pub mousemap: Mousemap,
    files: RefCell<HashMap<String, Arc<Map>>>,
    schemes: SchemeCache,
    themes: RefCell<HashMap<String, Rc<Theme>>>,
    /// Is the system in dark mode? Decides what `auto` stands for.
    pub dark: bool,
    /// Problems of settings, until the user is told.
    pub(crate) errors: RefCell<Vec<String>>,
    /// The settings of the user as they were before there was a mistake in them.
    good: RefCell<HashMap<String, Map>>,
    /// Settings of files that plugins set or erased without saving them.
    unsaved: RefCell<HashMap<String, HashMap<String, Option<Value>>>>,
}

impl Prefs {
    pub fn load(paths: Paths, bundle: Bundle) -> Prefs {
        let load = |ignored: &[String]| {
            let (native, installed) = (paths.native(), paths.installed());
            let archives = [(&*native, ".zip"), (&*installed, ".sublime-package")];
            Arc::new(Packages::load_all(bundle.packages.clone(), &archives, &paths.packages(), ignored))
        };
        let mut packages = load(&[]);
        let mut p = Prefs::with_packages(paths.clone(), bundle.clone(), packages.clone());
        let ignored = p.global().strings("ignored_packages");
        if !ignored.is_empty() {
            packages = load(&ignored);
            p = Prefs::with_packages(paths, bundle, packages);
        }
        p.keymap = Keymap::load(&p.packages);
        p.mousemap = Mousemap::load(&p.packages);
        p
    }

    fn with_packages(paths: Paths, bundle: Bundle, packages: Arc<Packages>) -> Prefs {
        let syntaxes = Arc::new(SyntaxSet::load(packages.clone(), bundle.syntaxes.clone()));
        Prefs {
            paths,
            bundle,
            packages,
            syntaxes,
            metadata: Arc::default(),
            keymap: Keymap::default(),
            mousemap: Mousemap::default(),
            files: RefCell::default(),
            schemes: RefCell::default(),
            themes: RefCell::default(),
            dark: false,
            errors: RefCell::default(),
            good: RefCell::default(),
            unsaved: RefCell::default(),
        }
    }

    pub(crate) fn into_preloaded(self, session: Option<Value>) -> crate::preload::Preloaded {
        crate::preload::Preloaded {
            paths: self.paths,
            bundle: self.bundle,
            packages: self.packages,
            syntaxes: self.syntaxes,
            keymap: self.keymap,
            mousemap: self.mousemap,
            files: self.files.into_inner(),
            errors: self.errors.into_inner(),
            good: self.good.into_inner(),
            session,
        }
    }

    pub fn from_preloaded(p: crate::preload::Preloaded) -> Prefs {
        Prefs {
            paths: p.paths,
            bundle: p.bundle,
            packages: p.packages,
            syntaxes: p.syntaxes,
            metadata: Arc::default(),
            keymap: p.keymap,
            mousemap: p.mousemap,
            files: RefCell::new(p.files),
            schemes: RefCell::default(),
            themes: RefCell::default(),
            dark: false,
            errors: RefCell::new(p.errors),
            good: RefCell::new(p.good),
            unsaved: RefCell::default(),
        }
    }

    /// All files of a name merged, in package order. After `Name` of a package
    /// comes its `Name (OSX)`, but not in the package of the user.
    pub fn settings_file(&self, name: &str) -> Arc<Map> {
        if let Some(m) = self.files.borrow().get(name) {
            return m.clone();
        }
        let mut all = self.merged(name, |_| true);
        for (key, value) in self.unsaved.borrow().get(name).into_iter().flatten() {
            match value.clone().or_else(|| self.default_of(name, key)) {
                Some(v) => drop(all.insert(key.as_str(), v)),
                None => drop(all.remove(key)),
            }
        }
        let all = Arc::new(all);
        self.files.borrow_mut().insert(name.to_owned(), all.clone());
        all
    }

    /// What a setting of a file is when the user has not changed it.
    pub fn default_of(&self, name: &str, key: &str) -> Option<Value> {
        self.merged(name, |path| !path.starts_with("Packages/User/")).get(key).cloned()
    }

    pub fn keep_unsaved(&self, before: &Prefs) {
        self.unsaved.swap(&before.unsaved);
        for (path, map) in before.good.take() {
            self.good.borrow_mut().entry(path).or_insert(map);
        }
        if !self.errors.borrow().is_empty() {
            self.files.borrow_mut().clear();
        }
    }

    /// Changes a setting of a file until the app quits, or erases it. With
    /// `saved`, the file has it by now.
    pub fn set_unsaved(&self, name: &str, key: &str, value: Option<Value>, saved: bool) {
        let mut all = self.unsaved.borrow_mut();
        let of_file = all.entry(name.to_owned()).or_default();
        if saved {
            of_file.remove(key);
        } else {
            of_file.insert(key.to_owned(), value);
        }
        self.files.borrow_mut().remove(name);
    }

    fn merged(&self, name: &str, wanted: impl Fn(&str) -> bool) -> Map {
        let mut all = Map::new();
        let mut paths = Vec::new();
        if name == "Preferences.sublime-settings" {
            // Old packages add their settings to these, which became one file.
            let old = ["Global.sublime-settings", "Base File.sublime-settings"].iter();
            paths.extend(old.flat_map(|n| self.packages.named(n)).filter(|p| p.matches('/').count() == 2));
        }
        paths.extend(self.settings_paths(name));
        for path in paths.into_iter().filter(|p| wanted(p)) {
            let Some(text) = self.packages.read_text(&path) else { continue };
            match remex_config::json::parse(&text) {
                Ok(Value::Object(m)) => {
                    if path.starts_with("Packages/User/") {
                        self.good.borrow_mut().insert(path, m.clone());
                    }
                    all.extend(m);
                }
                Ok(_) => {}
                Err(e) => {
                    let mut errors = self.errors.borrow_mut();
                    let text = format!("{path} has a mistake: {e}");
                    if !errors.contains(&text) {
                        errors.push(text);
                    }
                    all.extend(self.good.borrow().get(&path).cloned().unwrap_or_default());
                }
            }
        }
        all
    }

    fn settings_paths(&self, name: &str) -> Vec<String> {
        let platform = name.strip_suffix(".sublime-settings").filter(|n| !n.ends_with(')'));
        let platform = platform.map(|n| format!("{n} ({}).sublime-settings", platform_name()));
        let special = |path: &str| platform.as_deref().is_some_and(|p| path.rsplit('/').next() == Some(p));
        let mut all = self.packages.find(|f| f.rsplit('/').next() == Some(name) || special(f));
        all.retain(|p| !(p.starts_with("Packages/User/") && special(p)));
        for of_package in all.chunk_by_mut(|a, b| a.split('/').nth(1) == b.split('/').nth(1)) {
            of_package.sort_by_key(|p| special(p));
        }
        all
    }

    /// Reads settings files again after one of them changed.
    pub fn forget_settings(&self) {
        self.files.borrow_mut().clear();
        self.schemes.borrow_mut().clear();
        self.themes.borrow_mut().clear();
    }

    pub fn global_layers(&self) -> Vec<Arc<Map>> {
        vec![self.settings_file("Preferences.sublime-settings")]
    }

    pub fn global(&self) -> Settings {
        Settings::new(self.global_layers())
    }

    /// `color_scheme` and `theme` may be `auto`, with a name for each mode.
    pub fn resolve_auto(&self, settings: &Settings, key: &str) -> String {
        let name = settings.str(key).unwrap_or("");
        if name != "auto" {
            return name.to_owned();
        }
        let mode = if self.dark { "dark" } else { "light" };
        settings.str(&format!("{mode}_{key}")).unwrap_or("").to_owned()
    }

    pub fn scheme(&self, settings: &Settings) -> Rc<ColorScheme> {
        let name = self.resolve_auto(settings, "color_scheme");
        let usual = if self.dark { "Remex Dark" } else { "Remex Light" };
        self.scheme_named(&name)
            .or_else(|| self.scheme_named(&format!("{usual}.sublime-color-scheme")))
            .unwrap_or_else(|| Rc::new(ColorScheme::from_value(&Value::Null, "Fallback")))
    }

    pub fn scheme_named(&self, name: &str) -> Option<Rc<ColorScheme>> {
        if let Some(s) = self.schemes.borrow().get(name) {
            return s.clone();
        }
        let s = ColorScheme::load(&self.packages, name).map(Rc::new);
        self.schemes.borrow_mut().insert(name.to_owned(), s.clone());
        s
    }

    /// The UI theme for a color scheme, whose colors it may refer to.
    pub fn theme(&self, settings: &Settings, scheme: &ColorScheme) -> Rc<Theme> {
        let name = self.resolve_auto(settings, "theme");
        let key = format!("{name}\n{}", scheme.path);
        if let Some(t) = self.themes.borrow().get(&key) {
            return t.clone();
        }
        let t = Theme::load(&self.packages, &name, settings, scheme.vars())
            .or_else(|| Theme::load(&self.packages, "Default.sublime-theme", settings, scheme.vars()))
            .unwrap_or_else(|| Theme::from_value("", Value::Null, settings, scheme.vars()));
        let t = Rc::new(t);
        self.themes.borrow_mut().insert(key, t.clone());
        t
    }

    /// Settings of a syntax: `Python.sublime-settings` for `Python`.
    pub fn syntax_settings(&self, syntax: &str) -> Arc<Map> {
        self.settings_file(&syntax_file(syntax))
    }
}

/// The name of the files with settings for a syntax.
pub fn syntax_file(syntax: &str) -> String {
    let file = syntax.rsplit('/').next().unwrap_or(syntax);
    let stem = file.rsplit_once('.').map_or(file, |s| s.0);
    format!("{stem}.sublime-settings")
}
