//! Measures how long a program takes until its window is on the screen, and
//! how much memory it and its children use then:
//! `startup [-n TIMES] [-s SECONDS] PROGRAM [ARGUMENTS…]`.
//!
//! The memory is read after SECONDS (3 by default). The process is ended after
//! every launch, so give editors a folder of their own for their data. The
//! first launch is told apart, as files may have to come from the disk.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_core_foundation::CFArray;
use objc2_core_graphics::{
    CGWindowListCreate, CGWindowListCreateDescriptionFromArray, CGWindowListOption, kCGWindowBounds,
    kCGWindowLayer, kCGWindowOwnerPID,
};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

type Info = NSDictionary<NSString, AnyObject>;

fn number(info: &Info, key: &NSString) -> f64 {
    info.objectForKey(key).and_then(|v| v.downcast::<NSNumber>().ok()).map_or(-1.0, |n| n.doubleValue())
}

/// Windows on the screen, as numbers only: descriptions of all of them would
/// take longer than what is measured.
fn windows() -> Vec<usize> {
    let Some(list) = CGWindowListCreate(CGWindowListOption::OptionOnScreenOnly, 0) else { return vec![] };
    let count = list.count();
    // The numbers are stored in place of pointers.
    (0..count).map(|i| unsafe { list.value_at_index(i) } as usize).collect()
}

/// Is one of these windows large enough for an editor, and of the process?
fn is_editor(ids: &[usize], pid: u32) -> bool {
    let mut ids: Vec<*const std::ffi::c_void> = ids.iter().map(|i| *i as *const _).collect();
    let list = unsafe {
        let ids = CFArray::new(None, ids.as_mut_ptr(), ids.len() as isize, std::ptr::null());
        CGWindowListCreateDescriptionFromArray(ids.as_deref())
    };
    let Some(list) = list else { return false };
    // Arrays, dictionaries and strings of both frameworks are the same.
    let list: &NSArray<Info> = unsafe { &*(&raw const *list).cast() };
    let key =
        |k: &'static objc2_core_foundation::CFString| -> &NSString { unsafe { &*(&raw const *k).cast() } };
    let (owner, layer, bounds) =
        unsafe { (key(kCGWindowOwnerPID), key(kCGWindowLayer), key(kCGWindowBounds)) };
    list.iter().any(|w| {
        let size = w.objectForKey(bounds).map(|b| {
            let b: Retained<Info> = unsafe { Retained::cast_unchecked(b) };
            number(&b, &NSString::from_str("Width")).min(number(&b, &NSString::from_str("Height")))
        });
        number(&w, owner) == f64::from(pid) && number(&w, layer) == 0.0 && size.is_some_and(|s| s > 200.0)
    })
}

/// Waits for the window of a process, and returns when it was there.
fn wait_for_window(pid: u32, before: &[usize]) -> Instant {
    let begin = Instant::now();
    let mut known = before.to_vec();
    loop {
        let now = windows();
        let seen = Instant::now();
        let new: Vec<usize> = now.into_iter().filter(|i| !known.contains(i)).collect();
        if (!new.is_empty() && is_editor(&new, pid)) || begin.elapsed() > Duration::from_secs(20) {
            return seen;
        }
        known.extend(new);
        std::thread::sleep(Duration::from_micros(500));
    }
}

fn children(pid: u32) -> Vec<u32> {
    let out = Command::new("/usr/bin/pgrep").args(["-P", &pid.to_string()]).output();
    let own: Vec<u32> = out
        .map(|o| String::from_utf8_lossy(&o.stdout).lines().filter_map(|l| l.parse().ok()).collect())
        .unwrap_or_default();
    own.iter().flat_map(|p| std::iter::once(*p).chain(children(*p))).collect()
}

/// What the Activity Monitor calls memory, in megabytes.
fn footprint(pid: u32) -> f64 {
    let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    let flavor = libc::RUSAGE_INFO_V4;
    let done = unsafe { libc::proc_pid_rusage(pid as i32, flavor, (&raw mut info).cast()) };
    if done == 0 { info.ri_phys_footprint as f64 / 1e6 } else { 0.0 }
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let (mut times, mut seconds) = (10, 3.0);
    while args.len() > 1 && (args[0] == "-n" || args[0] == "-s") {
        let value = args[1].parse::<f64>().expect("a number");
        if args[0] == "-n" {
            times = value as usize
        } else {
            seconds = value
        }
        args.drain(..2);
    }
    let (program, args) = args.split_first().expect("a program");
    let (mut took, mut memory) = (vec![], vec![]);
    for _ in 0..times {
        let before = windows();
        let begin = Instant::now();
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the program starts");
        let pid = child.id();
        let shown = wait_for_window(pid, &before);
        took.push((shown - begin).as_secs_f64() * 1000.0);
        std::thread::sleep(Duration::from_secs_f64(seconds));
        let family = children(pid);
        memory.push(footprint(pid) + family.iter().map(|p| footprint(*p)).sum::<f64>());
        for p in std::iter::once(pid).chain(family) {
            unsafe { libc::kill(p as i32, libc::SIGTERM) };
        }
        let begin = Instant::now();
        while child.try_wait().is_ok_and(|s| s.is_none()) {
            if begin.elapsed() > Duration::from_secs(3) {
                drop(child.kill());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let first = took.remove(0);
    let middle = |v: &mut Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v.get(v.len() / 2).copied().unwrap_or(f64::NAN)
    };
    let (low, high) = took.iter().fold((f64::MAX, 0f64), |(l, h), t| (l.min(*t), h.max(*t)));
    println!(
        "first {first:.0} ms, then {:.0} ms ({low:.0} to {high:.0}), {:.0} MB",
        middle(&mut took),
        middle(&mut memory)
    );
}
