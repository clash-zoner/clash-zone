use serde_yaml_ng::Mapping;

use super::*;

fn mapping(text: &str) -> Mapping {
    serde_yaml_ng::from_str(text).unwrap()
}

fn overlay(text: &str) -> Overlay {
    serde_yaml_ng::from_str(text).unwrap()
}

#[test]
fn override_merges_mappings_and_replaces_everything_else() {
    let profile = mapping(
        "dns: {enable: true, nameserver: [a], nested: {x: 1, y: 2}}\n\
         mode: rule\n\
         list: [1, 2]\n\
         scalar: 1\n\
         map: {k: v}\n",
    );
    let overlay = overlay(
        "override:\n  \
           dns: {nameserver: [b, c], nested: {y: 3, z: 4}}\n  \
           mode: global\n  \
           list: [9]\n  \
           scalar: {now: a-map}\n  \
           map: 5\n  \
           added: true\n",
    );
    assert_eq!(
        compose(&profile, &overlay).unwrap(),
        mapping(
            "dns: {enable: true, nameserver: [b, c], nested: {x: 1, y: 3, z: 4}}\n\
             mode: global\n\
             list: [9]\n\
             scalar: {now: a-map}\n\
             map: 5\n\
             added: true\n",
        )
    );
}

#[test]
fn remove_runs_before_override() {
    let profile = mapping("dns: {enable: true}\nkeep: 1\n");
    let overlay = overlay("remove: [dns, never-there]\noverride: {dns: {nameserver: [a]}}\n");
    assert_eq!(
        compose(&profile, &overlay).unwrap(),
        mapping("dns: {nameserver: [a]}\nkeep: 1\n")
    );
}

#[test]
fn entries_replace_same_named_ones_and_keep_the_rest_in_order() {
    let profile = mapping(
        "proxies:\n  \
           - {name: a, from: profile}\n  \
           - {name: b, from: profile}\n  \
           - {name: c, from: profile}\n\
         proxy-groups:\n  \
           - {name: G, from: profile}\n",
    );
    let overlay = overlay(
        "prepend:\n  \
           proxies: [{name: b, from: prepend}]\n  \
           proxy-groups: [{name: H, from: prepend}]\n\
         append:\n  \
           proxies: [{name: a, from: append}, {name: d, from: append}]\n  \
           proxy-groups: [{name: G, from: append}]\n",
    );
    assert_eq!(
        compose(&profile, &overlay).unwrap(),
        mapping(
            "proxies:\n  \
               - {name: b, from: prepend}\n  \
               - {name: c, from: profile}\n  \
               - {name: a, from: append}\n  \
               - {name: d, from: append}\n\
             proxy-groups:\n  \
               - {name: H, from: prepend}\n  \
               - {name: G, from: append}\n",
        )
    );
}

#[test]
fn exact_repeats_of_rules_and_nameless_entries_are_left_out() {
    let profile = mapping(
        "rules: ['DOMAIN,a,PROXY', 'DOMAIN,b,DIRECT', 'DOMAIN,c,REJECT', 'MATCH,DIRECT']\n\
         proxies: [just-a-string, {server: no-name}, {name: x}]\n",
    );
    let overlay = overlay(
        "prepend:\n  \
           rules: ['DOMAIN,c,REJECT', 'DOMAIN,d,PROXY', 'DOMAIN,d,PROXY']\n  \
           proxies: [{server: no-name}]\n\
         append:\n  \
           rules: ['DOMAIN,b,DIRECT', 'DOMAIN,e,PROXY', 'DOMAIN,e,PROXY', 'DOMAIN,d,PROXY']\n  \
           proxies: [just-a-string, other-string]\n",
    );
    assert_eq!(
        compose(&profile, &overlay).unwrap(),
        mapping(
            "rules:\n  \
               - DOMAIN,c,REJECT\n  \
               - DOMAIN,d,PROXY\n  \
               - DOMAIN,a,PROXY\n  \
               - DOMAIN,b,DIRECT\n  \
               - MATCH,DIRECT\n  \
               - DOMAIN,e,PROXY\n\
             proxies: [{server: no-name}, just-a-string, {name: x}, other-string]\n",
        )
    );
}

