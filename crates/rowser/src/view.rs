use crate::state::{inspector_lines, narrow_tab_width, BrowserView, CHROME_PX, INSPECTOR_PX};
use rowser_ipc::ToRenderer;
use rune::{col, el, row, text, type_, Color, Cursor, Cx, El, Phase, ScrollSpec, SurfaceFit};

pub fn rgb(hex: u32) -> Color {
    rune::color::hex(&format!("#{hex:06x}")).unwrap()
}

/// Map the renderer's CSS cursor keyword to Rune's cursor vocabulary.
pub fn css_cursor(css: &str) -> Cursor {
    match css.trim() {
        "pointer" => Cursor::Pointer,
        "text" | "vertical-text" => Cursor::Text,
        "crosshair" => Cursor::Crosshair,
        "grab" => Cursor::Grab,
        "grabbing" => Cursor::Grabbing,
        "not-allowed" => Cursor::NotAllowed,
        "alias" => Cursor::Alias,
        "copy" => Cursor::Copy,
        "w-resize" | "e-resize" | "ew-resize" | "col-resize" => Cursor::ResizeEw,
        "n-resize" | "s-resize" | "ns-resize" | "row-resize" => Cursor::ResizeNs,
        "nesw-resize" => Cursor::ResizeNesw,
        "nwse-resize" => Cursor::ResizeNwse,
        "none" => Cursor::Hidden,
        // RUNE-PORT: Rune has no contextual-menu cursor variant; use the arrow.
        _ => Cursor::Default,
    }
}

fn nav_button(label: &'static str, enabled: bool, color: Color, f: impl Fn(&mut BrowserView) + 'static) -> El {
    let color = if enabled { color } else { rgb(0x555566) };
    text(label)
        .color(color)
        .font(type_::BODY)
        .px(8.0)
        .py(2.0)
        .radius(5.0)
        .on_press(move |s: &mut BrowserView| {
            if enabled { f(s); }
        })
}

fn url_bar_contents(s: &BrowserView) -> El {
    let mut out = row().key("url-text-row").items_center().min_w(0.0);
    if !s.url_editing {
        return out.child(text(s.active_tab().url.clone()).color(rgb(0xcccccc)).truncate());
    }
    let len = s.url_len();
    let cur = s.url_cursor.min(len);
    if let Some((lo, hi)) = s.url_selection() {
        let (bs, be) = (s.url_byte(lo.min(len)), s.url_byte(hi.min(len)));
        if bs > 0 { out = out.child(text(s.url_text[..bs].to_string()).color(rgb(0xcccccc))); }
        if cur == lo { out = out.child(text("▍").color(rgb(0xffffff))); }
        out = out.child(
            text(s.url_text[bs..be].to_string())
                .color(rgb(0xffffff))
                .fill(rgb(0x2b5fb8)),
        );
        if cur == hi { out = out.child(text("▍").color(rgb(0xffffff))); }
        if be < s.url_text.len() { out = out.child(text(s.url_text[be..].to_string()).color(rgb(0xcccccc))); }
    } else {
        let bc = s.url_byte(cur);
        out = out.child(text(format!("{}▍{}", &s.url_text[..bc], &s.url_text[bc..])).color(rgb(0xcccccc)));
    }
    out
}

