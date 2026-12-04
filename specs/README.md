# TLA+ models

Three protocols in clash-zone are interleavings between the window (GPUI's main thread), the
worker (its own tokio runtime) and the OS. Bugs in them were found and fixed one interleaving at a
time, so they are modelled here and checked with TLC over every interleaving the model allows.

**These prove properties of the models, not of the Rust code.** Each action cites the code it
models (`file:line`, paths under `crates/zone-gui/src` unless another crate is named), as of the
commit that added the specs; check a citation against the code before relying on it.

| Spec | Protocol | Invariants |
|---|---|---|
| `Quit.tla` | quitting: the stop, critical steps, startup, signals and their fallback when the window does not act, the last-resort wait, the save queued with the stop | `NoOrphanCore`, `ProxyRestored`, `SnapshotKept`, `SaveWritten`, `EndedClean`, no deadlock |
| `CoreGeneration.tla` | late replies from a replaced core (`bridge/replies.rs`) | `NoReplyAfterReplaced`, `CacheOnlyCurrent`, `NoReplyFromStoppedCore` |
| `Saves.tla` | the settings save protocol (`app/save.rs`, `store.rs`, the worker's answers) | `NoLostUpdate`, `ShownIsIntent`, `NotStuck`, `CountMatches`, `NonSaveChangeKept` |

## Configurations

Every `<Spec>.cfg` and `<Spec>.<variant>.cfg` starts with what TLC must find:

- `\* expect: pass`: the code as it is, or a proposed fix. No invariant may break and nothing may
  deadlock.
- `\* expect: <Invariant>` or `\* expect: deadlock`: the code before a fix (`pre-<commit>`), a
  mutation, or a dropped assumption. TLC must break that invariant, or deadlock; a model that
  stops showing its bug fails the check.

The constants of each configuration bound the model (edits, slow commands, signals, tasks, core
switches); its comment says which code it stands for.

Time is not modelled. A timeout is a step that may happen only when nothing quicker can: the quit
handler's deadline while the worker waits on I/O, `SIGNAL_GRACE` while the window cannot act. How
long the quit handler blocks in all is checked by a test instead
(`crates/zone-gui/src/bridge/tests/quit.rs`).

## Running

```sh
nix develop
cargo xtask tla     # every configuration, about 40 s
```
