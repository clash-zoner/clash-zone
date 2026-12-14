use std::{
    collections::BTreeMap,
    fs,
    io::{self, Cursor, Read as _, Write as _},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

use super::{
    BackupError,
    restore::{Stage, SwapError},
    verify,
};
use crate::{APP_ID, AppPaths, Settings, atomic::write_atomic};

const MANIFEST: &str = "manifest.json";
const SETTINGS: &str = "settings.toml";
const PROFILES_INDEX: &str = "profiles.toml";
const PROFILES_DIR: &str = "profiles";
const OVERLAYS_DIR: &str = "overlays";

/// The archive layout this build writes and the only one it reads.
const ARCHIVE_VERSION: u32 = 1;
/// Largest single entry accepted, measured after decompression.
const MAX_ENTRY_BYTES: u64 = 32 << 20;
/// Largest total of all entries accepted, measured after decompression.
const MAX_TOTAL_BYTES: u64 = 128 << 20;
const MAX_ENTRIES: usize = 4096;

/// `manifest.json`: what an archive is and when it was made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// Always [`APP_ID`], whatever build flavor wrote it.
    pub app_id: String,
    pub version: u32,
    /// Seconds since the Unix epoch.
    pub created_at: u64,
}

/// Whether `name` is a plain `*.yaml` file name: one path component, not hidden.
fn is_yaml_name(name: &str) -> bool {
    name.strip_suffix(".yaml").is_some_and(|stem| {
        !stem.is_empty() && !stem.starts_with('.') && !stem.contains(['/', '\\', '\0'])
    })
}

/// Whether an archive entry may exist at all. Absolute paths, `..`, nesting and anything else not
/// in the layout fail here.
fn is_expected(name: &str) -> bool {
    match name.split('/').collect::<Vec<_>>().as_slice() {
        [MANIFEST | SETTINGS | PROFILES_INDEX] => true,
        [PROFILES_DIR | OVERLAYS_DIR, file] => is_yaml_name(file),
        _ => false,
    }
}

