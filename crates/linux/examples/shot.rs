//! Renders a window into a PNG without showing it, to check how things look:
//!
//! `shot OUT.png [size=1200x800] [scale=2] [title=32x81] [set=KEY:JSON]... [PATH]...
//!  [run=COMMAND:ARGS]... [type=TEXT]... [click=X,Y] [hover=X,Y] [shadow=20]`

#[cfg(target_os = "linux")]
fn main() {
    linux::main();
}

#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
mod linux {
    use remex_config::{Settings, Value, json};
    use remex_editor::layout::Measure;
    use remex_editor::prefs::{Bundle, Paths, Prefs};
    use remex_editor::{App, Platform};
    use remex_linux::fonts::{Fonts, ViewFont};
    use remex_linux::raster::{Canvas, Frame, Raster, Shown};
    use remex_ui::{Backend, Button, Ui};
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    struct System(Rc<Fonts>);

    impl Platform for System {
        fn measure(&self, s: &Settings) -> Rc<dyn Measure> {
            Rc::new(ViewFont::new(self.0.clone(), s))
        }
        fn clipboard(&self) -> Option<String> {
            None
        }
        fn set_clipboard(&self, _: &str) {}
        fn check_spelling(
            &self,
            _texts: Vec<String>,
            _language: Option<String>,
            _done: remex_editor::spell::Checked,
        ) {
        }
        fn waker(&self) -> Arc<dyn Fn() + Send + Sync> {
            Arc::new(|| {})
        }
    }

    fn home(settings: &str) -> PathBuf {
        let home = std::env::temp_dir().join(format!("remex-shot-{}", std::process::id()));
        let to = home.join("Packages");
        std::fs::create_dir_all(to.join("User")).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages");
        // Packages from elsewhere replace those of the same name.
        let mut dirs: Vec<PathBuf> = std::env::var_os("REMEX_EXTRA").map(PathBuf::from).into_iter().collect();
        dirs.extend([root.join("vendor"), root.join("core")]);
        for dir in dirs {
            for e in std::fs::read_dir(dir).unwrap().flatten().filter(|e| e.path().is_dir()) {
                drop(std::os::unix::fs::symlink(e.path().canonicalize().unwrap(), to.join(e.file_name())));
            }
        }
        std::fs::write(to.join("User/Preferences.sublime-settings"), settings).unwrap();
        home
    }

    pub fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let out = args.first().expect("a file to write").clone();
        let get =
            |k: &str| args.iter().filter_map(|a| a.strip_prefix(k)?.strip_prefix('=')).collect::<Vec<_>>();
        let pair = |s: &str, by: char| -> (f32, f32) {
            let (a, b) = s.split_once(by).expect("two numbers");
            (a.parse().unwrap(), b.parse().unwrap())
        };
        let size = get("size").first().map_or((1200.0, 800.0), |s| pair(s, 'x'));
        let scale: f32 = get("scale").first().map_or(2.0, |s| s.parse().unwrap());
        let list: Vec<String> = get("set")
            .iter()
            .map(|s| {
                let (k, v) = s.split_once(':').unwrap();
                format!("\"{k}\": {v}")
            })
            .collect();
        let home = home(&format!("{{{}}}", list.join(",")));
        let fonts = Rc::new(Fonts::new([None, None]).unwrap());
        let prefs = Prefs::load(Paths { root: home.clone() }, Bundle::default());
        let mut app = App::new(prefs, Box::new(System(fonts.clone())));
        app.load_metadata();
        let w = app.new_window();
        let mut ui = Ui::new(w);
        (ui.size, ui.scale) = (size, scale);
        // The height of the title bar, and where the buttons in it end.
        ui.title_bar = get("title").first().map_or((0.0, 0.0), |s| pair(s, 'x'));
        let settle = |app: &mut App, ui: &mut Ui| {
            for _ in 0..12 {
                app.wait(Duration::from_millis(15));
                app.run_tasks();
                ui.draw(app, &*fonts);
            }
        };
        settle(&mut app, &mut ui);
        for a in &args[1..] {
            let (k, v) = a.split_once('=').unwrap_or(("open", a));
            match k {
                "open" => app.open_paths(w, &[std::fs::canonicalize(v).expect("a file")], true),
                "run" => {
                    let (name, args) = v.split_once(':').unwrap_or((v, "null"));
                    assert!(app.run(name, &json::parse(args).unwrap_or(Value::Null)), "{name} did not run");
                }
                "type" => drop(v.chars().map(|c| app.type_text(w, &c.to_string())).count()),
                "click" => {
                    let at = pair(v, ',');
                    ui.mouse_down(&mut app, at, Button::Left, 1, 0);
                    ui.mouse_up(&mut app, at, false);
                }
                "hover" => ui.mouse_move(&mut app, pair(v, ',')),
                _ => {}
            }
            settle(&mut app, &mut ui);
        }
        let begin = Instant::now();
        ui.draw(&mut app, &*fonts);
        eprintln!("drawn in {:?}, {} shapes", begin.elapsed(), ui.scene.instances.len());
        let (pw, ph) = ((size.0 * scale) as usize, (size.1 * scale) as usize);
        let frame = match get("shadow").first() {
            Some(m) => {
                let m = (m.parse::<f32>().unwrap() * scale) as usize;
                Frame { margin: [m; 4], radius: (10.0 * scale) as usize, focused: true, scale }
            }
            None => Frame::default(),
        };
        let mut raster = Raster::default();
        raster.upload(&fonts.atlas, fonts.generation());
        let (bw, bh) = frame.size((pw, ph));
        let mut pixels = vec![0u32; bw * bh];
        for _ in 0..3 {
            let (begin, mut shown) = (Instant::now(), Shown::default());
            raster.plan(&ui.scene, (pw, ph), frame, &shown);
            let planned = begin.elapsed();
            raster.draw(&ui.scene, Canvas { pixels: &mut pixels, stride: bw }, &mut shown);
            eprintln!("planned in {planned:?}, all in {:?}", begin.elapsed());
        }
        let pixels: Vec<u8> = pixels
            .iter()
            .flat_map(|p| {
                let [b, g, r, a] = p.to_le_bytes();
                let c = |c: u8| (u32::from(c) * 255 / u32::from(a.max(1))).min(255) as u8;
                [c(r), c(g), c(b), a]
            })
            .collect();
        let (pw, ph) = (bw, bh);
        std::fs::write(&out, png(&pixels, pw, ph)).unwrap();
        std::fs::remove_dir_all(home).unwrap();
    }

    fn png(rgba: &[u8], w: usize, h: usize) -> Vec<u8> {
        let mut raw = Vec::with_capacity(rgba.len() + h);
        for row in rgba.chunks_exact(w * 4) {
            raw.push(0);
            raw.extend_from_slice(row);
        }
        let mut head = vec![];
        head.extend((w as u32).to_be_bytes());
        head.extend((h as u32).to_be_bytes());
        head.extend([8, 6, 0, 0, 0]);
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        for (name, data) in [
            (b"IHDR", head),
            (b"IDAT", miniz_oxide::deflate::compress_to_vec_zlib(&raw, 4)),
            (b"IEND", vec![]),
        ] {
            out.extend((data.len() as u32).to_be_bytes());
            let body = [&name[..], &data].concat();
            let crc = body.iter().fold(!0u32, |mut c, b| {
                c ^= u32::from(*b);
                (0..8).for_each(|_| c = if c & 1 == 1 { c >> 1 ^ 0xEDB8_8320 } else { c >> 1 });
                c
            });
            out.extend(&body);
            out.extend((!crc).to_be_bytes());
        }
        out
    }
}
