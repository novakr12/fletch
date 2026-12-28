# AGENTS.md — Fletch architecture map

Fletch is a keyboard-driven launcher (apps, windows, files, clipboard, scripts)
written in Rust: a `fletch_core` library crate plus a `fletch` binary crate.

## Layout

- `core/` (`fletch_core`) — pure, UI-free logic. No Fletch UI types, no rendering.
  Everything here must be unit-testable without a display server.
- `src/` — the `fletch` binary crate: the Fletch UI shell, the event loop, and
  the glue between `core/` and the UI. Keep logic out of here.
- `src/app/` — app state and behaviour:
  - `model.rs` — palette modes, search items, ranking/filter helpers, pure state
    transitions and their unit tests. Keep it free of UI imports.
  - `mod.rs` — the `App` struct, update/`Message` handling, effects.
- `core/scripts/provider.rs` — discovers and runs user scripts, parses their
  structured output, and enforces timeouts.
- `core/emoji.rs` — emoji dataset and lookup for the emoji mode.
- `core/clipboard.rs` — clipboard history capture, dedup, and persistence.
- `core/frecency.rs` — frequency + recency scoring store (`FrecencyStore`)
  shared by the app and other providers.

## Invariants

- `core/` never depends on `src/`; dependencies only point inward.
- Pure logic lives in `core/` or `src/app/model.rs` and is covered by unit tests;
  keep UI code thin and side-effect free where possible.
- No dead code: `cargo clippy -- -D warnings` must pass with no
  `#[allow(dead_code)]` escapes.
- Filesystem, process, and clipboard access stays behind small, inspectable
  functions so tests can cover the decision logic separately.
- Script execution always has a timeout (`default_timeout_secs`).
- User-facing behaviour changes come with a test at the lowest layer that can
  express them.

## Commands

- `make check` — the required gate before finishing any change: formatting,
  lint, and tests (`fmt` + `lint` + `test`).
- `make fmt`, `make lint`, `make test`, `make run` for individual steps.
