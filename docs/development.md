# Development

## Crates

| Crate | What it is |
|---|---|
| `crates/mihomo-client` | Thin async client for mihomo's external controller: REST calls and reconnecting WebSocket streams, over a unix socket or HTTP(S) |
| `crates/zone-core` | Everything without a GUI: settings, the core supervisor, profiles and subscriptions, overlays, the runtime config, system proxy backends, single instance, autostart, backup, unlock checks, exit IP |
| `crates/zone-gui` | The window, pages and tray; a worker thread owns the core session |
| `crates/clash-zone` | The binary: the window by default, `--headless` without one |
| `xtask` | `cargo xtask i18n-check`, `memcmp`, `e2e`, `tla` |

The TLA+ models of the app's concurrent protocols live in [`specs/`](../specs/README.md).

## Build and run

```sh
nix develop                 # Rust, GPUI's libraries, mihomo for tests
cargo run -p clash-zone     # the window, isolated as a debug build (see below)
cargo run -p clash-zone -- --desktop   # the same, but it may set the system proxy
cargo run -p clash-zone -- --headless --home /tmp/zone   # no window, an isolated home
nix build .#clash-zone      # the package
```

A debug build keeps out of the way of an installed clash-zone and of other proxy clients:

- It uses its own data directory, `…ClashZone.dev`.
- It never changes the desktop's proxy settings unless given `--desktop`. Release builds may change
  them, unless given `--no-desktop`.
- Its first run in a home without settings picks a free mixed port instead of 7890 and saves it,
  so later runs keep that port. The settings page shows it.

## Checks

```sh
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace      # end-to-end tests start their own mihomo from MIHOMO_BIN
cargo xtask i18n-check      # every key, the kit's too, in all 14 languages, same %{placeholders} as English
cargo xtask e2e             # the test suites, then the real app under Xvfb
cargo xtask tla             # model-check the protocols in specs/ with TLC
nix flake check             # the package and two NixOS VM tests
```

Tests never touch the real data directory, system proxy or autostart entries: they use temporary
homes, a keyfile gsettings backend, and `DesktopIntegration::Disabled`.

## Further reading

- [mihomo behaviour this relies on](mihomo.md)
- [Memory measurements](memory.md)
