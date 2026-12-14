# Memory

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

## Traffic statistics

Statistics, on by default, keep a subscription to the core's connections while the window is
closed, one snapshot every five seconds, and set `find-process-mode: always`. Measured with the
debug build under Xvfb and software Vulkan, Home open, 200 connections held open through the
mixed port, one 20-second `memcmp` run each, the app and the core apart:

| | app PSS | core PSS (median / peak) | core CPU | core wakeups |
|---|---|---|---|---|
| before statistics (`main`) | 161.6 MB | 26.7 / 26.8 MB | 0.5% | 470/s |
| statistics on | 163.9 MB | 37.6 / 50.9 MB | 0.7% | 592/s |
| statistics off | 163.6 MB | 26.8 / 26.8 MB | 0.5% | 518/s |

- The app itself costs about 2 MB more, with no change in CPU or wakeups.
- The core holds about 11 MB more, 24 MB at its peak, and uses a little more CPU. The connections
  opened before the run, so this is the core building the snapshots, not looking up programs,
  which the next table measures.
- With no connections, the app and core together measured the same before and after.
- These are debug-build figures for comparing the two, not the release figures above.

The program behind a connection is looked up as the connection opens. mihomo 1.19.34 alone, no
app, one connection after another through its mixed port to its own controller (`curl -x`), as
many as it took in 21 seconds, one 20-second `memcmp` run each while they opened, twice, on a
machine with 8 CPUs and about 630 processes:

| `find-process-mode` | connections | core CPU | CPU per connection | time per connection |
|---|---|---|---|---|
| `off` | 2412 / 2521 | 5.4% / 5.5% | 0.45 ms | 8.5 ms |
| `always` | 925 / 995 | 52.7% / 53.8% | 11 ms | 22 ms |

- On Linux mihomo finds the program by reading `/proc`, so the cost grows with the number of
  processes running.
- Each new connection took about 14 ms longer to open, and the core spent about 11 ms of CPU on
  it. Connections already open cost nothing more.
- Statistics off takes `find-process-mode` out of the config, and the profile's own value applies.
