//! Windows: groups of tabs, panels, the side bar and overlays.

use crate::quick::Overlay;
use crate::sidebar::SideBar;
use crate::view::ViewId;
use remex_config::{Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WindowId(pub u64);

#[derive(Clone, Debug, Default)]
pub struct Group {
    pub tabs: Vec<ViewId>,
    pub active: Option<ViewId>,
    /// Tabs shown side by side with the active one.
    pub selected: Vec<ViewId>,
    /// A preview that is replaced by the next one.
    pub transient: Option<ViewId>,
}

/// Lines of a grid as fractions, and the cells between them.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub cols: Vec<f32>,
    pub rows: Vec<f32>,
    /// Column and row lines: left, top, right, bottom.
    pub cells: Vec<[usize; 4]>,
}

impl Default for Layout {
    fn default() -> Layout {
        Layout { cols: vec![0.0, 1.0], rows: vec![0.0, 1.0], cells: vec![[0, 0, 1, 1]] }
    }
}

impl Layout {
    pub fn from_value(v: &Value) -> Option<Layout> {
        let floats = |k| -> Vec<f32> {
            v.get(k).map_or(&[][..], Value::items).iter().filter_map(|n| Some(n.as_f64()? as f32)).collect()
        };
        let (cols, rows) = (floats("cols"), floats("rows"));
        let cells: Vec<[usize; 4]> = (v.get("cells")?.items().iter())
            .filter_map(|c| {
                let n: Vec<usize> =
                    c.items().iter().filter_map(|n| usize::try_from(n.as_i64()?).ok()).collect();
                let cell: [usize; 4] = n.try_into().ok()?;
                (cell[2] < cols.len() && cell[3] < rows.len()).then_some(cell)
            })
            .collect();
        (!cells.is_empty()).then_some(Layout { cols, rows, cells })
    }

