//! Stops plugins that block the editor.
//!
//! Lua could count its instructions, but then each of them takes up to twice as
//! long. So a thread, which sleeps nearly all the time, looks at how long a
//! plugin runs. If that is too long, it sends a signal to the thread of the
//! editor, and the handler makes Lua stop at its next instruction. That is how
//! `lua` itself handles Ctrl+C.

use mlua::ffi;
use std::cell::{Cell, OnceCell};
use std::ffi::c_int;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, LazyLock, Once};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// A plugin that blocks the editor longer than this is stopped.
const PATIENCE: Duration = Duration::from_secs(10);
/// If it goes on, as it may catch the error, it is stopped again after this.
const AGAIN: Duration = Duration::from_millis(200);
/// Programs ignore this signal by default, and hardly any uses it.
const SIGNAL: c_int = libc::SIGURG;

static START: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Milliseconds from 1, as 0 stands for no time at all.
fn now() -> u64 {
    START.elapsed().as_millis() as u64 + 1
}

#[derive(Default)]
struct Shared {
    /// When the editor began to wait for a plugin, or 0.
    since: AtomicU64,
    /// The state that runs: that of Lua, or that of a coroutine.
    running: AtomicPtr<ffi::lua_State>,
    /// The thread waits until something runs.
    sleeps: AtomicBool,
    ended: AtomicBool,
}

impl Shared {
    fn left(&self) -> Option<Duration> {
        let since = self.since.load(SeqCst);
        (since > 0).then(|| PATIENCE.saturating_sub(Duration::from_millis(now().saturating_sub(since))))
    }

    fn is_late(&self) -> bool {
        self.left().is_some_and(|left| left.is_zero())
    }
}

thread_local! {
    /// What runs on this thread. Only set while something does.
    static CURRENT: Cell<*const Shared> = const { Cell::new(ptr::null()) };
}

fn current<'a>() -> Option<&'a Shared> {
    // SAFETY: `Watch::begin` sets it, and `Watch::end` or dropping it resets it.
    unsafe { CURRENT.get().as_ref() }
}

#[derive(Default)]
pub struct Watch {
    shared: Arc<Shared>,
    main: Cell<*mut ffi::lua_State>,
    thread: OnceCell<Option<JoinHandle<()>>>,
}

impl Watch {
    /// Has to be called before Lua runs anything of a plugin.
    pub fn install(&self, lua: &mlua::Lua) -> mlua::Result<()> {
        static HANDLER: Once = Once::new();
        LazyLock::force(&START);
        // SAFETY: `on_signal` only does what is allowed in a handler.
        HANDLER.call_once(|| unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_signal as *const () as usize;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            libc::sigaction(SIGNAL, &action, ptr::null_mut());
        });
        // SAFETY: the stack is left as it was, and these functions of Lua have
        // no upvalues, as `resume` needs it.
        unsafe {
            lua.exec_raw::<()>((), |state| {
                self.main.set(state);
                ffi::lua_getglobal(state, c"coroutine".as_ptr());
                for name in [c"resume", c"close"] {
                    ffi::lua_getfield(state, -1, name.as_ptr());
                    ffi::lua_pushcclosure(state, resume, 1);
                    ffi::lua_setfield(state, -2, name.as_ptr());
                }
                ffi::lua_pop(state, 1);
            })
        }
    }

    /// The editor waits for a plugin from now on. Returns whether it did not
    /// before, and then `end` has to follow.
    pub fn begin(&self) -> bool {
        if self.shared.since.load(SeqCst) > 0 {
            return false;
        }
        self.shared.running.store(self.main.get(), SeqCst);
        self.shared.since.store(now(), SeqCst);
        CURRENT.set(Arc::as_ptr(&self.shared));
        let thread = self.thread.get_or_init(|| {
            let shared = self.shared.clone();
            // SAFETY: this cannot fail. Dropping this ends the other thread
            // before this one can end.
            let editor = unsafe { libc::pthread_self() };
            let thread = std::thread::Builder::new().name("lua-watch".into()).stack_size(64 << 10);
            thread.spawn(move || watch(&shared, editor)).ok()
        });
        if self.shared.sleeps.swap(false, SeqCst) {
            thread.iter().for_each(|t| t.thread().unpark());
        }
        true
    }

    pub fn end(&self) {
        CURRENT.set(ptr::null());
        self.shared.since.store(0, SeqCst);
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.end();
        self.shared.ended.store(true, SeqCst);
        if let Some(thread) = self.thread.take().flatten() {
            thread.thread().unpark();
            drop(thread.join());
        }
    }
}