/// The names of the regular `*.yaml` files directly in `dir`, sorted. A missing `dir` has none.
fn yaml_files(dir: &Path) -> io::Result<Vec<String>> {
    let listing = match fs::read_dir(dir) {
        Ok(listing) => listing,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut names = Vec::new();
    for entry in listing {
        let entry = entry?;
        match (
            entry.file_type()?.is_file(),
            entry.file_name().into_string(),
        ) {
            (true, Ok(name)) if is_yaml_name(&name) => names.push(name),
            (true, Ok(_)) | (true, Err(_)) | (false, _) => {}
        }
    }
    names.sort();
    Ok(names)
}

/// Write a backup archive to `dest`, replacing the file if it exists.
pub fn export(paths: &AppPaths, dest: &Path) -> Result<(), BackupError> {
    Ok(write_atomic(dest, &export_bytes(paths)?)?)
}

/// Build a backup archive of the app's settings, profiles index, profiles and overlays.
///
/// The settings are read and re-encoded so the archive always holds a valid `settings.toml`, even
/// when the app has not saved one yet. A missing profiles index is left out; a corrupt one fails
/// the export instead of producing a backup that cannot be restored.
pub fn export_bytes(paths: &AppPaths) -> Result<Vec<u8>, BackupError> {
    let manifest = Manifest {
        app_id: APP_ID.to_owned(),
        version: ARCHIVE_VERSION,
        created_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs()),
    };
    let settings = toml::to_string_pretty(&Settings::load(&paths.settings_file())?)
        .map_err(|error| BackupError::Settings(error.into()))?;
    let mut entries = vec![
        (MANIFEST.to_owned(), serde_json::to_vec_pretty(&manifest)?),
        (SETTINGS.to_owned(), settings.into_bytes()),
    ];
    match fs::read(paths.profiles_index()) {
        Ok(index) => {
            toml::from_slice::<toml::Table>(&index).map_err(BackupError::InvalidProfilesIndex)?;
            entries.push((PROFILES_INDEX.to_owned(), index));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    for (prefix, dir) in [
        (PROFILES_DIR, paths.profiles_dir()),
        (OVERLAYS_DIR, paths.overlays_dir()),
    ] {
        for name in yaml_files(&dir)? {
            entries.push((format!("{prefix}/{name}"), fs::read(dir.join(&name))?));
        }
    }
    // The limits a restore holds an archive to ([`read_entries`]): a backup beyond them is
    // refused now, not when it is needed.
    let total: u64 = entries.iter().map(|(_, bytes)| bytes.len() as u64).sum();
    let oversized = entries
        .iter()
        .find(|(_, bytes)| bytes.len() as u64 > MAX_ENTRY_BYTES);
    match (
        oversized,
        entries.len() > MAX_ENTRIES,
        total > MAX_TOTAL_BYTES,
    ) {
        (None, false, false) => {}
        (Some((name, _)), _, _) => return Err(BackupError::TooLarge(name.clone())),
        (None, true, _) | (None, false, true) => {
            return Err(BackupError::TooLarge("the archive".to_owned()));
        }
    }
    // And what a restore checks of the files once staged (`verify::staged`): the profiles the
    // index names, each with its overlay. The app may run its last good config while one of them
    // is missing or broken, and a backup of that would only fail when it is needed.
    let staged = tempfile::tempdir()?;
    entries.iter().try_for_each(|(name, bytes)| {
        let file = staged.path().join(name);
        file.parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::write(&file, bytes))
    })?;
    verify::staged(&AppPaths::at(staged.path()), paths)?;
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .unix_permissions(0o644);
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in &entries {
        writer.start_file(name, options)?;
        writer.write_all(bytes)?;
    }
    Ok(writer.finish()?.into_inner())
}

/// Restore the backup archive at `archive` into the app's home. See [`import_bytes`].
pub fn import(paths: &AppPaths, archive: &Path) -> Result<Manifest, BackupError> {
    import_bytes(paths, &fs::read(archive)?)
}

/// Restore a backup archive into the app's home and return its manifest.
///
/// The archive is checked before anything in the home changes: every entry must be in the backup
/// layout (no absolute paths, `..`, nesting or symbolic links), within the size limits, and the
/// manifest acceptable. The files are then staged in `.restore/` inside the home, and the staged
/// tree must pass the loaders the app runs at startup: the settings, the profile index, and every
/// profile in it with its overlay. Only then are they swapped in as one journalled transaction,
/// replacing `settings.toml`, `profiles.toml`, `profiles/` and `overlays/` and nothing else. If
/// anything fails the old data is left, or put back, as it was; if the process dies part way, the
/// next start finishes the swap (see `restore`).
///
/// The caller should hold off writers of those files, such as profile updates, for the duration.
pub fn import_bytes(paths: &AppPaths, bytes: &[u8]) -> Result<Manifest, BackupError> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    let entries = read_entries(&mut archive)?;
    let manifest: Manifest = serde_json::from_slice(
        entries
            .get(MANIFEST)
            .ok_or(BackupError::MissingEntry(MANIFEST))?,
    )?;
    match (manifest.app_id.as_str(), manifest.version) {
        (APP_ID, ARCHIVE_VERSION) => {}
        (APP_ID, version) => return Err(BackupError::UnsupportedVersion(version)),
        (app_id, _) => return Err(BackupError::ForeignApp(app_id.to_owned())),
    }
    entries
        .get(SETTINGS)
        .ok_or(BackupError::MissingEntry(SETTINGS))?;

    let stage = Stage::begin(paths.home())?;
    for (name, content) in entries.iter().filter(|(name, _)| *name != MANIFEST) {
        write_atomic(&stage.files().join(name), content)?;
    }
    verify::staged(&AppPaths::at(stage.files()), paths)?;
    match stage.commit() {
        Ok(()) => Ok(manifest),
        Err(SwapError::RolledBack(cause)) => Err(cause.into()),
        Err(SwapError::Stranded(cause)) => {
            tracing::error!(
                %cause,
                "the restore could not be finished or undone; the next start undoes it"
            );
            Err(cause.into())
        }
    }
}