    pub fn to_value(&self) -> Value {
        let floats = |v: &[f32]| Value::Array(v.iter().map(|n| Value::Float(f64::from(*n))).collect());
        let cells =
            self.cells.iter().map(|c| Value::Array(c.iter().map(|n| Value::Int(*n as i64)).collect()));
        let mut m = Map::new();
        m.insert("cols", floats(&self.cols));
        m.insert("rows", floats(&self.rows));
        m.insert("cells", Value::Array(cells.collect()));
        Value::Object(m)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Focus {
    #[default]
    Tabs,
    Panel,
    SideBar,
}

/// A place to jump back to.
#[derive(Clone, Debug, PartialEq)]
pub struct Jump {
    pub view: ViewId,
    pub file: Option<PathBuf>,
    pub at: usize,
}

pub type Submit = std::rc::Rc<dyn Fn(&mut crate::app::App, String)>;

/// The name of an empty view that is no tab, for plugins that expect one in every
/// new window. With the first change it becomes a tab.
pub const BLANK: &str = "blank";

pub struct Window {
    pub id: WindowId,
    pub groups: Vec<Group>,
    pub layout: Layout,
    pub active_group: usize,
    pub focus: Focus,
    pub side_bar: SideBar,
    pub side_bar_visible: bool,
    pub side_bar_width: f32,
    pub minimap_visible: bool,
    pub status_bar_visible: bool,
    pub tabs_visible: bool,
    pub distraction_free: bool,
    pub full_screen: bool,
    pub maximized: bool,
    /// Name of the open panel: `find`, `console`, `output.exec`…
    pub panel: Option<String>,
    pub panel_height: f32,
    /// Input fields and outputs by name.
    pub widgets: HashMap<String, ViewId>,
    /// It has or had a tab.
    pub used: bool,
    /// What gets the text of an input below an output, by the name of the
    /// input: `input.name` belongs to `output.name`.
    pub inputs: HashMap<String, Submit>,
    /// Which input of the panel has the focus.
    pub panel_input: String,
    pub overlay: Option<Overlay>,
    pub status: BTreeMap<String, String>,
    pub message: Option<(String, std::time::Instant)>,
    /// Recently used views, latest first.
    pub stack: Vec<ViewId>,
    pub stack_at: usize,
    pub jumps: Vec<Jump>,
    pub jump_at: usize,
    /// Files that were closed, with their cursor.
    pub closed: Vec<(PathBuf, usize)>,
    pub project_file: Option<PathBuf>,
    /// What the project file says, or a plugin.
    pub project: Option<Map>,
    pub build_system: String,
    pub build_variant: Option<String>,
    pub results_view: Option<ViewId>,
    pub frame: Option<[f64; 4]>,
}

impl Window {
    /// Is there nothing in the window but this one tab?
    pub fn has_only_a_tab(&self) -> bool {
        self.tabs().count() == 1 && self.side_bar.folders.is_empty()
    }

    /// Are there tabs above the text?
    pub fn has_tab_bar(&self) -> bool {
        self.tabs_visible && !self.distraction_free
    }

    pub fn new(id: WindowId) -> Window {
        Window {
            id,
            groups: vec![Group::default()],
            layout: Layout::default(),
            active_group: 0,
            focus: Focus::Tabs,
            side_bar: SideBar::default(),
            side_bar_visible: false,
            side_bar_width: 220.0,
            minimap_visible: true,
            status_bar_visible: true,
            tabs_visible: true,
            distraction_free: false,
            full_screen: false,
            maximized: false,
            panel: None,
            panel_height: 200.0,
            widgets: HashMap::new(),
            used: false,
            inputs: HashMap::new(),
            panel_input: String::new(),
            overlay: None,
            status: BTreeMap::new(),
            message: None,
            stack: vec![],
            stack_at: 0,
            jumps: vec![],
            jump_at: 0,
            closed: vec![],
            project_file: None,
            project: None,
            build_system: String::new(),
            build_variant: None,
            results_view: None,
            frame: None,
        }
    }

    pub fn active_view(&self) -> Option<ViewId> {
        self.groups.get(self.active_group)?.active
    }

    /// The view that receives typed text.
    pub fn focused_view(&self) -> Option<ViewId> {
        if let Some(o) = &self.overlay {
            return Some(o.input);
        }
        if self.focus == Focus::Panel && self.panel.is_some() {
            return self.widgets.get(&self.panel_input).copied().or(self.active_view());
        }
        self.active_view()
    }

    /// All tabs in the order they are shown.
    pub fn tabs(&self) -> impl Iterator<Item = ViewId> + '_ {
        self.groups.iter().flat_map(|g| g.tabs.iter().chain(&g.transient).copied())
    }

    pub fn group_of(&self, view: ViewId) -> Option<usize> {
        self.groups.iter().position(|g| g.tabs.contains(&view) || g.transient == Some(view))
    }

    /// Activates a tab and moves the focus to it.
    pub fn focus_view(&mut self, view: ViewId) {
        let Some(group) = self.group_of(view) else { return };
        self.active_group = group;
        let g = &mut self.groups[group];
        g.active = Some(view);
        if !g.selected.contains(&view) {
            g.selected = vec![view];
        }
        self.focus = Focus::Tabs;
        self.stack_at = 0;
        self.stack.retain(|v| *v != view);
        self.stack.insert(0, view);
    }

    /// Takes a view out of the tabs and activates a neighbour.
    pub fn remove_view(&mut self, view: ViewId, next_to_right: bool) {
        self.stack.retain(|v| *v != view);
        self.jumps.retain(|j| j.view != view || j.file.is_some());
        self.jump_at = self.jump_at.min(self.jumps.len());
        let Some(group) = self.group_of(view) else { return };
        let stack = self.stack.clone();
        let g = &mut self.groups[group];
        g.selected.retain(|v| *v != view);
        if g.transient == Some(view) {
            g.transient = None;
            if g.active == Some(view) {
                g.active = stack.iter().find(|v| g.tabs.contains(v)).copied().or(g.tabs.last().copied());
            }
        } else if let Some(i) = g.tabs.iter().position(|v| *v == view) {
            g.tabs.remove(i);
            if g.active == Some(view) {
                let at = if next_to_right { i } else { i.saturating_sub(1) };
                g.active = g.tabs.get(at.min(g.tabs.len().saturating_sub(1))).copied().or(g.transient);
            }
        }
        if let Some(a) = g.active
            && !g.selected.contains(&a)
        {
            g.selected = vec![a];
        }
    }

    pub fn set_layout(&mut self, layout: Layout) {
        let count = layout.cells.len();
        let focused = self.active_view().filter(|_| self.active_group >= count);
        while self.groups.len() > count {
            let last = self.groups.pop().expect("more groups than cells");
            let to = &mut self.groups[count - 1];
            to.tabs.extend(last.tabs);
            to.tabs.extend(last.transient);
            to.active = to.active.or(last.active);
        }
        self.groups.resize_with(count, Group::default);
        self.active_group = self.active_group.min(count - 1);
        self.layout = layout;
        if let Some(v) = focused {
            self.groups[count - 1].active = Some(v);
            self.groups[count - 1].selected = vec![v];
        }
    }

    pub fn show_message(&mut self, text: &str) {
        self.message = Some((text.to_owned(), std::time::Instant::now()));
    }

    pub fn title(&self) -> Option<String> {
        let file = self.project_file.as_ref()?;
        Some(file.file_stem()?.to_string_lossy().into_owned())
    }
}
