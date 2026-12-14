<p align="center">
  <img src="data/io.github.clash_zoner.ClashZone.svg" alt="clash-zone logo" width="128" height="128">
</p>

<h1 align="center">clash-zone</h1>

<p align="center">
  <img alt="Platforms: Linux | macOS" src="https://img.shields.io/badge/platform-Linux%20%7C%20macOS-informational">
  <a href="https://github.com/MetaCubeX/mihomo"><img alt="Core: mihomo" src="https://img.shields.io/badge/core-mihomo-3B7BDB"></a>
  <a href="https://www.gpui.rs"><img alt="Built with GPUI" src="https://img.shields.io/badge/built%20with-GPUI-orange"></a>
  <a href="https://nixos.org"><img alt="Nix flake" src="https://img.shields.io/badge/nix-flake-5277C3?logo=nixos&logoColor=white"></a>
</p>

<p align="center">
  <a href="https://github.com/clash-zoner/clash-zone/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/clash-zoner/clash-zone/actions/workflows/ci.yml/badge.svg?branch=main"></a>
  <a href="https://github.com/clash-zoner/clash-zone/issues"><img alt="Open issues" src="https://img.shields.io/github/issues/clash-zoner/clash-zone"></a>
  <a href="https://github.com/clash-zoner/clash-zone/issues?q=is%3Aissue+is%3Aclosed"><img alt="Closed issues" src="https://img.shields.io/github/issues-closed/clash-zoner/clash-zone"></a>
  <a href="https://github.com/clash-zoner/clash-zone/pulls"><img alt="Open pull requests" src="https://img.shields.io/github/issues-pr/clash-zoner/clash-zone"></a>
  <a href="https://github.com/clash-zoner/clash-zone/pulls?q=is%3Apr+is%3Aclosed"><img alt="Closed pull requests" src="https://img.shields.io/github/issues-pr-closed/clash-zoner/clash-zone"></a>
</p>

A Rust ([GPUI](https://www.gpui.rs)) rewrite of
[clash-verge-rev](https://github.com/clash-verge-rev/clash-verge-rev): a native desktop client for
the [mihomo](https://github.com/MetaCubeX/mihomo) proxy core, with no webview. It runs mihomo
itself or attaches to one that is already running, manages subscription profiles with a
per-profile YAML overlay, and switches the desktop's system proxy and TUN mode.

Linux (NixOS first) and macOS. The macOS-specific code (status item, global shortcuts) has not
been built or run yet.

## Why clash-zone

Measured side by side on the same GNOME Wayland laptop, with the mihomo core left out of both:

| | clash-zone | clash-verge-rev 2.5.2 | Improvement |
|---|---|---|---|
| Memory (RSS), window open | 74.9 MB | 409.2 MB | **about 5× less** |
| CPU, idle | 0.1% | 1.3% | **about 13× less** |
| Wakeups, idle | 31/s | 991/s | **about 32× fewer** |
| Wakeups, window closed (tray only) | 4/s | — | |
| Processes | 1 | 3 (app + WebKit) | no webview |

Fewer wakeups mean the CPU sleeps longer, which saves battery on a laptop.

It stays light under load. With a 300-node subscription it holds 81 MB after testing every node's
delay, and 90 MB while listing 2000 open connections.

Read the table as an order of magnitude, not an exact ratio. The clash-verge-rev instance had
been running for about two hours with a real subscription, and clash-zone was fresh with none.
clash-verge-rev's RSS is summed over its three processes, so it is an upper bound. The current
release profile (fat LTO) has since brought clash-zone's idle RSS down to about 70 MB. Method and full results:
[docs/memory.md](docs/memory.md).

## Install

### NixOS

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

### Nix

```sh
nix run github:clash-zoner/clash-zone              # try it
nix profile install github:clash-zoner/clash-zone  # install it
```

There is no in-app updater; the package manager updates the app.

The mihomo core comes with the package. Where none is found, or to run a newer one, Settings →
Core downloads the latest release from GitHub's MetaCubeX/mihomo, or from a mirror of it, and
optionally through a proxy. The download is checked against the checksum GitHub lists before it
runs. The core the package installed stays in use until the downloaded one is chosen, and "Use
installed core" goes back to it.

## Usage

```sh
clash-zone                          # the window
clash-zone --headless               # no window
clash-zone --home /tmp/zone         # an isolated app home
clash-zone --no-desktop             # never change the desktop's proxy settings
```

A second launch hands its request to the running app: `clash-zone --toggle-window`, `--show`,
`--open-url clash://install-config?url=…`, or a bare `clash://` link as passed by the desktop.

## Known limits

- Arabic and Persian are translated but laid out left to right; the pages are not mirrored.
- On Linux, Chinese, Japanese and Korean text is drawn hairline-thin when the only CJK font
  installed is a variable one, such as nixpkgs' `noto-fonts-cjk-sans`: GPUI's text renderer draws
  a variable font at its default weight, which for Noto Sans CJK is Thin. The static build,
  `noto-fonts-cjk-sans-static` on NixOS, installed in place of the variable one rather than beside
  it, draws every weight as it should.
- GNOME shows no tray icon without a StatusNotifier host such as the AppIndicator extension; the
  window and the shortcuts still work.
- A core the app downloaded cannot open TUN where the system gives its own core the rights for it,
  as the NixOS module's `tunMode` does: TUN needs the installed core there.
- A core downloaded through a mirror cannot be checked when GitHub's API, which lists the
  checksums and has no mirror, cannot be reached either; the app asks before installing it.
- Downloading the core on macOS is untested.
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
- Traffic statistics are on by default. While they are on, the runtime config sets
  `find-process-mode: always` over the profile's own value, so the core looks up the program
  behind every connection. They are kept unencrypted under the app home's `stats/` and left out
  of backups. `--headless` collects none, and a connection that opens and closes between two
  snapshots counts in the totals but in no breakdown.
- A core attached over `https://` can be controlled and its settings changed, but it cannot be
  given a profile: a profile replaces the core's whole config, including the TLS certificate its
  controller serves with, which the app has no copy of. Attach over a unix socket or plain HTTP
  to deliver profiles.
- A profile's `authentication` is skipped for connections from the core's own machine, which the
  app sends through the mixed port without credentials. A core attached on another machine is
  reached from this one's LAN address, which still has to log in: its system proxy, exit-IP
  lookup and subscription fallback fail there.
- Start at login runs the app through the first link to it on `PATH`, such as a Nix profile's
  `bin/clash-zone`, so it follows upgrades. A build started from the store with no such link
  (`nix run`, a `result` link) is started by its store path, and a garbage collection removes it:
  the entry is pointed at the running build again at the next start.

## Development

Building, testing and the project layout are in [docs/development.md](docs/development.md).
