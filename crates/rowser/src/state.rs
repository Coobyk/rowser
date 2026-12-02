use crate::bookmarks::Bookmarks;
use crate::inbox;
use rowser_ipc::{read_frame, write_frame, ToBrowser, ToRenderer};
use rune::Pixels;
use std::io::Write;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread;

pub const CHROME_PX: f32 = 72.0;
pub const INSPECTOR_PX: f32 = 320.0;
pub const DOM_DUMP_LINE_CAP: usize = 600;

pub fn webview_viewport(width: f32, height: f32, scale: f32, inspector: bool) -> (u32, u32) {
    let width = if inspector { width - INSPECTOR_PX } else { width };
    ((width * scale).max(64.0) as u32, ((height - CHROME_PX) * scale).max(64.0) as u32)
}

pub fn active_after_close(active: usize, closed: usize, remaining: usize) -> usize {
    let active = if closed < active { active - 1 } else { active };
    active.min(remaining - 1)
}

pub fn new_tab_location(id: usize, initial_url: Option<&str>) -> (String, bool) {
    let url = initial_url.map(normalize_url).unwrap_or_else(|| format!("rowser://newtab/{id}"));
    (url, initial_url.is_none())
}

pub fn is_new_tab_url(url: &str, id: usize) -> bool { url == format!("rowser://newtab/{id}") }

pub fn narrow_tab_width(viewport: f32, rem: f32, count: usize) -> Option<f32> {
    if count <= 1 { return None; }
    // Budget for the strip padding, new-tab button, and gap after each chip.
    let available = viewport - rem * (3.0 + 0.25 * count as f32);
    let width = available / count as f32;
    (width < 104.0).then(|| width.max(80.0))
}

pub fn inspector_lines(dump: &str) -> Vec<&str> {
    let mut lines = dump.lines();
    let mut visible: Vec<_> = lines.by_ref().take(DOM_DUMP_LINE_CAP).collect();
    if lines.next().is_some() { visible.push("… truncated"); }
    visible
}

/// ~/.config/rowser, creating it on first use.
pub fn config_dir() -> PathBuf {
    let d = PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config/rowser");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Append a timestamped line to the shared event log (renderer writes the same file).
pub fn dlog(msg: &str) {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as f64 / 1000.0)
        .unwrap_or(0.0);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open("/tmp/rowser-events.log") {
        let _ = writeln!(f, "{t:.3} [browser] {msg}");
    }
}

pub fn record_history(url: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(config_dir().join("history.txt")) {
        let _ = writeln!(f, "{url}");
    }
}

/// Turn user-typed text into a URL: keep schemes, guess https for hosts,
/// treat existing paths as file://.
pub fn normalize_url(input: &str) -> String {
    let s = input.trim();
    if s.contains("://") || s == "about:blank" { return s.to_string(); }
    if std::path::Path::new(s).exists() { return format!("file://{s}"); }
    format!("https://{s}")
}

/// Swap the renderer's BGRA byte order into the straight-alpha RGBA order
/// `rune::Pixels` expects. Alpha is effectively opaque in current renderer output.
pub fn bgra_to_rgba(bgra: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bgra.len());
    for px in bgra.chunks_exact(4) { out.extend_from_slice(&[px[2], px[1], px[0], px[3]]); }
    out
}

pub enum TabEvent {
    Msg(ToBrowser),
    Disconnected,
}

impl TabEvent {
    /// Whether handling this event should produce another paint.
    pub fn needs_repaint(&self, inspector_open: bool) -> bool {
        match self {
            TabEvent::Disconnected => true,
            TabEvent::Msg(msg) => match msg {
                ToBrowser::Pong(_) | ToBrowser::LoadDone | ToBrowser::SelText(_) | ToBrowser::Log(_) => false,
                ToBrowser::DomDump(_) => inspector_open,
                _ => true,
            },
        }
    }
}

pub struct Tab {
    pub id: usize,
    pub child: Option<Child>,
    pub ipc_out: Option<UnixStream>,
    /// RUNE-PORT: GPUI manually retired old atlas allocations; Rune `Pixels`
    /// handles replacement internally, so no displayed-frame eviction ring exists.
    pub frame: Option<Pixels>,
    /// Persistent BGRA framebuffer + its size — `Frame` replaces it,
    /// `FrameRegion` composites into it, `ScrollDelta` shifts it.
    pub pixels: Vec<u8>,
    pub buf_size: (u32, u32),
    pub title: String,
    pub url: String,
    pub alive: bool,
    pub history: Vec<String>,
    pub hist: usize,
    pub sel_text: String,
}