fn tab_strip(s: &BrowserView, window_w: f32) -> El {
    let narrow_width = narrow_tab_width(window_w, 16.0, s.tabs.len());
    let mut strip = row()
        .key("tab-strip")
        .w_full()
        .h(32.0)
        .px(8.0)
        .gap(4.0)
        .items_center()
        .fill(rgb(0x1b1b1f));
    for (i, tab) in s.tabs.iter().enumerate() {
        let is_active = i == s.active;
        let title = if tab.alive { tab.title.clone() } else { format!("⚠ {}", tab.title) };
        let label = text(title)
            .font(type_::BODY)
            .color(if is_active { rgb(0xffffff) } else { rgb(0x888899) })
            .truncate()
            .grow(1.0)
            .min_w(0.0);
        let mut chip = row()
            .key(format!("tab-{i}"))
            .h_full()
            .min_w(80.0)
            .max_w(220.0)
            .px(12.0)
            .gap(8.0)
            .items_center()
            .fill(if is_active { rgb(0x2e2e36) } else { rgb(0x1b1b1f) })
            .on_press(move |s: &mut BrowserView| s.activate_tab(i));
        if let Some(width) = narrow_width {
            chip = chip.w(width).min_w(width).max_w(width).px(4.0).gap(0.0);
        }
        chip = chip.child(label);
        if s.tabs.len() > 1 {
            // RUNE-PORT: the legacy narrow-strip hover reveal used an invisible
            // absolutely-positioned duplicate. Rune's hover groups approximate
            // the reveal, but the close button still reserves its small space.
            let close = text("×")
                .key(format!("close-tab-{i}"))
                .color(rgb(0x777788))
                .px(4.0)
                .radius(3.0)
                .on_press(move |s: &mut BrowserView| s.close_tab(i));
            chip = chip.child(close);
        }
        strip = strip.child(chip);
    }
    strip.child(
        text("+")
            .key("new-tab")
            .font(type_::TITLE)
            .color(rgb(0xaaaacc))
            .px(8.0)
            .on_press(|s: &mut BrowserView| s.open_tab()),
    )
}

fn nav_bar(s: &BrowserView) -> El {
    let active = s.active_tab();
    let starred = s.bookmarks.contains(&active.url);
    let can_back = active.hist > 0;
    let can_forward = active.hist + 1 < active.history.len();
    row()
        .key("nav-bar")
        .w_full()
        .h(40.0)
        .px(8.0)
        .gap(8.0)
        .items_center()
        .fill(rgb(0x24242a))
        .child(nav_button("◀", can_back, rgb(0xdddddd), |s| s.history_step(-1)))
        .child(nav_button("▶", can_forward, rgb(0xdddddd), |s| s.history_step(1)))
        .child(nav_button("⟳", active.alive, rgb(0xdddddd), |s| s.reload_active()))
        .child(
            row()
                .key("url-bar")
                .grow(1.0)
                .min_w(0.0)
                .px(12.0)
                .py(4.0)
                .radius(999.0)
                .fill(rgb(0x151518))
                .cursor(Cursor::Text)
                .on_press(|s: &mut BrowserView| {
                    let i = s.active;
                    s.url_editing = true;
                    s.url_text = s.tabs[i].url.clone();
                    s.url_cursor = s.url_len();
                    s.url_anchor = None;
                })
                .child(url_bar_contents(s)),
        )
        .child(
            text("★")
                .key("bookmark-toggle")
                .color(if starred { rgb(0xffcc44) } else { rgb(0x666677) })
                .px(8.0)
                .on_press(|s: &mut BrowserView| {
                    let url = s.active_tab().url.clone();
                    s.bookmarks.toggle(&url);
                }),
        )
        .child(
            text("◈")
                .key("inspector-toggle")
                .color(if s.inspector { rgb(0x66ccff) } else { rgb(0x666677) })
                .px(8.0)
                .on_press(|s: &mut BrowserView| {
                    s.inspector = !s.inspector;
                    s.refresh_inspector();
                }),
        )
}

