# portix-terminal

Fork of [alacritty_terminal](https://github.com/alacritty/alacritty/tree/master/alacritty_terminal) 0.26.0 (crates.io), kept as its own repo so Portix owns the terminal emulation it builds on. Package name `portix-terminal`, lib name `portix_terminal`.

Changes to upstream files are listed here. Portix-only code lives under `src/portix/`.

- Root commit: the crates.io tarball minus `.cargo_vcs_info.json` and `Cargo.toml.orig` (packaging leftovers).
- Renamed package and lib (`Cargo.toml`), updated crate paths in `tests/ref.rs` and the doc test in `src/term/mod.rs`.
- Added `.gitignore` (`/target`), replaced `README.md`.

## Cargo.toml

- `publish = false`, new `description`, and `[package.metadata] upstream = "alacritty_terminal 0.26.0 (crates.io)"`.
- New dependency `portix-ui` (git, pinned `rev`) for the gpui `TerminalView`; gpui is reached as `portix_ui::gpui`.
- `rustix` gained the `process` feature (signals in `src/portix/session.rs`).
- Registered `[[test]] security` (`tests/security.rs`) and `[[example]] term` (`examples/term.rs`, a window running a shell in `TerminalView`).

## Patches

- `Osc52` now defaults to `Disabled` (was `OnlyCopy`), so OSC 52 clipboard access is opt-in. Test: `tests/security.rs`.
- `src/portix/` is Portix's own code. `src/lib.rs` gained one line: `pub mod portix;`. Modules:
  - `reply`: query reply filter (`reply_for`), Nord palette (`ansi_rgb`), term `config`.
  - `paste`: bracketed-paste sanitizing.
  - `keys`: keystroke to PTY byte encoding.
  - `session`: PTY `Session` that kills the child's process group on drop.
  - Byte-stream Session: `Session::stream` drives a `Term` from an `mpsc::Receiver<Vec<u8>>` (same `OscCap` and parser path as `pty_read`, same `Proxy` reply filter) and writes keystrokes and replies to a `StreamSink`; input disconnect counts as exit. `Session::pid` is now `Option<u32>` (`None` for streams). Tests: `src/portix/session.rs`, `tests/security.rs` (reply and OSC cases run on both kinds).
  - `view`: gpui `TerminalView`.
  - `osc_cap`: `OscCap`, caps OSC payloads at `MAX_OSC` (4096) bytes.
- `src/event_loop.rs`: `State` holds an `OscCap`, and `pty_read` runs each read through it before `parser.advance` (S11: vte 0.15 with `std` buffers OSC bytes in an uncapped `Vec`, so an unterminated `ESC ]` grew memory without bound). Tests: `src/portix/osc_cap.rs`, `tests/security.rs`.
- `Term::new` and `Term::resize` clamp columns to `MIN_COLUMNS` and lines to `MIN_SCREEN_LINES` (shared `clamp_size`); resizing to 1 column with wide chars made `Grid::shrink_columns` allocate forever (DoS), and `Term::new` with 1 column panicked on a wide char. Tests: `tests/security.rs`.