impl Drop for Tab {
    fn drop(&mut self) { self.stop_renderer(); }
}

impl Tab {
    pub fn new(id: usize, url: String) -> Self {
        Self {
            id,
            child: None,
            ipc_out: None,
            frame: None,
            pixels: Vec::new(),
            buf_size: (0, 0),
            title: "New Tab".into(),
            url: url.clone(),
            alive: false,
            history: vec![url],
            hist: 0,
            sel_text: String::new(),
        }
    }

    pub fn shut_down(mut self) { self.send(&ToRenderer::Shutdown); }

    pub fn stop_renderer(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            // Waiting for process exit must not stall the UI thread.
            thread::spawn(move || {
                if let Err(err) = child.wait() { eprintln!("failed to reap renderer: {err}"); }
            });
        }
    }

    pub fn send(&mut self, msg: &ToRenderer) {
        if let Some(out) = &mut self.ipc_out { let _ = write_frame(out, &msg.encode()); }
    }

    /// Rebuild `frame` from the persistent buffer after a composite.
    pub fn refresh_frame(&mut self) {
        let (w, h) = self.buf_size;
        if w == 0 || h == 0 || self.pixels.len() != w as usize * h as usize * 4 { return; }
        let frame = match &self.frame {
            Some(p) => p.clone(),
            None => Pixels::new(),
        };
        frame.set(w, h, bgra_to_rgba(&self.pixels));
        self.frame = Some(frame);
    }

    /// Composite a BGRA sub-rect into the persistent buffer at (x,y).
    pub fn blit(&mut self, x: u32, y: u32, w: u32, h: u32, px: &[u8]) {
        let (bw, bh) = self.buf_size;
        if bw == 0 || bh == 0 || x >= bw || y >= bh || w > bw - x || h > bh - y || px.len() != w as usize * h as usize * 4 { return; }
        let stride = bw as usize * 4;
        let row_bytes = w as usize * 4;
        for row in 0..h as usize {
            let dst = (y as usize + row) * stride + x as usize * 4;
            let src = row * row_bytes;
            self.pixels[dst..dst + row_bytes].copy_from_slice(&px[src..src + row_bytes]);
        }
    }

    /// Shift the stored frame by `dy` device px (positive = content moved
    /// up — scrolling down), then composite the newly exposed strip.
    pub fn scroll_blit(&mut self, dy: i32, x: u32, y: u32, w: u32, h: u32, px: &[u8]) {
        let (bw, _bh) = self.buf_size;
        if bw == 0 { return; }
        let stride = bw as usize * 4;
        let d = dy.unsigned_abs() as usize * stride;
        let len = self.pixels.len();
        if dy > 0 && d < len { self.pixels.copy_within(d.., 0); }
        else if dy < 0 && d < len { self.pixels.copy_within(..len - d, d); }
        self.blit(x, y, w, h, px);
    }

    /// Navigate, recording the visit in history (drops forward entries).
    pub fn navigate(&mut self, url: &str) {
        dlog(&format!("navigate {url}"));
        self.record_visit(url);
        record_history(url);
        self.send(&ToRenderer::Navigate(url.to_string()));
    }

    pub fn record_visit(&mut self, url: &str) {
        self.url = url.to_string();
        self.sel_text.clear();
        self.history.truncate(self.hist + 1);
        self.history.push(url.to_string());
        self.hist = self.history.len() - 1;
    }

    pub fn set_title(&mut self, mut title: String) {
        if title.contains(['\r', '\n']) { title = title.split_ascii_whitespace().collect::<Vec<_>>().join(" "); }
        self.title = if title.is_empty() { self.url.clone() } else { title };
    }

    pub fn commit_url(&mut self, url: String) {
        self.history[self.hist] = url.clone();
        self.url = url;
    }

    pub fn go(&mut self, idx: usize) {
        if idx < self.history.len() {
            self.hist = idx;
            self.url = self.history[idx].clone();
            self.sel_text.clear();
            self.send(&ToRenderer::Navigate(self.url.clone()));
        }
    }
}

