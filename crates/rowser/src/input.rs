use crate::state::{dlog, normalize_url, BrowserView};
use rowser_ipc::ToRenderer;
use rune::{Key, KeyEvent, Tx};

/// Browser and URL-bar keyboard behavior. Rune has no synthetic GPUI-style
/// focus path here, so the port routes keys explicitly: URL editing first,
/// then browser shortcuts, then page keys.
pub fn handle_key(s: &mut BrowserView, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let m = ev.mods;
    let ctrl = m.cmd || m.ctrl;
    let editing = s.url_editing;
    dlog(&format!("key {:?} mods cmd:{} ctrl:{} alt:{} shift:{}", ev.key, m.cmd, m.ctrl, m.alt, m.shift));

    if editing {
        match &ev.key {
            Key::Enter => {
                let url = normalize_url(&s.url_text);
                s.url_editing = false;
                s.url_anchor = None;
                let i = s.active;
                s.tabs[i].navigate(&url);
                return true;
            }
            Key::Escape => {
                s.url_editing = false;
                s.url_anchor = None;
                return true;
            }
            Key::Backspace => {
                if !s.url_delete_selection() && s.url_cursor > 0 {
                    let (lo, hi) = (s.url_byte(s.url_cursor - 1), s.url_byte(s.url_cursor));
                    s.url_text.drain(lo..hi);
                    s.url_cursor -= 1;
                }
                return true;
            }
            Key::Delete => {
                if !s.url_delete_selection() && s.url_cursor < s.url_len() {
                    let (lo, hi) = (s.url_byte(s.url_cursor), s.url_byte(s.url_cursor + 1));
                    s.url_text.drain(lo..hi);
                }
                return true;
            }
            Key::Left if !ctrl && !m.alt => { s.url_move(-1, m.shift); return true; }
            Key::Right if !ctrl && !m.alt => { s.url_move(1, m.shift); return true; }
            Key::Home => { s.url_jump(0, m.shift); return true; }
            Key::End => { s.url_jump(usize::MAX, m.shift); return true; }
            Key::Command('a') if m.cmd || m.ctrl => { s.url_select_all(); return true; }
            Key::Command(c @ ('c' | 'x')) if m.cmd || m.ctrl => {
                if let Some((lo, hi)) = s.url_selection() {
                    let (lo, hi) = (s.url_byte(lo), s.url_byte(hi));
                    let text = s.url_text[lo..hi].to_string();
                    tx.copy(text);
                    if *c == 'x' { s.url_delete_selection(); }
                }
                return true;
            }
            Key::Command('v') if m.cmd || m.ctrl => {
                tx.read_clipboard(|s: &mut BrowserView, content, _| {
                    let text = content.text();
                    if !text.is_empty() { s.url_insert(text); }
                });
                return true;
            }
            Key::Text(text) if !m.cmd && !m.ctrl => {
                s.url_insert(text);
                return true;
            }
            // Ctrl+T/W/L/R/F5 and Ctrl+digits intentionally fall through to
            // the browser shortcuts below, exactly as GPUI's bubbling did.
            _ => {}
        }
    }

    match &ev.key {
        Key::Command('t') if primary_alone(ev) => s.open_tab(),
        Key::Command('w') if primary_alone(ev) => {
            s.url_editing = false;
            s.url_anchor = None;
            s.close_tab(s.active);
        }
        Key::Command('l') if primary_alone(ev) => s.focus_url_bar(),
        Key::Command('c') if primary_alone(ev) && !editing => {
            let text = s.tabs[s.active].sel_text.clone();
            if !text.is_empty() { tx.copy(text); }
        }
        Key::Command('r') if (m.cmd || m.ctrl) && !m.alt => s.reload_active(),
        Key::Function(5) if !m.alt => s.reload_active(),
        Key::Tab if ctrl && !m.alt => {
            let n = s.tabs.len();
            let step = if m.shift { n - 1 } else { 1 };
            s.activate_tab((s.active + step) % n);
        }
        Key::Left if m.alt && !ctrl && !editing => s.history_step(-1),
        Key::Right if m.alt && !ctrl && !editing => s.history_step(1),
        Key::BrowserBack if !editing => s.history_step(-1),
        Key::BrowserForward if !editing => s.history_step(1),
        Key::Command(c @ '1'..='9') if primary_alone(ev) => {
            let n = c.to_digit(10).unwrap() as usize;
            let idx = if n == 9 { s.tabs.len() - 1 } else { n - 1 };
            s.activate_tab(idx);
        }
        _ => {
            // Page input: while the URL bar isn't editing and no accel/Alt
            // modifier is held, hand the key to the renderer.
            if !editing && !ctrl && !m.alt {
                let (key, text) = renderer_key(ev, tx);
                let shift = ev.mods.shift;
                let i = s.active;
                s.tabs[i].send(&ToRenderer::Key { key, text, shift });
            }
        }
    }
    true
}

fn primary_alone(ev: &KeyEvent) -> bool {
    let m = ev.mods;
    (m.cmd || m.ctrl) && !m.alt && !m.shift
}

/// Approximate the platform key names GPUI sent to the renderer. Rune's
/// `Key::Text` carries only produced text, so `Tx::key_base` supplies the
/// unshifted character where the platform reported one.
fn renderer_key(ev: &KeyEvent, tx: &Tx) -> (String, String) {
    let text = match &ev.key { Key::Text(t) => t.clone(), _ => String::new() };
    let key = match &ev.key {
        Key::Text(_) => tx.key_base().map(|c| c.to_ascii_lowercase().to_string()).unwrap_or_else(|| text.clone()),
        Key::Enter => "enter".into(),
        Key::Backspace => "backspace".into(),
        Key::Delete => "delete".into(),
        Key::Left => "left".into(),
        Key::Right => "right".into(),
        Key::Up => "up".into(),
        Key::Down => "down".into(),
        Key::Home => "home".into(),
        Key::End => "end".into(),
        Key::PageUp => "pageup".into(),
        Key::PageDown => "pagedown".into(),
        Key::Escape => "escape".into(),
        Key::Tab => "tab".into(),
        Key::Function(n) => format!("f{n}"),
        Key::Command(c) => c.to_string(),
        _ => return (String::new(), text),
    };
    (key, text)
}
