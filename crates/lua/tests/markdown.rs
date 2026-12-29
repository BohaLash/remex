//! Runs the package Remex Markdown Preview.

#[path = "../../editor/tests/common/mod.rs"]
mod common;

use common::Test;
use remex_config::Value;
use remex_editor::{Effect, ViewId};
use std::path::Path;

const NAME: &str = "Remex Markdown Preview";

fn start(name: &str) -> Test {
    start_with(name, &[])
}

fn start_with(name: &str, files: &[(&str, &str)]) -> Test {
    let mut t = Test::new(name);
    files.iter().for_each(|(path, text)| drop(t.file(path, text)));
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/native").join(NAME);
    for f in std::fs::read_dir(from).unwrap() {
        let f = f.unwrap();
        let text = std::fs::read_to_string(f.path()).unwrap();
        t.file(&format!("Packages/{NAME}/{}", f.file_name().to_str().unwrap()), &text);
    }
    t.app.reload_packages();
    remex_lua::install(&mut t.app);
    t.settle();
    t
}

fn page(t: &Test) -> Option<ViewId> {
    t.app.window(t.w).unwrap().tabs().find(|v| t.app.is_page(*v))
}

fn html(t: &Test) -> String {
    t.app.view(page(t).expect("has a preview")).page.as_ref().unwrap().html.to_string()
}

fn shown(t: &mut Test) -> Option<(String, bool)> {
    let v = page(t).unwrap();
    t.app.view_mut(v).page.as_mut().unwrap().show.take()
}

fn follow(t: &mut Test, href: &str) {
    let v = page(t).unwrap();
    let f = t.app.view(v).page.as_ref().unwrap().on_navigate.clone().unwrap();
    f(&mut t.app, href);
    t.settle();
}

fn toggle(t: &mut Test) {
    t.app.run("markdown_preview", &Value::Null);
    t.settle();
    assert!(t.app.console.is_empty(), "{:?}", t.app.console);
}

