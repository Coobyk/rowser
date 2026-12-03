//! rowser: the browser process. A Rune app that owns chrome UI and tabs,
//! spawning one `rowser-renderer` child per tab over a Unix socketpair.

mod bookmarks;
mod inbox;
mod input;
mod state;
mod view;

use rune::{AppSpec, Tx, Waker};
use state::{BrowserView, TabEvent};
use std::sync::Arc;

fn setup(s: &mut BrowserView, waker: Waker) {
    let hook: Arc<dyn Fn() + Send + Sync> = Arc::new(move || waker());
    s.inbox.set_wake_hook(hook);
}

fn poll(s: &mut BrowserView, _clock: f64, tx: &mut Tx) -> bool {
    let mut events: Vec<(usize, TabEvent)> = Vec::new();
    while let Some(event) = s.inbox.try_recv() { events.push(event); }
    let mut changed = s.drain_events(events);
    if s.bookmarks.has_changed() { s.bookmarks.reload(); changed = true; }
    if s.inspector_scroll_reset {
        tx.scroll_to_instant("dom-inspector", 0.0, 0.0);
        s.inspector_scroll_reset = false;
    }
    // Poll is the Rune replacement for the legacy one-second bookmarks task.
    tx.wake_after(std::time::Duration::from_secs(1));
    changed
}

fn init() -> BrowserView {
    // Rune consumes its own tooling flags; the first extra argument is the
    // browser's optional initial URL, as argv[1] was in the GPUI build.
    BrowserView::new(rune::extra_args().first().cloned())
}

fn app() -> rune::App<BrowserView> {
    let spec = AppSpec {
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(input::handle_key),
        ..AppSpec::new("Rowser", (1280.0, 800.0), init, view::view)
    };
    rune::App::new(spec)
}

fn main() {
    app().run();
}

#[cfg(test)]
mod tests;
