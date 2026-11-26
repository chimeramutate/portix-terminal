# portix-terminal

Portix's fork of [alacritty_terminal](https://crates.io/crates/alacritty_terminal) 0.26.0 (Apache-2.0). See [FORK.md](FORK.md) for origin and changes.

## TerminalView

`portix_terminal::portix::view::TerminalView` is the gpui view (through `portix_ui::gpui`). It owns its `Session`, so dropping the view kills the shell's process group. Try it with `cargo run --example term`.

## Audit (cargo audit, 2026-11-26)

- **RUSTSEC-2026-0194 and RUSTSEC-2026-0195** (`quick-xml` 0.30.0): these 2 vulnerabilities come in through `xcb`, gpui's Linux X11 backend. That backend isn't built on macOS. No patched version is reachable without changing gpui upstream.
- **Unsound** `rustix` 1.1.2 and `tokio` 1.50.0: fixed by lockfile bumps to 1.1.6 and 1.54.1.
- **14 "unmaintained" warnings** (`async-std`, `instant`, `paste`, `pin-utils`, `proc-macro-error2`, `rustls-pemfile`, `rustybuzz`, `ttf-parser`, `zbus_names`, `zvariant`, `zvariant_derive`): all come from gpui's dependency tree. None has a fixed version.