#[test]
fn follows_the_text() {
    let mut t = start("md-text");
    let a = t.file("a.md", "# One\n\ntext\n\n## Two\n\nmore\n");
    let b = t.file("b.md", "other *file*\n");
    let v = t.app.open_file(t.w, &a, Default::default()).unwrap();
    t.settle();
    toggle(&mut t);
    let w = t.app.window(t.w).unwrap();
    assert_eq!((w.groups.len(), w.groups[1].tabs.len(), w.focused_view()), (2, 1, Some(v)));
    assert!(html(&t).contains("<h2 id=\"line-5\">Two</h2>"), "{}", html(&t));
    assert_eq!(t.app.buffer(page(&t).unwrap()).name, "Preview of a.md");
    assert_eq!(shown(&mut t), Some(("line-1".into(), false)));

    // It changes with the text, and shows where the cursor is.
    t.run("move_to", r#"{"to": "eof"}"#);
    assert_eq!(shown(&mut t), Some(("line-7".into(), false)));
    t.type_("**new**");
    assert!(t.until(|a| {
        let v = a.window(a.active_window.unwrap()).unwrap().tabs().find(|v| a.is_page(*v)).unwrap();
        a.view(v).page.as_ref().unwrap().html.contains("<strong>new</strong>")
    }));

    // There is one for all files of the window.
    let other = t.app.open_file(t.w, &b, Default::default()).unwrap();
    t.settle();
    assert!(html(&t).contains("other <em>file</em>"));
    t.app.close_view(other);
    t.settle();
    assert!(html(&t).contains("Two"));
    toggle(&mut t);
    assert_eq!((page(&t), t.app.window(t.w).unwrap().groups.len()), (None, 1));

    // It goes away with its text, and is not there for other files.
    toggle(&mut t);
    assert!(page(&t).is_some());
    t.app.close_view(v);
    t.settle();
    assert_eq!(page(&t), None);
    t.open("", "plain");
    assert!(!t.app.is_enabled("markdown_preview", &Value::Null));
}

/// Nothing would update a preview without its package.
#[test]
fn a_preview_ends_with_the_package() {
    let mut t = start("md-unload");
    let a = t.file("a.md", "# One\n");
    t.app.open_file(t.w, &a, Default::default());
    t.settle();
    toggle(&mut t);
    assert!(page(&t).is_some());
    t.app.emit(remex_editor::plugin::Event::PackagesChanged);
    t.settle();
    assert!(page(&t).is_none());
    assert_eq!(t.app.window(t.w).unwrap().groups.len(), 1);
    toggle(&mut t);
    assert!(html(&t).contains("One"));
}

#[test]
fn links_and_pictures() {
    let mut t = start("md-links");
    let picture = t.file("a b.png", "");
    let next = t.file("sub/next.md", "# There\n\n## Part\n");
    let text = "## Ein Tést\n[a](https://x.y) [b](subl:new_file) [c](sub/next.md#part)\n\
        ![pic](a%20b.png) ![web](https://x.y/z.png) <img src=\"a b.png\" width=20 height=50% onload=x>\n\n\
        <a href=\"subl:exit\">raw</a><b style='color: red'>bold</b>\n\n<script>\nbad()\n</script>\n";
    let a = t.file("a.md", text);
    t.app.open_file(t.w, &a, Default::default());
    t.settle();
    toggle(&mut t);
    let out = html(&t);
    let body = out.split("<body>").nth(1).unwrap();
    let url = remex_config::file_url(&picture);
    assert!(body.contains(&format!("src=\"{url}\" alt=\"pic\">")), "{body}");
    assert!(body.contains(&format!("src=\"{url}\" alt=\"\" width=\"20\">")), "{body}");
    assert!(body.contains("<a href=\"https://x.y/z.png\">[web]</a>"));
    assert!(body.contains("<span>raw") && body.contains("<b>bold</b>"));
    for bad in ["bad()", "onload", "red", "exit"] {
        assert!(!body.contains(bad), "{bad}: {body}");
    }

    let tabs = t.app.window(t.w).unwrap().tabs().count();
    for href in ["subl:new_file", "file:///etc/passwd", "javascript:x", "missing.md", "sub"] {
        follow(&mut t, href);
    }
    assert_eq!(t.app.window(t.w).unwrap().tabs().count(), tabs);
    assert!(!t.app.effects.iter().any(|e| matches!(e, Effect::OpenUrl(_))));
    follow(&mut t, "https://x.y");
    assert!(t.app.effects.iter().any(|e| matches!(e, Effect::OpenUrl(u) if u == "https://x.y")));
    follow(&mut t, "#ein-t%C3%A9st");
    assert_eq!(shown(&mut t), Some(("line-1".into(), true)));
    // Files open beside it, at the heading that the link names.
    follow(&mut t, "sub/next.md#part");
    let v = t.app.focused_view().unwrap();
    assert_eq!(t.app.buffer(v).file.as_deref(), Some(&*next));
    assert_eq!(shown(&mut t), Some(("line-3".into(), true)));
}

#[test]
fn code_has_colors() {
    let mut t = start("md-code");
    let text = "x\n\n- ```rust\n  let s = \"ü<b>\"; // é\n\n  fn\n  ```\n\n```\nplain\n```\n";
    let a = t.file("a.md", text);
    t.app.open_file(t.w, &a, Default::default());
    t.settle();
    toggle(&mut t);
    let out = html(&t);
    let code = out.split("language-rust\">").nth(1).unwrap().split("</code>").next().unwrap();
    // Without the colors it is the same text.
    let mut plain = String::new();
    let mut inside = false;
    for c in code.chars() {
        match c {
            '<' => inside = true,
            '>' if inside => inside = false,
            c if !inside => plain.push(c),
            _ => {}
        }
    }
    assert_eq!(plain, "let s = &quot;ü&lt;b&gt;&quot;; // é\n\nfn\n");
    assert!(code.matches("<span style=\"color: #").count() > 2, "{code}");
    assert!(out.contains("<code>plain\n</code>"));
}

/// The cases are `Markdown`, `HTML` pairs, separated by lines of `=` and `-`.
#[test]
fn markdown_to_html() {
    let code = r#"
        local markdown = require "Remex Markdown Preview.markdown"
        remex.app_command("check", function()
          local n = 0
          for case in (remex.load_resource("Packages/Tool/cases.txt") .. "\n"):gmatch("(.-)\n==========\n") do
            local source, want = case:match("^(.-)\n%-%-%-%-%-%-+\n(.*)$")
            local got = markdown.render(source, {}):gsub("%s+$", "")
            n = n + 1
            if got ~= want then print("FAILED\n" .. source .. "\nGOT\n" .. got .. "\nWANT\n" .. want) end
          end
          print(n .. " cases")
        end)
    "#;
    let cases = include_str!("markdown.txt");
    let files = [("Packages/Tool/cases.txt", cases), ("Packages/Tool/tool.lua", code)];
    let mut t = start_with("md-html", &files);
    t.app.run("check", &Value::Null);
    let count = cases.lines().filter(|l| l.starts_with("==========")).count();
    assert_eq!(t.app.console, [format!("{count} cases")], "{}", t.app.console.join("\n"));
}

/// The editor waits for the preview, and cannot stop a search in a long text.
#[test]
fn long_texts_take_little_time() {
    let code = r##"
        local markdown = require "Remex Markdown Preview.markdown"
        remex.app_command("check", function()
          local many = function(s) return s:rep(100000 // #s) end
          local blanks = many " "
          for _, s in ipairs {
            "a" .. blanks .. "b", "# a" .. blanks .. "b", "# " .. many "#" .. "b", "a|" .. blanks .. "b\n-|-\n",
            "a" .. blanks .. "b\nc", "[a" .. blanks .. "b]", "<div>\n" .. many "<svg>", "<div>\n" .. many "<title></svg>",
          } do
            markdown.render(s, {})
          end
          print "done"
        end)
    "##;
    let mut t = start_with("md-long", &[("Packages/Tool/tool.lua", code)]);
    let since = std::time::Instant::now();
    t.app.run("check", &Value::Null);
    assert_eq!(t.app.console, ["done"]);
    assert!(since.elapsed().as_secs() < 5, "{:?}", since.elapsed());
}