fn watch(shared: &Shared, editor: libc::pthread_t) {
    while !shared.ended.load(SeqCst) {
        match shared.left() {
            Some(left) if !left.is_zero() => std::thread::park_timeout(left),
            Some(_) => {
                // SAFETY: that thread waits for this one before it ends.
                unsafe { libc::pthread_kill(editor, SIGNAL) };
                std::thread::park_timeout(AGAIN);
            }
            None => {
                shared.sleeps.store(true, SeqCst);
                // Something may have begun before `sleeps` was seen.
                while shared.sleeps.load(SeqCst) && shared.left().is_none() && !shared.ended.load(SeqCst) {
                    std::thread::park();
                }
                shared.sleeps.store(false, SeqCst);
                // Most plugins are done at once. Waking up for each of them
                // would take longer than they do.
                if !shared.ended.load(SeqCst) {
                    std::thread::park_timeout(PATIENCE);
                }
            }
        }
    }
}

extern "C" fn on_signal(_: c_int) {
    let Some(shared) = current().filter(|s| s.is_late()) else { return };
    // SAFETY: this may be called in a handler, as its documentation says. The
    // state is one that runs, or is about to or did just now, so it still exists.
    unsafe { ffi::lua_sethook(shared.running.load(SeqCst), Some(stop), ffi::LUA_MASKCOUNT, 1) };
}

/// Lua calls this before its next instruction.
unsafe extern "C-unwind" fn stop(state: *mut ffi::lua_State, _: *mut ffi::lua_Debug) {
    // SAFETY: Lua makes sure that there is room for a few values. Nothing here
    // has to be dropped when `lua_error` leaves the function.
    unsafe {
        ffi::lua_sethook(state, None, 0, 0);
        // It may have been set for something that ended by itself just then.
        let Some(shared) = current().filter(|s| s.is_late()) else { return };
        shared.running.store(state, SeqCst);
        ffi::luaL_where(state, 0);
        ffi::lua_pushstring(state, c"stopped, because it blocked the editor for too long".as_ptr());
        ffi::lua_concat(state, 2);
        ffi::lua_error(state);
    }
}

/// Does a coroutine wait for the one that runs? Then it cannot be resumed or
/// closed, and the error of `close` would leave it noted as the one that runs.
unsafe fn waits(state: *mut ffi::lua_State, co: *mut ffi::lua_State) -> bool {
    let mut about = std::mem::MaybeUninit::<ffi::lua_Debug>::uninit();
    // SAFETY: this only looks whether a function is active in `co`.
    unsafe {
        co != state
            && ffi::lua_status(co) == ffi::LUA_OK
            && ffi::lua_getstack(co, 0, about.as_mut_ptr().cast()) != 0
    }
}

/// `coroutine.resume` or `coroutine.close`, which is its upvalue, and remembers
/// what runs meanwhile.
unsafe extern "C-unwind" fn resume(state: *mut ffi::lua_State) -> c_int {
    // SAFETY: the function finds its arguments where it expects them. If it
    // raises an error, nothing here has to be dropped, and no coroutine ran
    // that could be gone by now.
    unsafe {
        let Some(original) = ffi::lua_tocfunction(state, ffi::lua_upvalueindex(1)) else { return 0 };
        let co = ffi::lua_tothread(state, 1);
        if let Some(shared) = current().filter(|_| !co.is_null() && !waits(state, co)) {
            shared.running.store(co, SeqCst);
        }
        let results = original(state);
        if let Some(shared) = current() {
            shared.running.store(state, SeqCst);
        }
        results
    }
}