/// Check every entry of `archive` against the backup layout and the size limits, and read them.
fn read_entries(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
) -> Result<BTreeMap<String, Vec<u8>>, BackupError> {
    match archive.len() {
        0..=MAX_ENTRIES => {}
        _ => return Err(BackupError::TooLarge("the archive".to_owned())),
    }
    let mut entries = BTreeMap::new();
    let mut total = 0_u64;
    for index in 0..archive.len() {
        let mut file = archive.by_index(index)?;
        let name = file.name()?.into_owned();
        match (file.is_symlink(), file.is_dir(), is_expected(&name)) {
            (true, _, _) => return Err(BackupError::Symlink(name)),
            (false, true, _) => match name.trim_end_matches('/') {
                PROFILES_DIR | OVERLAYS_DIR => continue,
                _ => return Err(BackupError::UnexpectedEntry(name)),
            },
            (false, false, false) => return Err(BackupError::UnexpectedEntry(name)),
            (false, false, true) => {}
        }
        let mut content = Vec::new();
        file.by_ref()
            .take(MAX_ENTRY_BYTES + 1)
            .read_to_end(&mut content)?;
        total += content.len() as u64;
        match (
            content.len() as u64 > MAX_ENTRY_BYTES,
            total > MAX_TOTAL_BYTES,
        ) {
            (false, false) => {}
            (true, _) | (_, true) => return Err(BackupError::TooLarge(name)),
        }
        entries
            .insert(name.clone(), content)
            .map_or(Ok(()), |_| Err(BackupError::DuplicateEntry(name)))?;
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, path::PathBuf};

    use mihomo_client::Mode;

    use super::*;
    use crate::settings::{
        AttachEndpoint, BackupSchedule, BackupSettings, ConfigDelivery, CoreSettings, CoreSource,
        WebDavSettings,
    };

    /// Every file and directory under `root`, keyed by relative path; directories end in `/`.
    fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
        let mut entries = BTreeMap::new();
        let mut pending = vec![root.to_path_buf()];
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(&dir).unwrap() {
                let path: PathBuf = entry.unwrap().path();
                let relative = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                match path.is_dir() {
                    true => {
                        entries.insert(format!("{relative}/"), Vec::new());
                        pending.push(path);
                    }
                    false => {
                        entries.insert(relative, fs::read(&path).unwrap());
                    }
                }
            }
        }
        entries
    }

    fn lay_out(root: &Path, files: &[(&str, &[u8])]) {
        files.iter().for_each(|(name, contents)| {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        });
    }

    fn manifest_json(app_id: &str, version: u32) -> Vec<u8> {
        serde_json::to_vec(&Manifest {
            app_id: app_id.to_owned(),
            version,
            created_at: 1_700_000_000,
        })
        .unwrap()
    }

    fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, content) in entries {
            writer
                .start_file(*name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(content).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    /// A profiles index naming `work`, a profile the app would load at startup.
    const WORK_INDEX: &[u8] =
        b"active = \"work\"\n\n[[profiles]]\nid = \"work\"\nname = \"Work\"\n\
        updated-at = 1700000000\nsource = { kind = \"local\" }\n";
    const WORK_PROFILE: &[u8] = b"proxies: [{name: a, type: direct}]\nrules: ['MATCH,a']\n";

    #[test]
    fn export_then_import_reproduces_the_files() {
        let source = tempfile::tempdir().unwrap();
        let source_paths = AppPaths::at(source.path());
        Settings {
            core: CoreSettings {
                mode: Mode::Global,
                mixed_port: 7899,
                ..CoreSettings::default()
            },
            backup: BackupSettings {
                webdav: Some(WebDavSettings {
                    url: "https://dav.example.com/clash-zone/".into(),
                    username: "me".into(),
                    password: "hunter2".into(),
                }),
                schedule: BackupSchedule::Weekly,
            },
            ..Settings::default()
        }
        .save(&source_paths.settings_file())
        .unwrap();
        lay_out(
            source.path(),
            &[
                ("profiles.toml", WORK_INDEX),
                ("profiles/work.yaml", b"proxies: []\n"),
                ("profiles/home.yaml", b"mixed-port: 1\n"),
                (
                    "overlays/work.yaml",
                    b"prepend: {rules: ['DOMAIN,x,DIRECT']}\n",
                ),
                ("profiles/notes.txt", b"not a profile"),
                ("core/runtime.yaml", b"not backed up"),
                // Hosts, programs and devices: they stay on this computer.
                ("stats/2026-12-14.json", br#"{"version":2}"#),
            ],
        );
        let archive = source.path().join("out/backup.zip");
        export(&source_paths, &archive).unwrap();

        let target = tempfile::tempdir().unwrap();
        lay_out(
            target.path(),
            &[
                ("settings.toml", b"[core]\nmixed-port = 1\n"),
                ("profiles/stale.yaml", b"stale"),
                ("overlays/stale.yaml", b"stale"),
                ("core/runtime.yaml", b"keep me"),
            ],
        );
        let manifest = import(&AppPaths::at(target.path()), &archive).unwrap();

        let mut expected = tree(source.path());
        expected.retain(|name, _| {
            !name.starts_with("out") && !name.starts_with("stats") && name != "profiles/notes.txt"
        });
        expected.insert("core/runtime.yaml".to_owned(), b"keep me".to_vec());
        assert_eq!(
            (manifest.clone(), tree(target.path())),
            (
                Manifest {
                    app_id: APP_ID.to_owned(),
                    version: 1,
                    created_at: manifest.created_at,
                },
                expected
            )
        );
    }

    /// A home a restore of its backup would refuse fails to export, as it would be refused: a
    /// profile the index names that is missing, or one whose overlay does not apply.
    #[test]
    fn a_backup_a_restore_would_refuse_is_not_made() {
        let exported = |files: &[(&str, &[u8])]| {
            let home = tempfile::tempdir().unwrap();
            lay_out(home.path(), files);
            export_bytes(&AppPaths::at(home.path())).map_err(|error| error.to_string())
        };
        assert_eq!(
            [
                exported(&[("profiles.toml", WORK_INDEX)]),
                exported(&[
                    ("profiles.toml", WORK_INDEX),
                    ("profiles/work.yaml", WORK_PROFILE),
                    ("overlays/work.yaml", b"prepend: not a mapping\n"),
                ]),
            ]
            .map(|exported| exported.map(|_| ())),
            [
                Err(
                    "profile work in the archive cannot be read: profile files could not be read \
                     or written: No such file or directory (os error 2)"
                        .to_owned()
                ),
                Err(
                    "profile work in the archive would not start: overlay is not valid: prepend: \
                     invalid type: string \"not a mapping\", expected struct Insertions at line 1 \
                     column 10"
                        .to_owned()
                ),
            ]
        );
    }

    /// A home whose backup a restore would refuse fails to export: an entry too large, all of
    /// them too large together, or too many.
    #[test]
    fn a_backup_too_large_to_restore_is_not_made() {
        let exported = |files: Vec<(String, Vec<u8>)>| {
            let home = tempfile::tempdir().unwrap();
            files.iter().for_each(|(name, contents)| {
                lay_out(home.path(), &[(name.as_str(), contents.as_slice())]);
            });
            export_bytes(&AppPaths::at(home.path())).map_err(|error| error.to_string())
        };
        let profile = |index: usize, bytes: u64| {
            (
                format!("profiles/p{index}.yaml"),
                vec![b'#'; usize::try_from(bytes).unwrap()],
            )
        };
        let too_large = |name: &str| {
            Err(format!(
                "archive is too large: `{name}` exceeds the size limit"
            ))
        };
        assert_eq!(
            [
                exported(vec![profile(0, MAX_ENTRY_BYTES + 1)]),
                exported((0..5).map(|index| profile(index, 26 << 20)).collect()),
                exported((0..MAX_ENTRIES).map(|index| profile(index, 1)).collect()),
            ],
            [
                too_large("profiles/p0.yaml"),
                too_large("the archive"),
                too_large("the archive"),
            ]
        );
    }

    #[test]
    fn exporting_a_fresh_home_yields_default_settings() {
        let home = tempfile::tempdir().unwrap();
        let bytes = export_bytes(&AppPaths::at(home.path())).unwrap();

        let target = tempfile::tempdir().unwrap();
        import_bytes(&AppPaths::at(target.path()), &bytes).unwrap();
        assert_eq!(
            tree(target.path()),
            BTreeMap::from([
                (
                    "settings.toml".to_owned(),
                    toml::to_string_pretty(&Settings::default())
                        .unwrap()
                        .into_bytes()
                ),
                ("profiles/".to_owned(), Vec::new()),
                ("overlays/".to_owned(), Vec::new()),
            ])
        );
    }

    #[test]
    fn rejected_archives_leave_the_home_untouched() {
        let settings: &[u8] = b"[core]\nmixed-port = 7890\n";
        let good = manifest_json(APP_ID, 1);
        let symlink = {
            let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
            writer
                .start_file(MANIFEST, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(&good).unwrap();
            writer
                .start_file(SETTINGS, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(settings).unwrap();
            writer
                .add_symlink(
                    "profiles/link.yaml",
                    "/etc/passwd",
                    SimpleFileOptions::default(),
                )
                .unwrap();
            writer.finish().unwrap().into_inner()
        };
        let oversized = vec![0_u8; MAX_ENTRY_BYTES as usize + 1];
        let cases: Vec<(Vec<u8>, &str)> = vec![
            (
                zip_of(&[
                    (MANIFEST, &good),
                    (SETTINGS, settings),
                    ("../evil.yaml", b"x"),
                ]),
                "archive contains the unexpected entry `../evil.yaml`",
            ),
            (
                zip_of(&[(MANIFEST, &good), (SETTINGS, settings), ("/etc/evil", b"x")]),
                "archive contains the unexpected entry `/etc/evil`",
            ),
            (
                zip_of(&[
                    (MANIFEST, &good),
                    (SETTINGS, settings),
                    ("profiles/../../evil.yaml", b"x"),
                ]),
                "archive contains the unexpected entry `profiles/../../evil.yaml`",
            ),
            (
                zip_of(&[
                    (MANIFEST, &good),
                    (SETTINGS, settings),
                    ("profiles/sub/deep.yaml", b"x"),
                ]),
                "archive contains the unexpected entry `profiles/sub/deep.yaml`",
            ),
            (
                zip_of(&[
                    (MANIFEST, &good),
                    (SETTINGS, settings),
                    ("overlays/.hidden.yaml", b"x"),
                ]),
                "archive contains the unexpected entry `overlays/.hidden.yaml`",
            ),
            (
                zip_of(&[
                    (MANIFEST, &good),
                    (SETTINGS, settings),
                    ("profiles\\win.yaml", b"x"),
                ]),
                "archive contains the unexpected entry `profiles\\win.yaml`",
            ),
            (
                symlink,
                "archive contains the symbolic link `profiles/link.yaml`",
            ),
            (
                zip_of(&[
                    (MANIFEST, &good),
                    (SETTINGS, settings),
                    ("profiles/big.yaml", &oversized),
                ]),
                "archive is too large: `profiles/big.yaml` exceeds the size limit",
            ),
            (
                zip_of(&[
                    (MANIFEST, &manifest_json("com.example.Other", 1)),
                    (SETTINGS, settings),
                ]),
                "archive was made by a different app: `com.example.Other`",
            ),
            (
                zip_of(&[(MANIFEST, &manifest_json(APP_ID, 2)), (SETTINGS, settings)]),
                "archive format version 2 is not supported",
            ),
            (
                zip_of(&[(SETTINGS, settings)]),
                "archive has no `manifest.json`",
            ),
            (
                zip_of(&[(MANIFEST, &good)]),
                "archive has no `settings.toml`",
            ),
            (
                b"definitely not a zip".to_vec(),
                "archive is not a valid zip file: invalid Zip archive: Could not find EOCD",
            ),
        ];
        let home = tempfile::tempdir().unwrap();
        lay_out(
            home.path(),
            &[
                ("settings.toml", b"[core]\nmixed-port = 1234\n"),
                ("profiles.toml", WORK_INDEX),
                ("profiles/keep.yaml", b"keep"),
                ("overlays/keep.yaml", b"keep"),
            ],
        );
        let before = tree(home.path());
        let paths = AppPaths::at(home.path());
        let errors: Vec<String> = cases
            .iter()
            .map(|(archive, _)| import_bytes(&paths, archive).unwrap_err().to_string())
            .collect();
        assert_eq!(
            (errors, tree(home.path())),
            (
                cases
                    .iter()
                    .map(|(_, message)| (*message).to_owned())
                    .collect(),
                before
            )
        );
    }

    #[test]
    fn unparseable_settings_or_index_are_rejected() {
        let good = manifest_json(APP_ID, 1);
        let home = tempfile::tempdir().unwrap();
        lay_out(
            home.path(),
            &[("settings.toml", b"[core]\nmixed-port = 1234\n")],
        );
        let before = tree(home.path());
        let paths = AppPaths::at(home.path());
        let bad_settings = zip_of(&[
            (MANIFEST, &good),
            (SETTINGS, b"[core]\nmixed-port = \"x\"\n"),
        ]);
        let bad_index = zip_of(&[
            (MANIFEST, &good),
            (SETTINGS, b""),
            (PROFILES_INDEX, b"this is = = not toml"),
        ]);
        let kinds = [
            matches!(
                import_bytes(&paths, &bad_settings),
                Err(BackupError::InvalidSettings(_))
            ),
            matches!(
                import_bytes(&paths, &bad_index),
                Err(BackupError::InvalidProfiles(_))
            ),
        ];
        assert_eq!((kinds, tree(home.path())), ([true, true], before));
    }

    #[test]
    fn archives_the_app_could_not_start_from_are_rejected() {
        let good = manifest_json(APP_ID, 1);
        let settings: &[u8] = b"[core]\nmixed-port = 7890\n";
        let with = |extra: &[(&str, &[u8])]| {
            zip_of(
                &[
                    [(MANIFEST, good.as_slice()), (SETTINGS, settings)].as_slice(),
                    extra,
                ]
                .concat(),
            )
        };
        let cases: Vec<(Vec<u8>, &str)> = vec![
            (
                with(&[(PROFILES_INDEX, b"profiles = \"nope\"\n")]),
                "profiles in the archive are not valid",
            ),
            (
                with(&[(
                    PROFILES_INDEX,
                    b"[[profiles]]\nid = \"../x\"\nname = \"x\"\n",
                )]),
                "profiles in the archive are not valid",
            ),
            (
                with(&[(PROFILES_INDEX, WORK_INDEX)]),
                "profile work in the archive cannot be read",
            ),
            (
                with(&[
                    (PROFILES_INDEX, WORK_INDEX),
                    ("profiles/work.yaml", b"- not\n- a mapping\n"),
                ]),
                "profile work in the archive would not start: profile is not a YAML mapping",
            ),
            (
                with(&[
                    (PROFILES_INDEX, WORK_INDEX),
                    ("profiles/work.yaml", b"proxies: [\n"),
                ]),
                "profile work in the archive would not start: profile is not valid YAML",
            ),
            (
                with(&[
                    (PROFILES_INDEX, WORK_INDEX),
                    ("profiles/work.yaml", WORK_PROFILE),
                    ("overlays/work.yaml", b"prepand: {}\n"),
                ]),
                "profile work in the archive would not start: overlay is not valid",
            ),
            (
                with(&[
                    (PROFILES_INDEX, WORK_INDEX),
                    ("profiles/work.yaml", b"proxies: []\nrules: nope\n"),
                    ("overlays/work.yaml", b"append: {rules: ['MATCH,DIRECT']}\n"),
                ]),
                "profile work in the archive would not start: rules is not a sequence",
            ),
        ];
        let home = tempfile::tempdir().unwrap();
        lay_out(
            home.path(),
            &[
                ("settings.toml", b"[core]\nmixed-port = 1234\n"),
                ("profiles.toml", WORK_INDEX),
                ("profiles/work.yaml", WORK_PROFILE),
                (
                    "overlays/work.yaml",
                    b"prepend: {rules: ['DOMAIN,x,DIRECT']}\n",
                ),
            ],
        );
        let before = tree(home.path());
        let paths = AppPaths::at(home.path());
        let outcomes: Vec<String> = cases
            .iter()
            .map(|(archive, _)| match import_bytes(&paths, archive) {
                Ok(_) => "accepted".to_owned(),
                Err(error) => error.to_string(),
            })
            .collect();
        let expected: Vec<String> = cases
            .iter()
            .map(|(_, message)| (*message).to_owned())
            .collect();
        assert_eq!(
            (
                outcomes
                    .iter()
                    .zip(&expected)
                    .map(
                        |(outcome, message)| match outcome.starts_with(message.as_str()) {
                            true => message.clone(),
                            false => outcome.clone(),
                        }
                    )
                    .collect::<Vec<_>>(),
                tree(home.path())
            ),
            (expected, before)
        );
    }

    #[test]
    fn a_backup_made_while_attached_over_https_restores_and_still_checks_its_profiles() {
        // Startup accepts such a home: a core reached over HTTPS gets no config delivered.
        let settings: &[u8] = b"[core.source]\nkind = \"attach\"\n\
            endpoint = { kind = \"http\", url = \"https://127.0.0.1:9443\" }\n";
        let manifest = manifest_json(APP_ID, 1);
        let archive = |profile: &[u8]| {
            zip_of(&[
                (MANIFEST, manifest.as_slice()),
                (SETTINGS, settings),
                (PROFILES_INDEX, WORK_INDEX),
                ("profiles/work.yaml", profile),
            ])
        };
        let outcomes = [WORK_PROFILE, b"- not\n- a mapping\n"].map(|profile| {
            let home = tempfile::tempdir().unwrap();
            import_bytes(&AppPaths::at(home.path()), &archive(profile))
                .map(|_| {
                    Settings::load(&home.path().join(SETTINGS))
                        .unwrap()
                        .core
                        .source
                })
                .map_err(|error| error.to_string())
        });
        assert_eq!(
            outcomes,
            [
                Ok(CoreSource::Attach {
                    endpoint: AttachEndpoint::Http {
                        url: "https://127.0.0.1:9443".into(),
                        secret: None,
                    },
                    delivery: ConfigDelivery::Payload,
                }),
                Err(
                    "profile work in the archive would not start: profile is not a YAML mapping"
                        .to_owned()
                ),
            ]
        );
    }
}
