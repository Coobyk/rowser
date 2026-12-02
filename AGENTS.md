# rowser agent notes

## Build & test (this machine)

- `/tmp` is a small tmpfs with user quotas — always set `TMPDIR=/home/servitrum/Projects/tmp-tmpdir`.
- The Rune dependency build is huge. Reuse warm artifacts with:
  `RUSTFLAGS="-L /tmp/xkbdev" CARGO_TARGET_DIR=/home/servitrum/Projects/rune-target-c05e cargo check|test|build`
  (the rustflags match what the artifacts were built with; mismatch forces a full cold rebuild).
  `/home/servitrum/Projects/rune-target` itself is often locked by other projects' builds — check
  `lslocks | grep rune-target` and prefer the `-c05e`/other scratch copies if busy.
- If `/tmp/xkbdev` is gone (tmpfs wipe), recreate the linker shims:
  `mkdir -p /tmp/xkbdev && ln -s /usr/lib/x86_64-linux-gnu/libxkbcommon.so.0 /tmp/xkbdev/libxkbcommon.so && ln -s /usr/lib/x86_64-linux-gnu/libdbus-1.so.3 /tmp/xkbdev/libdbus-1.so`
- Tests: `cargo test -p rowser` (chrome, 28 tests incl. headless Rune Runtime tests).
  Engine crates (`rowser-html`, `-css`, `-js`, `-layout`, `-net`, `-tls`, ...) test independently
  and fast in rowser's own target dir.
- Many engine tests assume Liberation fonts are installed (`fonts-liberation`); with only DejaVu
  present ~90 text/layout/paint/renderer tests fail for environmental reasons.

## Headless GUI verification

No GPU on this box; software Vulkan lives in `~/Projects/vulkan-local` (user-space lavapipe):

```sh
export LD_LIBRARY_PATH=/home/servitrum/Projects/vulkan-local/usr/lib/x86_64-linux-gnu
export VK_ICD_FILENAMES=/home/servitrum/Projects/vulkan-local/lvp_icd_abs.json
<target-dir>/debug/rowser --snap out.png --settle file:///path/to/test.html
```

The `rowser` binary spawns `rowser-renderer` from beside itself (`current_exe()` dir), so both
must be built in the same target dir. GPU init takes seconds under lavapipe; use 120s+ timeouts.

## Layout

- `crates/rowser/src`: Rune chrome — `state.rs` (tab model, renderer lifecycle, frame compositing),
  `view.rs` (tab strip/nav bar/webview/inspector), `input.rs` (shortcuts, URL-bar editing),
  `main.rs` (app wiring), `inbox.rs`/`bookmarks.rs` (pure-std support), `tests.rs`.
- `crates/rowser/legacy/`: original GPUI implementation, reference only.
- Porting guide: `/home/servitrum/Projects/prism-rs/PORTING.md`; Rune clone at `~/Projects/rune-ref`.
