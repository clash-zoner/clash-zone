use super::*;
use crate::{
    overlay::Overlay,
    paths::AppPaths,
    runtime::{build, write},
    settings::CoreSettings,
};

/// Recorded from `mihomo -t` 1.19.34 on a config whose last rule names a missing group.
const REJECTED: &str = "\
time=\"2026-12-03T20:25:52.677715755+08:00\" level=info msg=\"Start initial configuration in progress\"
time=\"2026-12-03T20:25:52.677879825+08:00\" level=info msg=\"Geodata Loader mode: memconservative\"
time=\"2026-12-03T20:25:52.677911946+08:00\" level=error msg=\"rules[0] [MATCH,NOSUCHGROUP] error: proxy [NOSUCHGROUP] not found\"
configuration file /tmp/zz/bad.yaml test failed
";

#[test]
fn the_message_is_the_error_records_without_the_log_decoration() {
    assert_eq!(
        failure_message(REJECTED),
        Some("rules[0] [MATCH,NOSUCHGROUP] error: proxy [NOSUCHGROUP] not found".to_owned())
    );
}

#[test]
fn quoted_messages_are_unescaped_and_every_error_is_kept() {
    let output = "\
time=\"t\" level=error msg=\"open \\\"a b\\\": no such file\"
time=\"t\" level=warning msg=\"not an error\"
time=\"t\" level=fatal msg=\"C:\\\\core\\\\home\"
time=\"t\" level=error msg=bare
";
    assert_eq!(
        failure_message(output),
        Some("open \"a b\": no such file\nC:\\core\\home\nbare".to_owned())
    );
}

#[test]
fn output_without_error_records_is_returned_whole() {
    assert_eq!(
        [
            failure_message("panic: boom\n\ngoroutine 1 [running]:\n"),
            failure_message(" \n"),
        ],
        [
            Some("panic: boom\n\ngoroutine 1 [running]:".to_owned()),
            None
        ]
    );
}

#[tokio::test]
async fn a_missing_config_is_not_mistaken_for_a_valid_one() {
    let home = tempfile::tempdir().unwrap();
    // The binary is never reached, and mihomo itself would create the file and succeed.
    let result = validate(
        Path::new("/nonexistent/mihomo"),
        home.path(),
        &home.path().join("runtime.yaml"),
    )
    .await;
    assert!(matches!(result, Err(ValidationError::ConfigMissing(_))));
}

#[tokio::test]
async fn a_missing_home_and_a_missing_binary_are_reported() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("runtime.yaml");
    std::fs::write(&file, "mixed-port: 7890\n").unwrap();
    let results = [
        validate(
            Path::new("/nonexistent/mihomo"),
            &home.path().join("absent"),
            &file,
        )
        .await,
        validate(Path::new("/nonexistent/mihomo"), home.path(), &file).await,
    ];
    assert_eq!(
        results.map(|result| match result {
            Err(ValidationError::HomeMissing(_)) => "home",
            Err(ValidationError::Spawn { .. }) => "spawn",
            Ok(()) | Err(_) => "other",
        }),
        ["home", "spawn"]
    );
}

/// The real binary from the devshell; the end-to-end tests skip without it.
fn mihomo() -> Option<PathBuf> {
    std::env::var_os("MIHOMO_BIN")
        .map(PathBuf::from)
        .or_else(|| {
            eprintln!("skipping: MIHOMO_BIN is not set; run the tests inside `nix develop`");
            None
        })
}

/// Build `profile` into a runtime config under a temporary home and ask mihomo about it.
async fn check(binary: &Path, rules: &str) -> Result<(), ValidationError> {
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    let profile = format!(
        "proxies:\n  \
           - {{name: a, type: ss, server: 127.0.0.1, port: 8388, cipher: aes-128-gcm, password: pw}}\n\
         proxy-groups:\n  \
           - {{name: PROXY, type: select, proxies: [a, DIRECT]}}\n\
         rules:\n  - {rules}\n"
    );
    let yaml = build(
        &profile,
        &Overlay::default(),
        &CoreSettings::default(),
        &paths,
    )
    .unwrap();
    write(&paths, &yaml).unwrap();
    validate(binary, &paths.core_home(), &paths.runtime_config()).await
}

#[tokio::test]
async fn mihomo_accepts_a_config_built_from_a_valid_profile() {
    let Some(binary) = mihomo() else { return };
    assert!(check(&binary, "MATCH,PROXY").await.is_ok());
}

#[tokio::test]
async fn mihomo_rejects_a_bad_config_with_its_own_message() {
    let Some(binary) = mihomo() else { return };
    let Err(ValidationError::Rejected { message }) = check(&binary, "MATCH,NOSUCHGROUP").await
    else {
        panic!("mihomo should have rejected the config");
    };
    assert_eq!(
        message,
        "rules[0] [MATCH,NOSUCHGROUP] error: proxy [NOSUCHGROUP] not found"
    );
}