#[test]
fn the_later_entry_wins_when_the_overlay_repeats_a_name() {
    let profile = mapping("proxies: [{name: x, v: 0}, {name: y, v: 0}]\n");
    let overlay = overlay(
        "prepend:\n  proxies: [{name: x, v: 1}, {name: x, v: 2}]\n\
         append:\n  proxies: [{name: x, v: 3}]\n",
    );
    assert_eq!(
        compose(&profile, &overlay).unwrap(),
        mapping("proxies: [{name: y, v: 0}, {name: x, v: 3}]\n")
    );
    let prepend_only = Overlay {
        append: Insertions::default(),
        ..overlay
    };
    assert_eq!(
        compose(&profile, &prepend_only).unwrap(),
        mapping("proxies: [{name: x, v: 2}, {name: y, v: 0}]\n")
    );
}

#[test]
fn a_list_that_cannot_take_entries_is_reported_by_key() {
    let errors = [
        ("rules: nope\n", "prepend:\n  rules: ['MATCH,DIRECT']\n"),
        ("proxies: {a: 1}\n", "append:\n  proxies: [{name: a}]\n"),
        (
            "proxy-groups: []\n",
            "override: {proxy-groups: 3}\nappend:\n  proxy-groups: [{name: a}]\n",
        ),
    ]
    .map(|(profile, overlay_text)| {
        compose(&mapping(profile), &overlay(overlay_text))
            .unwrap_err()
            .to_string()
    });
    assert_eq!(
        errors,
        [
            "rules is not a sequence",
            "proxies is not a sequence",
            "proxy-groups is not a sequence",
        ]
    );
}

#[test]
fn a_list_the_overlay_does_not_touch_is_left_alone() {
    let profile = mapping("rules: nope\nproxies: [{name: a}]\n");
    let overlay = overlay("append:\n  proxies: [{name: b}]\n");
    assert_eq!(
        compose(&profile, &overlay).unwrap(),
        mapping("rules: nope\nproxies: [{name: a}, {name: b}]\n")
    );
}

#[test]
fn a_missing_file_and_an_empty_file_are_empty_overlays() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    let missing = Overlay::load(&paths, "none").unwrap();
    std::fs::create_dir_all(paths.overlays_dir()).unwrap();
    let loaded = ["blank", "comments"].map(|id| {
        let text = match id {
            "blank" => "",
            _ => "# nothing here yet\n",
        };
        std::fs::write(paths.overlays_dir().join(format!("{id}.yaml")), text).unwrap();
        Overlay::load(&paths, id).unwrap()
    });
    assert_eq!(
        (missing, loaded),
        (Overlay::default(), [Overlay::default(), Overlay::default()])
    );
}

#[test]
fn save_writes_only_the_sections_in_use_and_load_reads_them_back() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    let saved = overlay(
        "prepend:\n  rules: ['DOMAIN,ads.example.com,REJECT']\n\
         override: {dns: {ipv6: false}}\n\
         remove: [log-level]\n",
    );
    saved.save(&paths, "abc").unwrap();
    assert_eq!(
        (
            std::fs::read_to_string(paths.overlays_dir().join("abc.yaml")).unwrap(),
            Overlay::load(&paths, "abc").unwrap(),
        ),
        (
            "prepend:\n  rules:\n  - DOMAIN,ads.example.com,REJECT\n\
             override:\n  dns:\n    ipv6: false\n\
             remove:\n- log-level\n"
                .to_owned(),
            saved,
        )
    );
}

#[test]
fn unknown_keys_are_reported_instead_of_ignored() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    std::fs::create_dir_all(paths.overlays_dir()).unwrap();
    std::fs::write(paths.overlays_dir().join("typo.yaml"), "prepand: {}\n").unwrap();
    assert!(matches!(
        Overlay::load(&paths, "typo"),
        Err(OverlayError::Yaml(_))
    ));
}

#[test]
fn ids_cannot_leave_the_overlays_directory() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppPaths::at(home.path());
    let ids = ["", ".", "..", "../x", "a/b", "/abs"];
    assert_eq!(
        ids.map(|id| Overlay::load(&paths, id).unwrap_err().to_string()),
        ids.map(|id| format!("{id:?} cannot be used as an overlay file name"))
    );
}
