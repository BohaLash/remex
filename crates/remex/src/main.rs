//! The `remex` program: reads the command line and starts the editor, or
//! hands over to one that is running already.

mod args;
#[cfg(unix)]
mod ipc;

use args::Args;
use remex_config::{json, zip::Zip};
use remex_editor::prefs::{Bundle, Paths};
use remex_syntax::SyntaxInfo;
use std::process::ExitCode;
use std::sync::Arc;

fn bundle() -> Bundle {
    #[cfg(packs_in_app)]
    let packages = Zip::of_app("packages.pack").map(Arc::new);
    #[cfg(not(packs_in_app))]
    let packages = Zip::from_static(include_bytes!(concat!(env!("OUT_DIR"), "/packages.pack"))).map(Arc::new);
    let index = Zip::from_static(include_bytes!(concat!(env!("OUT_DIR"), "/syntaxes.pack")));
    let index = index.and_then(|z| z.read("syntaxes.json")).unwrap_or_default();
    let index = json::parse(&String::from_utf8_lossy(&index)).unwrap_or_default();
    Bundle { packages, syntaxes: index.items().iter().filter_map(SyntaxInfo::from_value).collect() }
}

/// Makes the memory manager of macOS keep fewer free pages: 6 MB less for a
/// small file. It reads this before the program runs, so that it has to be in
/// the environment already. `Info.plist` has it too.
#[cfg(unix)]
const SAVE_MEMORY: &str = "MallocSpaceEfficient";

/// Set for an editor whose terminal waits for it to start.
#[cfg(unix)]
const STARTED: &str = "REMEX_STARTED_BY_TERMINAL";

fn main() -> ExitCode {
    // Not for the programs that the editor starts.
    // Safety: there is only this thread yet.
    #[cfg(unix)]
    let is_waited_for = unsafe {
        std::env::remove_var(SAVE_MEMORY);
        std::env::var_os(STARTED).map(|_| std::env::remove_var(STARTED)).is_some()
    };
    #[cfg(not(unix))]
    let is_waited_for = false;
    let args = match Args::parse(std::env::args_os().skip(1)) {
        Ok(a) => a,
        Err(text) => {
            eprintln!("remex: {text}\nTry `remex --help`.");
            return ExitCode::from(2);
        }
    };
    if args.help {
        print!("{}", args::HELP);
        return ExitCode::SUCCESS;
    }
    if args.version {
        println!("Remex {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let paths = args.home.clone().map_or_else(Paths::new, |root| Paths { root });
    #[cfg(unix)]
    if !args.fresh {
        if let Some(code) = ipc::hand_over(&paths, &args) {
            return code;
        }
        // The shell gets its prompt back right away. Who waits for files does
        // not wait for the editor to quit.
        if !args.foreground && (args.wait || ipc::from_terminal()) {
            if let Some(code) = ipc::detach(&paths, &args) {
                return code;
            }
        } else if let Some(code) = ipc::become_first(&paths, &args) {
            return code;
        }
    }
    start(paths, args, is_waited_for)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn start(paths: Paths, args: Args, is_waited_for: bool) -> ExitCode {
    #[cfg(target_os = "linux")]
    use remex_linux as system;
    #[cfg(target_os = "macos")]
    use remex_mac as system;
    let (home, request) = (paths.clone(), args.request());
    let open = args.open.iter().map(|o| o.0.clone()).collect();
    system::run(system::Options {
        #[cfg(target_os = "linux")]
        local: paths.local(),
        preloaded: remex_editor::preload::start(paths, bundle, open, !args.fresh),
        open: Box::new(move |app| {
            app.keeps_session = !args.fresh;
            request.run(app, true, None);
        }),
        plugins: Box::new(move |app| {
            if is_waited_for {
                ipc::let_go();
            }
            // Also without plugins, to remove one that makes trouble.
            remex_store::install(app);
            if !args.fresh {
                remex_lua::install(app);
                remex_legacy::install(app);
                ipc::listen(app, &home);
            }
        }),
    });
    ExitCode::SUCCESS
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn start(_: Paths, _: Args, _: bool) -> ExitCode {
    let _ = bundle;
    eprintln!("remex: there is no user interface for this system yet");
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use super::*;
    use remex_config::Packages;
    use remex_syntax::SyntaxSet;
    use std::path::Path;

    #[test]
    fn file_names_choose_the_syntax() {
        let Bundle { packages, syntaxes } = bundle();
        let none = Path::new("/nowhere");
        let set = SyntaxSet::load(Arc::new(Packages::load(packages, none, none, &[])), syntaxes);
        for (file, name) in [
            ("a.c", "C"),
            ("a.C", "C++"),
            ("a.h", "C++"),
            ("a.m", "Objective-C"),
            ("a.M", "Objective-C++"),
            ("a.cljc", "ClojureScript"),
            ("a.PY", "Python"),
            ("Makefile", "Makefile"),
            ("a.csv", "CSV (Rainbow)"),
            ("a.tsv", "CSV (Rainbow)"),
        ] {
            assert_eq!(set.by_file_name(file).map(|s| s.name.as_str()), Some(name), "{file}");
        }
        assert!(set.by_file_name("a.nothing").is_none());
    }
}