pub struct BrowserView {
    pub bookmarks: Bookmarks,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub next_id: usize,
    pub outbox: inbox::Sender<(usize, TabEvent)>,
    pub inbox: inbox::Receiver<(usize, TabEvent)>,
    pub last_viewport: (u32, u32),
    pub logs: Vec<String>,
    pub url_text: String,
    /// Caret position in `url_text`, as a *char* index.
    pub url_cursor: usize,
    /// Selection anchor (char index); `Some(anchor) != url_cursor` means the
    /// range between anchor and cursor is selected.
    pub url_anchor: Option<usize>,
    pub url_editing: bool,
    pub inspector: bool,
    pub dom_dump: String,
    /// Request consumed by poll/Tx to reset inspector scroll.
    pub inspector_scroll_reset: bool,
    /// In-progress page-text drag: anchor point in document-space device px.
    pub drag: Option<(f32, f32)>,
    /// CSS cursor keyword the active page last asked for.
    pub page_cursor: String,
    initial_url: Option<String>,
}

impl BrowserView {
    pub fn new(initial_url: Option<String>) -> Self {
        let (outbox, inbox) = inbox::channel();
        let mut view = Self::without_tabs(Bookmarks::new(config_dir().join("bookmarks.txt")), outbox);
        view.inbox = inbox;
        view.initial_url = initial_url.clone();
        view.open_tab_at(initial_url.as_deref());
        view
    }

    pub fn without_tabs(bookmarks: Bookmarks, outbox: inbox::Sender<(usize, TabEvent)>) -> Self {
        let (_, inbox) = inbox::channel();
        Self {
            bookmarks,
            tabs: Vec::new(),
            active: 0,
            next_id: 0,
            outbox,
            inbox,
            last_viewport: (1280, 720),
            logs: Vec::new(),
            url_text: "rowser://newtab/0".into(),
            url_cursor: 0,
            url_anchor: None,
            url_editing: false,
            inspector: false,
            dom_dump: String::new(),
            inspector_scroll_reset: false,
            drag: None,
            page_cursor: "auto".into(),
            initial_url: None,
        }
    }

    pub fn active_tab(&self) -> &Tab { &self.tabs[self.active] }
    pub fn active_tab_mut(&mut self) -> &mut Tab { &mut self.tabs[self.active] }

    fn spawn_renderer() -> Option<(Child, UnixStream, UnixStream)> {
        let (parent, child_end) = UnixStream::pair().ok()?;
        let reader = parent.try_clone().ok()?;
        let child_out = child_end.try_clone().ok()?;
        let exe = std::env::current_exe().ok()?.with_file_name("rowser-renderer");
        let mut cmd = Command::new(exe);
        cmd.stdin(Stdio::from(OwnedFd::from(child_end)))
            .stdout(Stdio::from(OwnedFd::from(child_out)));
        if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open("/tmp/rowser-renderer-stderr.log") {
            cmd.stderr(Stdio::from(f));
        }
        let child = cmd.spawn().ok()?;
        Some((child, reader, parent))
    }

    pub fn launch_tab(&self, id: usize, url: String) -> Tab {
        let mut tab = Tab::new(id, url);
        if let Some((child, reader, out)) = Self::spawn_renderer() {
            tab.child = Some(child);
            tab.ipc_out = Some(out);
            tab.alive = true;
            let tx = self.outbox.clone();
            thread::spawn(move || reader_loop(id, reader, tx));
            tab.send(&ToRenderer::ResizeViewport { width: self.last_viewport.0, height: self.last_viewport.1 });
        }
        tab
    }

    pub fn open_tab(&mut self) { self.open_tab_at(None); }

    pub fn open_tab_at(&mut self, initial_url: Option<&str>) {
        dlog("open_tab (ctrl+t / +)");
        let id = self.next_id;
        self.next_id += 1;
        let (url, editing) = new_tab_location(id, initial_url);
        let mut tab = self.launch_tab(id, url.clone());
        if tab.alive {
            record_history(&url);
            tab.send(&ToRenderer::Navigate(url.clone()));
        } else {
            tab.title = "spawn failed".into();
        }
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        self.dom_dump.clear();
        self.inspector_scroll_reset = true;
        self.url_text = url;
        self.url_editing = editing;
        self.url_cursor = 0;
        self.url_anchor = None;
        if editing { self.url_select_all(); }
    }

