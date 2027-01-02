//! A stop before each load and store of a publisher in a log, for the search of schedules
//! of work item 918. Built with `--cfg cavalry_steps` alone: in every other build the
//! macros below are empty, so no message passes through any of it.

use std::cell::{Cell, RefCell};

type Hook = Box<dyn FnMut(&'static str, bool)>;

thread_local! {
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
    static BROKEN: Cell<&'static str> = const { Cell::new("") };
}

/// What this thread calls before each step, with the step's name and whether what stands
/// there is not this publisher's own.
pub fn set_hook(hook: Option<Hook>) {
    HOOK.with(|cell| *cell.borrow_mut() = hook);
}

/// The rules that this thread's code goes without, with " and " between two.
pub fn set_broken(rule: &'static str) {
    BROKEN.with(|cell| cell.set(rule));
}

/// Whether this thread's code goes without `rule`.
pub fn broken(rule: &str) -> bool {
    BROKEN.with(Cell::get).split(" and ").any(|without| without == rule)
}

thread_local! {
    static FAILING: Cell<u32> = const { Cell::new(0) };
}

/// The next `tries` of a client's lock that would take it fail.
pub fn set_failing(tries: u32) {
    FAILING.with(|cell| cell.set(tries));
}

/// Whether this try of a lock fails.
pub fn fails() -> bool {
    FAILING.with(|cell| {
        let left = cell.get();
        cell.set(left.saturating_sub(1));
        left > 0
    })
}

/// The stop.
pub fn step(name: &'static str, wrong: bool) {
    HOOK.with(|cell| {
        if let Some(hook) = cell.borrow_mut().as_mut() {
            hook(name, wrong);
        }
    });
}
