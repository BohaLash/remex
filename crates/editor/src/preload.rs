//! What can be read before there is an application: done on another thread
//! while the system prepares the first window.

use crate::highlight::Highlighter;
use crate::keymap::Keymap;
use crate::mousemap::Mousemap;
use crate::prefs::{Bundle, Paths, Prefs};
use crate::project::SESSION;
use crate::sidebar::text_path;
use remex_config::{Map, Packages, Value, json};
use remex_syntax::SyntaxSet;
use remex_text::Rope;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

pub struct Preloaded {
    pub(crate) paths: Paths,
    pub(crate) bundle: Bundle,
    pub(crate) packages: Arc<Packages>,
    pub(crate) syntaxes: Arc<SyntaxSet>,
    pub(crate) keymap: Keymap,
    pub(crate) mousemap: Mousemap,
    pub(crate) files: HashMap<String, Arc<Map>>,
    pub(crate) errors: Vec<String>,
    pub(crate) good: HashMap<String, Map>,
    pub session: Option<Value>,
}

/// Starts to load everything. After that, the syntaxes of the files that will
/// be on the screen are compiled.
pub fn start(
    paths: Paths,
    bundle: impl FnOnce() -> Bundle + Send + 'static,
    mut open: Vec<PathBuf>,
    with_session: bool,
) -> Receiver<Preloaded> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let session =
            with_session.then(|| std::fs::read_to_string(paths.local().join(SESSION)).ok()).flatten();
        let session = session.and_then(|t| json::parse(&t).ok());
        let prefs = Prefs::load(paths, bundle());
        prefs.global();
        if let Some(s) = &session {
            open.extend(active_files(s));
        }
        let (syntaxes, metadata) = (prefs.syntaxes.clone(), prefs.metadata.clone());
        let sent = tx.send(prefs.into_preloaded(session));
        if sent.is_ok() {
            for f in open.iter().take(8) {
                warm_up(&syntaxes, &metadata, f);
            }
        }
    });
    rx
}

/// The files that the windows of a session show.
fn active_files(session: &Value) -> Vec<PathBuf> {
    let list = |v: &Value, k: &str| v.get(k).map_or(vec![], |v| v.items().to_vec());
    let groups = list(session, "windows").iter().flat_map(|w| list(w, "groups")).collect::<Vec<_>>();
    let active = |g: &Value| {
        let i = g.get("active").and_then(Value::as_i64).unwrap_or(0);
        list(g, "views").get(i as usize)?.str("file").map(text_path)
    };
    groups.iter().filter_map(active).collect()
}

/// Parses the beginning of a file, which compiles the rules that it needs.
fn warm_up(set: &Arc<SyntaxSet>, meta: &Arc<crate::metadata::Metadata>, path: &Path) {
    let mut start = vec![];
    // Opening a pipe may take forever.
    if !path.is_file() {
        return;
    }
    let Ok(f) = std::fs::File::open(path) else { return };
    if !f.metadata().is_ok_and(|m| m.is_file()) || f.take(4096).read_to_end(&mut start).is_err() {
        return;
    }
    let text = String::from_utf8_lossy(&start).into_owned();
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
    let Some(s) = set.detect(name.as_deref(), text.lines().next().unwrap_or("")) else { return };
    let rope = Rope::from(text.as_str());
    let mut h = Highlighter::new(set.clone(), meta.clone(), &s.path, &rope);
    h.advance(&rope, 60, Duration::from_millis(100));
}
