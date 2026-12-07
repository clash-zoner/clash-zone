//! A restore takes exactly the archives the app could start from, over every archive a small set
//! of settings, index, profile and overlay files makes.

use std::{
    collections::BTreeMap,
    fs,
    io::{Cursor, Write as _},
    path::Path,
};

use zip::{ZipWriter, write::SimpleFileOptions};

use super::{Manifest, import_bytes};
use crate::{APP_ID, AppPaths, ProfileStore, Settings, overlay::Overlay, runtime};

const WORK_INDEX: &[u8] = b"active = \"work\"\n\n[[profiles]]\nid = \"work\"\nname = \"Work\"\n\
    updated-at = 1700000000\nsource = { kind = \"local\" }\n";

/// Valid settings, and settings that do not load.
const SETTINGS: [&[u8]; 2] = [
    b"[core]\nmixed-port = 7890\n",
    b"[core]\nmixed-port = 'x'\n",
];
/// No index, one naming the profile `work`, and one the store does not read.
const INDEX: [Option<&[u8]>; 3] = [None, Some(WORK_INDEX), Some(b"profiles = \"nope\"\n")];
/// `work`'s file: missing, good, not a mapping, broken YAML, and a `rules` that is not a list.
const PROFILE: [Option<&[u8]>; 5] = [
    None,
    Some(b"proxies: [{name: a, type: direct}]\nrules: ['MATCH,a']\n"),
    Some(b"- not\n- a mapping\n"),
    Some(b"proxies: [\n"),
    Some(b"proxies: []\nrules: nope\n"),
];
/// `work`'s overlay: none, good, an unknown operation, and one adding to the rules list.
const OVERLAY: [Option<&[u8]>; 4] = [
    None,
    Some(b"prepend: {rules: ['DOMAIN,x,DIRECT']}\n"),
    Some(b"prepand: {}\n"),
    Some(b"append: {rules: ['MATCH,DIRECT']}\n"),
];

/// The home a restore starts from: one the app runs on.
const HOME: [(&str, &[u8]); 4] = [
    ("settings.toml", b"[core]\nmixed-port = 1234\n"),
    ("profiles.toml", WORK_INDEX),
    (
        "profiles/work.yaml",
        b"proxies: [{name: b, type: direct}]\nrules: ['MATCH,b']\n",
    ),
    (
        "overlays/work.yaml",
        b"prepend: {rules: ['DOMAIN,old,DIRECT']}\n",
    ),
];

fn lay_out(root: &Path, files: &[(&str, &[u8])]) {
    files.iter().for_each(|(name, contents)| {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    });
}

/// Every file under `root` by its relative path; directories only through their files.
fn files(root: &Path) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            match path.is_dir() {
                true => pending.push(path),
                false => {
                    let relative = path.strip_prefix(root).unwrap().to_string_lossy();
                    found.insert(
                        relative.into_owned(),
                        String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned(),
                    );
                }
            }
        }
    }
    found
}

/// What startup needs of a home, and switching to any profile: the settings and the profile store
/// load, and every profile in the index builds into a runtime config with its overlay.
fn starts_from(paths: &AppPaths) -> bool {
    Settings::load(&paths.settings_file())
        .ok()
        .zip(ProfileStore::open(paths.clone()).ok())
        .is_some_and(|(settings, profiles)| {
            profiles.list().into_iter().all(|profile| {
                profiles
                    .content(&profile.id)
                    .ok()
                    .zip(Overlay::load(paths, profile.id.as_str()).ok())
                    .is_some_and(|(content, overlay)| {
                        runtime::build(&content, &overlay, &settings.core, paths).is_ok()
                    })
            })
        })
}

#[test]
fn a_restore_takes_exactly_the_archives_the_app_could_start_from() {
    let manifest = serde_json::to_vec(&Manifest {
        app_id: APP_ID.to_owned(),
        version: 1,
        created_at: 0,
    })
    .unwrap();
    // Every combination of the pieces: the domain is complete for them.
    let archives = SETTINGS.iter().flat_map(|settings| {
        INDEX.iter().flat_map(move |index| {
            PROFILE.iter().flat_map(move |profile| {
                OVERLAY.iter().map(move |overlay| {
                    [
                        Some(("settings.toml", *settings)),
                        index.map(|index| ("profiles.toml", index)),
                        profile.map(|profile| ("profiles/work.yaml", profile)),
                        overlay.map(|overlay| ("overlays/work.yaml", overlay)),
                    ]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                })
            })
        })
    });
    let (outcomes, expected): (Vec<_>, Vec<_>) = archives
        .map(|entries| {
            let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
            for (name, content) in [("manifest.json", manifest.as_slice())]
                .iter()
                .chain(&entries)
            {
                writer
                    .start_file(*name, SimpleFileOptions::default())
                    .unwrap();
                writer.write_all(content).unwrap();
            }
            let archive = writer.finish().unwrap().into_inner();
            let (home, unpacked) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            lay_out(home.path(), &HOME);
            lay_out(unpacked.path(), &entries);
            let before = files(home.path());
            let accepted = import_bytes(&AppPaths::at(home.path()), &archive).is_ok();
            let loads = starts_from(&AppPaths::at(unpacked.path()));
            let label = entries
                .iter()
                .map(|(name, content)| format!("{name}: {:?}", String::from_utf8_lossy(content)))
                .collect::<Vec<_>>();
            (
                (label.clone(), accepted, files(home.path())),
                // Taken whole, or the home left as it was.
                (
                    label,
                    loads,
                    match loads {
                        true => files(unpacked.path()),
                        false => before,
                    },
                ),
            )
        })
        .unzip();
    assert_eq!((outcomes.len(), outcomes), (120, expected));
}
