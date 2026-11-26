# portix-terminal

Fork of [alacritty_terminal](https://github.com/alacritty/alacritty/tree/master/alacritty_terminal) 0.26.0 (crates.io), kept as its own repo so Portix owns the terminal emulation it builds on. Package name `portix-terminal`, lib name `portix_terminal`.

Changes to upstream files are listed here. Portix-only code lives under `src/portix/`.

- Renamed package and lib (`Cargo.toml`), updated crate paths in `tests/ref.rs` and the doc test in `src/term/mod.rs`.
- Added `.gitignore` (`/target`), replaced `README.md`.

## Patches

- `Osc52` now defaults to `Disabled` (was `OnlyCopy`), so OSC 52 clipboard access is opt-in. Test: `tests/security.rs`.
- `src/portix/` is Portix's own code (reply filter: `reply_for`, `ansi_rgb`, `config`). `src/lib.rs` gained one line: `pub mod portix;`.
- `Term::new` and `Term::resize` clamp columns to `MIN_COLUMNS` and lines to `MIN_SCREEN_LINES` (shared `clamp_size`); resizing to 1 column with wide chars made `Grid::shrink_columns` allocate forever (DoS), and `Term::new` with 1 column panicked on a wide char. Tests: `tests/security.rs`.
