use crate::state::{
    active_after_close, bgra_to_rgba, inspector_lines, narrow_tab_width, new_tab_location,
    normalize_url, webview_viewport, BrowserView, Tab, TabEvent,
};
use crate::view::view;
use crate::{bookmarks::Bookmarks, inbox};
use rowser_ipc::ToBrowser;
use rune::{AppSpec, Env, Key, KeyEvent, Mods, Runtime};

fn test_view() -> BrowserView {
    let (tx, _) = inbox::channel();
    let mut view = BrowserView::without_tabs(Bookmarks::new("".into()), tx);
    view.tabs = vec![
        Tab::new(7, "rowser://history".into()),
        Tab::new(8, "rowser://newtab/1".into()),
    ];
    view
}

fn test_runtime(state: BrowserView) -> Runtime<BrowserView> {
    let spec = AppSpec {
        on_key: Some(crate::input::handle_key),
        ..AppSpec::new("Rowser test", (1280.0, 800.0), || unreachable!(), view)
    };
    rune::App::new(spec)
        .init(move || state)
        .headless_runtime((1280.0, 800.0), Env::new(true, 1.0))
}

#[test]
fn inspector_viewport_tracks_webview_area() {
    assert_eq!(webview_viewport(1280., 800., 1., false), (1280, 728));
    assert_eq!(webview_viewport(1280., 800., 1., true), (960, 728));
    assert_eq!(webview_viewport(1280., 800., 2., true), (1920, 1456));
    assert_eq!(webview_viewport(0., 0., 1., true), (64, 64));
}

#[test]
fn startup_url_is_not_an_address_bar_edit() {
    for input in [
        "file:///a/long/startup-page.html",
        "https://example.com/a/long/path",
        "https://example.com/é日本語",
        "rowser://newtab/0",
        "file:///missing-startup-page.html",
        "",
    ] {
        let (url, editing) = new_tab_location(0, Some(input));
        assert_eq!(url, normalize_url(input));
        assert!(!editing, "startup URL {input:?} must not start an edit");
    }
}

#[test]
fn blank_tab_starts_an_address_bar_edit() {
    assert_eq!(new_tab_location(7, None), ("rowser://newtab/7".into(), true));
}

#[test]
fn bgra_frames_convert_to_rune_rgba() {
    assert_eq!(bgra_to_rgba(&[1, 2, 3, 4, 10, 20, 30, 40]), vec![3, 2, 1, 4, 30, 20, 10, 40]);
}

#[test]
fn invalid_frame_preserves_displayed_image() {
    let mut tab = Tab::new(0, "about:blank".into());
    tab.buf_size = (1, 1);
    tab.pixels = vec![0, 0, 255, 255];
    tab.refresh_frame();
    assert!(tab.frame.is_some());
    tab.pixels.clear();
    tab.refresh_frame();
    assert!(tab.frame.is_some(), "an invalid replacement does not clear the last frame");
}

#[test]
fn closing_tab_to_left_keeps_active_tab() {
    let mut tabs = [0, 1, 2, 3].to_vec();
    let active = 2;
    let active_tab = tabs[active];
    let closed = 0;
    tabs.remove(closed);
    assert_eq!(tabs[active_after_close(active, closed, tabs.len())], active_tab);
}

#[test]
fn narrow_tab_width_accounts_for_strip_controls_and_minimum() {
    assert_eq!(narrow_tab_width(1280., 16., 8), None);
    assert_eq!(narrow_tab_width(1280., 16., 14), Some(84.));
    assert_eq!(narrow_tab_width(1280., 16., 24), Some(80.));
}

#[test]
fn inspector_truncates_at_line_cap() {
    let dump = (0..700).map(|i| format!("line{i}\n")).collect::<String>();
    let lines = inspector_lines(&dump);
    assert_eq!(lines.len(), 601);
    assert_eq!(lines.last(), Some(&"… truncated"));
}

#[test]
fn tab_titles_remove_hard_line_breaks_and_keep_url_fallback() {
    let mut tab = Tab::new(0, "rowser://newtab/0".into());
    tab.set_title("Welcome to\r\n  Rowser".into());
    assert_eq!(tab.title, "Welcome to Rowser");
    tab.set_title(String::new());
    assert_eq!(tab.title, "rowser://newtab/0");
}

