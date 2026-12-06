# clash-zone

A native desktop client for the [mihomo](https://github.com/MetaCubeX/mihomo) proxy core, built
with GPUI. It runs mihomo itself or attaches to one that is already running, manages
subscription profiles with a per-profile YAML overlay, and switches the desktop's system proxy
and TUN mode.

Linux (NixOS first) and macOS. The macOS-specific code (status item, global shortcuts) has not
been built or run yet.

## Crates

| Crate | What it is |
|---|---|
| `crates/mihomo-client` | Thin async client for mihomo's external controller: REST calls and reconnecting WebSocket streams, over a unix socket or HTTP(S) |
| `crates/zone-core` | Everything without a GUI: settings, the core supervisor, profiles and subscriptions, overlays, the runtime config, system proxy backends, single instance, autostart, backup, unlock checks, exit IP |
| `crates/zone-gui` | The window, pages and tray; a worker thread owns the core session |
| `crates/clash-zone` | The binary: the window by default, `--headless` without one |
| `xtask` | `cargo xtask i18n-check`, `memcmp`, `e2e` |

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

A second launch hands its request to the running app: `clash-zone --toggle-window`, `--show`,
`--open-url clash://install-config?url=…`, or a bare `clash://` link as passed by the desktop.

## NixOS

```nix
imports = [ inputs.clash-zone.nixosModules.default ];
programs.clash-zone = {
  enable = true;
  tunMode = true;      # a capability-wrapped mihomo the app's own core uses for TUN
  serviceMode = true;  # a system mihomo the app attaches to; see the option's description
  users = [ "alice" ]; # who may control that service
};
```

The KDE system-proxy backend runs `kreadconfig6`, `kwriteconfig6` and `dbus-send` from the
session's PATH; NixOS's Plasma 6 module installs them. Elsewhere, `package =
clash-zone.packages.${system}.clash-zone.override { withKdeTools = true; }` puts KDE's copies
behind the session's own. It is off by default because it adds about 670 MiB of Qt.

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

## mihomo behaviour this relies on

Observed with mihomo 1.19.34:

- `PUT /configs?force=true` loads a `path` only inside the core's home directory or its
  `SAFE_PATHS`, and answers 400 otherwise. A `payload` loads from memory and is lost when the
  core restarts.
- The controller socket (`-ext-ctl-unix`) is created world-writable (0666); the directory that
  holds it is the access control. The managed core's home is therefore 0700.
- The controller answers before the initial config is applied, and rules and proxies are in place
  before the listeners open. A managed core counts as ready once `/configs` reports the
  configured mixed port.
- `mihomo -t` reports errors on stdout as `level=error msg=…` lines and exits 1.
- Delay tests are not plain GET requests.
- `POST /configs/geo` answers 204 at once and downloads the GEO databases in the background; a
  failed download shows only in the core's log.
- A `listeners:` entry with a `proxy:` group sends all of its traffic through that group, in every
  mode and before any rule; selecting a member with `PUT /proxies/<group>` takes effect without a
  reload. The unlock checks rely on this (`crates/zone-core/tests/unlock_route.rs`). A group with
  `include-all: true` does not list the nodes in config order (sorted by name in every case
  seen), and one without any nodes holds only
  `COMPATIBLE`, which goes direct. A listener whose port is taken is only logged
  (`listen err`): the core still starts and `mihomo -t` still passes.
- A core run by nixpkgs' `services.mihomo` (`DynamicUser`, `LoadCredential`) can only be controlled
  by attaching over HTTP with its secret: the app cannot write its config, so a profile is
  delivered as a payload. The module's `serviceMode` shares a config directory instead, so
  profiles survive a restart of the service.

## Memory

`cargo xtask memcmp` sums memory over an app's process tree with the mihomo core left out. Every
figure is the median of five runs of 20 one-second samples, with the release build on a laptop
SoC's integrated GPU (Vulkan).

On a GNOME Wayland desktop, against the clash-verge-rev instance that was running there:

| | PSS | RSS | CPU | Wakeups |
|---|---|---|---|---|
| clash-zone, window open on Home | 51.5 MB | 74.9 MB | 0.1% | 31/s |
| clash-zone, tray only (window closed) | 50.9 MB | 74.3 MB | 0.0% | 4/s |
| clash-verge-rev 2.5.2, app and WebKit processes | unreadable | 409.2 MB | 1.3% | 991/s |

The conditions differ, so read it as an order of magnitude:

- clash-verge-rev's processes hold network capabilities, so the kernel does not let an ordinary
  process read their PSS. Compare the RSS column. Its RSS is summed over three processes, and RSS
  counts shared libraries once per process, so the figure is an upper bound.
- clash-zone ran fresh in an empty home: no profile, exit IP off. clash-verge-rev was a running
  instance, about two hours old, with a real subscription and its webview loaded.
- Closing the window saves under 1 MB: GPUI keeps its GPU context while the app runs.

The pages under load, driven by a virtual pointer in a headless sway on that GPU, with a
synthetic 300-node subscription active (two select groups, nodes on closed local ports):

| | PSS | RSS | CPU | Wakeups |
|---|---|---|---|---|
| Home | 54.7 MB | 77.9 MB | 0.0% | 18/s |
| Proxies, after testing all 300 nodes | 57.9 MB | 81.2 MB | 0.0% | 17/s |
| Connections, 2000 open | 66.2 MB | 89.7 MB | 0.1% | 40/s |
| Logs at debug, about 30 lines/s | 56.7 MB | 80.2 MB | 0.2% | 207/s |

- Every delay test failed fast, so Proxies holds 300 results but no real delays.
- Connections shows about 16 rows of the 2000 and was not scrolled.
- Wakeups count every context switch of the process, so other load on the machine raises them;
  they roughly doubled from the third run on. Memory and CPU stayed flat.
- No tray host, portal or accessibility bus ran in that session, so a desktop session may add a
  little.

These tables were measured with thin LTO. The release profile now uses fat LTO: in three
interleaved runs each at Home idle it took RSS from 75.9 to 69.6 MB and PSS from 52.9 to 46.6 MB,
and the stripped binary from 53.9 to 50.0 MB, of which 38.2 MB is code.

GPUI's wgpu loads every installed Vulkan driver while it looks for an adapter. On NixOS, where
Mesa installs them all, limiting the loader to the GPU's own driver (`VK_DRIVER_FILES` pointing at
the matching ICD) saved 4–8 MB RSS in two runs. The app does not set it: the right file depends on
the machine.

