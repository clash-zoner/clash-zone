# mihomo behaviour this relies on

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
- mihomo's default `find-process-mode: strict` looks a program up only in rule mode, and only for
  a rule that names one (`PROCESS-NAME`, `PROCESS-PATH`); `always` looks one up for every
  connection, which the traffic statistics need. `off` never does.
- `find-process-mode: always` names the program behind a connection to the mixed port without
  any privileges (`metadata.process`, `processPath`), but not always: a connection made right
  after the core started had none. `GET /configs` reports the mode.
- `PUT /configs?force=true` keeps open connections, with their ids and byte counts, and the
  `uploadTotal` / `downloadTotal` of `/connections` go on counting; a restarted core starts them
  from zero. `/connections?interval=<ms>` paces its snapshots by that interval, and an empty
  list is `null`.