fn webview(s: &BrowserView) -> El {
    let active = s.active_tab();
    if !active.alive {
        return col()
            .key("crashed-panel")
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .center()
            .gap(12.0)
            .fill(rgb(0x101013))
            .child(text("This tab's renderer crashed or was killed.").font(type_::TITLE).color(rgb(0x888899)))
            .child(
                text("Respawn renderer")
                    .key("respawn-renderer")
                    .color(rgb(0xffffff))
                    .fill(rgb(0x3a3af0))
                    .px(16.0)
                    .py(8.0)
                    .radius(6.0)
                    .on_press(|s: &mut BrowserView| {
                        let i = s.active;
                        s.respawn_tab(i);
                    }),
            );
    }
    let Some(frame) = &active.frame else {
        return col()
            .key("waiting-frame")
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .center()
            .fill(rgb(0x101013))
            .child(text("Waiting for frame…").color(rgb(0x666677)));
    };
    el()
        .key("webview")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .fill(rgb(0x101013))
        .cursor(css_cursor(&s.page_cursor))
        .on_pointer_move_local(|s: &mut BrowserView, p, tx| {
            let scale = tx.scale();
            let (mx, my) = (p.x * scale, p.y * scale);
            let i = s.active;
            s.tabs[i].send(&ToRenderer::MouseMove { x: mx, y: my, down: p.pressing });
            if !p.pressing { s.drag = None; }
        })
        .on_drag(|s: &mut BrowserView, d: &mut rune::Drag, tx| {
            let scale = tx.scale();
            let (x1, y1) = (d.x * scale, d.y * scale);
            match d.phase {
                Phase::Down => {
                    s.url_editing = false;
                    s.url_anchor = None;
                    s.drag = Some((x1, y1));
                    let i = s.active;
                    s.tabs[i].send(&ToRenderer::MouseDown { x: x1, y: y1 });
                }
                Phase::Move => {
                    let i = s.active;
                    s.tabs[i].send(&ToRenderer::MouseMove { x: x1, y: y1, down: true });
                    if let Some((x0, y0)) = s.drag {
                        s.tabs[i].send(&ToRenderer::Select { x0, y0, x1, y1 });
                    }
                }
                Phase::Up => {
                    if d.cancelled() {
                        s.drag = None;
                        return;
                    }
                    let Some((x0, y0)) = s.drag.take() else { return };
                    let i = s.active;
                    if (x1 - x0).hypot(y1 - y0) < 4.0 * scale {
                        crate::state::dlog(&format!("click x={x1:.0} y={y1:.0}"));
                        s.tabs[i].send(&ToRenderer::Click { x: x1, y: y1 });
                    } else {
                        crate::state::dlog(&format!("select-drag {x0:.0},{y0:.0} → {x1:.0},{y1:.0}"));
                        s.tabs[i].send(&ToRenderer::Select { x0, y0, x1, y1 });
                    }
                }
                _ => {}
            }
        })
        .on_wheel(|s: &mut BrowserView, e, _tx| {
            // Rune positive deltas move content down (scroll up); ToRenderer
            // uses positive document-scroll down, so keep the legacy negation.
            let dy = -e.dy;
            crate::state::dlog(&format!("scroll dy={dy:.0}"));
            let i = s.active;
            s.tabs[i].send(&ToRenderer::Scroll { dy });
            true
        })
        .pixels_fit(frame, SurfaceFit::Fill)
}

fn inspector_panel(s: &BrowserView) -> El {
    let mut lines = col().key("dom-inspector-lines").gap(0.0).padding(8.0);
    for line in inspector_lines(&s.dom_dump) {
        lines = lines.child(
            text(line.to_string())
                .font(type_::LABEL)
                .color(rgb(0x88aa88))
                .nowrap(),
        );
    }
    col()
        .key("dom-inspector")
        .w(INSPECTOR_PX)
        .h_full()
        .fill(rgb(0x0c0c10))
        .border_sides([0.0, 0.0, 0.0, 1.0], rgb(0x333344))
        .scroll(ScrollSpec::default())
        .child(lines)
}

pub fn view(s: &BrowserView, cx: &mut Cx<BrowserView>) -> El {
    let (window_w, _) = cx.window_size();
    let mut content = row().key("content-row").grow(1.0).min_h(0.0).w_full();
    content = content.child(webview(s));
    if s.inspector { content = content.child(inspector_panel(s)); }
    col()
        .key("rowser-root")
        .w_full()
        .h_full()
        .fill(rgb(0x101013))
        .on_layout_tx(|s: &mut BrowserView, rect, tx| {
            let (w, h) = crate::state::webview_viewport(rect[2], rect[3], tx.scale(), s.inspector);
            s.viewport_changed(w, h);
        })
        .child(tab_strip(s, window_w))
        .child(nav_bar(s))
        .child(content)
}