## Known limits

- Arabic and Persian are translated but laid out left to right; the pages are not mirrored.
- GNOME shows no tray icon without a StatusNotifier host such as the AppIndicator extension; the
  window and the shortcuts still work.
- The KDE system-proxy backend and everything macOS-specific are tested only against recorded
  command output, not on a real KDE or macOS desktop.
- One app home at a time holds the system proxy: another one, run with `--home` or as a
  development build, is refused until the first turns it off or quits.
- On macOS the system proxy is not turned on while a network service has a proxy with a
  username and password: `networksetup` does not show them, so they could not be put back.
- The macOS bundle is not signed with a Developer ID or notarized. That needs the maintainer's
  Apple certificate, which a Nix build cannot hold, so it belongs to a release step that does not
  exist yet. A locally built bundle relies on the ad-hoc signature the linker gives arm64
  binaries; like the rest of the macOS code, this is untested.
- A core attached over `https://` can be controlled and its settings changed, but it cannot be
  given a profile: a profile replaces the core's whole config, including the TLS certificate its
  controller serves with, which the app has no copy of. Attach over a unix socket or plain HTTP
  to deliver profiles.
- A profile's `authentication` is skipped for connections from the core's own machine, which the
  app sends through the mixed port without credentials. A core attached on another machine is
  reached from this one's LAN address, which still has to log in: its system proxy, exit-IP
  lookup and subscription fallback fail there.
- There is no in-app updater; the package manager updates the app.
- Start at login runs the app through the first link to it on `PATH`, such as a Nix profile's
  `bin/clash-zone`, so it follows upgrades. A build started from the store with no such link
  (`nix run`, a `result` link) is started by its store path, and a garbage collection removes it:
  the entry is pointed at the running build again at the next start.