#[test]
fn committed_url_replaces_current_entry_and_preserves_traversal() {
    let mut tab = Tab::new(0, "about:blank".into());
    tab.record_visit("http://localhost/start");
    tab.commit_url("http://localhost/final".into());
    assert_eq!(tab.url, "http://localhost/final");
    assert_eq!(tab.history, ["about:blank", "http://localhost/final"]);
    assert_eq!(tab.hist, 1);
    tab.go(0);
    tab.commit_url("about:blank".into());
    assert_eq!(tab.url, "about:blank");
    tab.go(1);
    assert_eq!(tab.url, "http://localhost/final");
    tab.commit_url("http://localhost/new-destination".into());
    assert_eq!(tab.hist, 1);
    assert_eq!(tab.history, ["about:blank", "http://localhost/new-destination"]);
}

#[test]
fn inbox_repaint_policy() {
    for event in [
        TabEvent::Msg(ToBrowser::Pong(0)),
        TabEvent::Msg(ToBrowser::LoadDone),
        TabEvent::Msg(ToBrowser::SelText("selected".into())),
        TabEvent::Msg(ToBrowser::Log("message".into())),
    ] {
        assert!(!event.needs_repaint(false));
        assert!(!event.needs_repaint(true));
    }
    let dump = TabEvent::Msg(ToBrowser::DomDump(String::new()));
    assert!(!dump.needs_repaint(false));
    assert!(dump.needs_repaint(true));
    for event in [
        TabEvent::Msg(ToBrowser::LoadStarted),
        TabEvent::Msg(ToBrowser::Title(String::new())),
        TabEvent::Msg(ToBrowser::Frame { width: 0, height: 0, pixels: vec![] }),
        TabEvent::Disconnected,
    ] {
        assert!(event.needs_repaint(false));
    }
}

#[test]
fn committed_url_updates_chrome_without_overwriting_an_edit() {
    let mut view = test_view();
    view.inspector = false;
    view.url_editing = false;
    let commit = |url: &str| (7, TabEvent::Msg(ToBrowser::NavigationCommitted(url.into())));
    assert!(view.drain_events([commit("http://localhost/final")]));
    assert_eq!(view.url_text, "http://localhost/final");
    view.url_editing = true;
    view.url_text = "my unfinished URL".into();
    view.url_cursor = 3;
    view.url_anchor = Some(1);
    assert!(view.drain_events([commit("about:blank")]));
    assert_eq!(view.tabs[0].url, "about:blank");
    assert_eq!(view.url_text, "my unfinished URL");
    assert_eq!(view.url_cursor, 3);
    assert_eq!(view.url_anchor, Some(1));
    view.url_editing = false;
    assert!(view.drain_events([(8, TabEvent::Msg(ToBrowser::NavigationCommitted("http://localhost/background".into())))]));
    assert_eq!(view.url_text, "my unfinished URL");
    assert_eq!(view.tabs[1].url, "http://localhost/background");
}

#[test]
fn inspector_ignores_late_dom_from_inactive_tab() {
    let mut view = test_view();
    view.inspector = true;
    view.dom_dump = "<active>".into();
    assert!(!view.drain_events([(8, TabEvent::Msg(ToBrowser::DomDump("<background>".into())))]));
    assert_eq!(view.dom_dump, "<active>");
    assert!(view.drain_events([(7, TabEvent::Msg(ToBrowser::DomDump("<new>".into())))]));
    assert_eq!(view.dom_dump, "<new>");
}

#[test]
fn headless_tab_chip_switches_active_tab() {
    let state = test_view();
    let mut rt = test_runtime(state);
    rt.frame(0.0);
    let (x, y) = rt.find("tab-1").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.active, 1);
    assert!(!rt.state.url_editing);
}

#[test]
fn headless_ctrl_l_edits_and_enter_commits_url() {
    let state = test_view();
    let mut rt = test_runtime(state);
    rt.frame(0.0);
    rt.key(KeyEvent { key: Key::Command('l'), mods: Mods { cmd: true, ctrl: true, ..Mods::default() } });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.url_editing);
    assert_eq!(rt.state.url_cursor, rt.state.url_len());
    rt.key(KeyEvent { key: Key::Text("example.com".into()), mods: Mods::default() });
    rt.key(KeyEvent::from(Key::Enter));
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.url_editing);
    assert_eq!(rt.state.tabs[0].url, "https://example.com");
}