    // --- URL bar text editing -------------------------------------------

    pub fn url_len(&self) -> usize { self.url_text.chars().count() }

    pub fn url_byte(&self, i: usize) -> usize {
        self.url_text.char_indices().nth(i).map(|(b, _)| b).unwrap_or(self.url_text.len())
    }

    /// Selected char range `(start, end)`, end exclusive — `None` when collapsed.
    pub fn url_selection(&self) -> Option<(usize, usize)> {
        let a = self.url_anchor?;
        if a == self.url_cursor { None } else { Some((a.min(self.url_cursor), a.max(self.url_cursor))) }
    }

    pub fn url_select_all(&mut self) {
        self.url_anchor = Some(0);
        self.url_cursor = self.url_len();
    }

    /// Delete the selected range if there is one. Returns whether a selection existed.
    pub fn url_delete_selection(&mut self) -> bool {
        let Some((s, e)) = self.url_selection() else {
            self.url_anchor = None;
            return false;
        };
        self.url_text.drain(self.url_byte(s)..self.url_byte(e));
        self.url_cursor = s;
        self.url_anchor = None;
        true
    }

    /// Insert text at the caret, replacing any selection.
    pub fn url_insert(&mut self, s: &str) {
        self.url_delete_selection();
        let b = self.url_byte(self.url_cursor);
        self.url_text.insert_str(b, s);
        self.url_cursor += s.chars().count();
    }

    /// Move the caret by `delta` chars. Shift extends; otherwise selection collapses.
    pub fn url_move(&mut self, delta: isize, shift: bool) {
        let len = self.url_len() as isize;
        let next = (self.url_cursor as isize + delta).clamp(0, len) as usize;
        if shift {
            self.url_anchor.get_or_insert(self.url_cursor);
            self.url_cursor = next;
        } else if let Some((s, e)) = self.url_selection() {
            self.url_cursor = if delta < 0 { s } else { e };
            self.url_anchor = None;
        } else {
            self.url_cursor = next;
        }
    }

    /// Jump the caret to `pos` (clamped); shift extends the selection.
    pub fn url_jump(&mut self, pos: usize, shift: bool) {
        let pos = pos.min(self.url_len());
        if shift { self.url_anchor.get_or_insert(self.url_cursor); } else { self.url_anchor = None; }
        self.url_cursor = pos;
    }

    pub fn respawn_tab(&mut self, idx: usize) {
        let id = self.next_id;
        self.next_id += 1;
        let url = self.tabs[idx].url.clone();
        let mut fresh = self.launch_tab(id, url.clone());
        if fresh.alive {
            fresh.history = self.tabs[idx].history.clone();
            fresh.hist = self.tabs[idx].hist;
            fresh.send(&ToRenderer::Navigate(url));
        }
        let old = std::mem::replace(&mut self.tabs[idx], fresh);
        old.shut_down();
        if idx == self.active {
            self.dom_dump.clear();
            self.inspector_scroll_reset = true;
        }
    }

    pub fn close_tab(&mut self, idx: usize) {
        dlog(&format!("close_tab {idx}"));
        let active_id = self.tabs[self.active].id;
        self.tabs.remove(idx).shut_down();
        if self.tabs.is_empty() {
            self.open_tab();
        } else {
            self.active = active_after_close(self.active, idx, self.tabs.len());
            if self.tabs[self.active].id != active_id { self.refresh_inspector(); }
        }
    }

    // --- Tab/page ops shared by buttons and keyboard shortcuts -----------

    /// Switch to tab `idx`, leaving URL-bar edit mode so the bar reflects it.
    pub fn activate_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() { return; }
        self.url_editing = false;
        self.url_anchor = None;
        self.set_active_tab(idx);
    }

    pub fn set_active_tab(&mut self, idx: usize) {
        if self.active != idx {
            self.active = idx;
            self.refresh_inspector();
        }
    }

    pub fn refresh_inspector(&mut self) {
        self.dom_dump.clear();
        self.inspector_scroll_reset = true;
        if self.inspector { self.tabs[self.active].send(&ToRenderer::DomDump); }
    }

    pub fn history_step(&mut self, delta: isize) {
        let i = self.active;
        let next = self.tabs[i].hist as isize + delta;
        if next >= 0 { self.tabs[i].go(next as usize); }
    }

    pub fn reload_active(&mut self) {
        let i = self.active;
        if self.tabs[i].alive {
            let url = self.tabs[i].url.clone();
            self.tabs[i].send(&ToRenderer::Reload(url));
        } else {
            self.respawn_tab(i);
        }
    }

    /// Focus/select the URL bar — Ctrl+L. A typed in-progress edit is kept.
    pub fn focus_url_bar(&mut self) {
        if !self.url_editing { self.url_text = self.tabs[self.active].url.clone(); }
        self.url_editing = true;
        self.url_select_all();
    }

    /// Handle a batch of renderer events. `events` is collected by the poll
    /// loop first, avoiding a self-borrow through the shared receiver.
    pub fn drain_events<I>(&mut self, events: I) -> bool
    where I: IntoIterator<Item = (usize, TabEvent)> {
        let mut changed = false;
        for (id, event) in events {
            let is_active = self.tabs.get(self.active).is_some_and(|t| t.id == id);
            let is_inspected = is_active && self.inspector;
            let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else { continue };
            changed |= event.needs_repaint(is_inspected);
            match event {
                TabEvent::Msg(msg) => match msg {
                    ToBrowser::Pong(_) => {}
                    ToBrowser::LoadStarted => {
                        tab.title = "Loading…".into();
                        if is_active {
                            self.dom_dump.clear();
                            self.inspector_scroll_reset = true;
                        }
                    }
                    ToBrowser::NavigationCommitted(url) => {
                        tab.commit_url(url);
                        if !self.url_editing && is_active { self.url_text = tab.url.clone(); }
                    }
                    ToBrowser::Title(t) => {
                        tab.set_title(t);
                        if is_inspected { tab.send(&ToRenderer::DomDump); }
                        if !self.url_editing && is_active { self.url_text = tab.url.clone(); }
                    }
                    ToBrowser::Frame { width, height, pixels } => {
                        tab.buf_size = (width, height);
                        tab.pixels = pixels;
                        tab.refresh_frame();
                    }
                    ToBrowser::FrameRegion { x, y, width, height, pixels } => {
                        tab.blit(x, y, width, height, &pixels);
                        tab.refresh_frame();
                    }
                    ToBrowser::ScrollDelta { dy, x, y, width, height, pixels } => {
                        tab.scroll_blit(dy, x, y, width, height, &pixels);
                        tab.refresh_frame();
                    }
                    ToBrowser::LoadDone => {}
                    ToBrowser::NavigationRequest(url) => tab.navigate(&url),
                    ToBrowser::DomDump(text) => {
                        if is_inspected { self.dom_dump = text; }
                    }
                    ToBrowser::SelText(t) => tab.sel_text = t,
                    ToBrowser::Cursor(css) => self.page_cursor = css,
                    ToBrowser::Log(m) => self.logs.push(format!("tab {id}: {m}")),
                },
                TabEvent::Disconnected => {
                    tab.stop_renderer();
                    tab.alive = false;
                    tab.ipc_out = None;
                    tab.frame = None;
                    tab.pixels.clear();
                    tab.buf_size = (0, 0);
                    tab.title = "crashed".into();
                    if is_active {
                        self.dom_dump.clear();
                        self.inspector_scroll_reset = true;
                    }
                }
            }
        }
        changed
    }

    pub fn viewport_changed(&mut self, w: u32, h: u32) {
        if (w, h) == self.last_viewport { return; }
        self.last_viewport = (w, h);
        for tab in &mut self.tabs {
            tab.send(&ToRenderer::ResizeViewport { width: w, height: h });
        }
    }
}

pub fn reader_loop(id: usize, mut reader: UnixStream, tx: inbox::Sender<(usize, TabEvent)>) {
    loop {
        match read_frame(&mut reader) {
            Ok(payload) => match ToBrowser::decode(&payload) {
                Ok(msg) => {
                    if tx.send((id, TabEvent::Msg(msg))).is_err() { break; }
                }
                Err(_) => {
                    if tx.send((id, TabEvent::Msg(ToBrowser::Log("bad frame".into())))).is_err() { break; }
                }
            },
            Err(_) => {
                let _ = tx.send((id, TabEvent::Disconnected));
                break;
            }
        }
    }
}
