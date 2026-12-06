use super::*;
use crate::consent::testing::{base, key, manifest, package, with_capabilities};
use crate::install::records::Source;
use package::container::read;
use package::rotation::{Rotation, Statement};
use serde_json::{Value, json};

const ID: &str = "org.example.counter";

fn installed() -> Value {
    with_capabilities(
        base(ID, "1.2.0"),
        &["tabs.read", "net:api.example.org"],
        &["tabs.urls"],
    )
}

fn granted() -> BTreeSet<String> {
    BTreeSet::from(["tabs.read".to_string(), "net:api.example.org".to_string()])
}

/// Decides about `candidate` signed with key `signer` (plus `extra` files) against the
/// installed version pinned to key 1.
fn decide_with(
    kind: Kind,
    candidate: &Value,
    signer: u8,
    extra: &[(&str, &[u8])],
) -> Result<Decision, String> {
    let bytes = package(candidate, &key(signer), extra);
    let verified = read(&bytes).unwrap().verify().unwrap();
    decide(
        kind,
        &manifest(&installed()),
        &key(1).public_key(),
        &granted(),
        &manifest(candidate),
        &verified,
    )
}

fn update(candidate: &Value) -> Result<Decision, String> {
    decide_with(Kind::Update, candidate, 1, &[])
}

fn version(value: &Value, v: &str) -> Value {
    let mut value = value.clone();
    value["version"] = json!(v);
    value
}

#[test]
fn a_higher_version_asking_for_the_same_applies() {
    let decision = update(&version(&installed(), "1.3.0")).unwrap();
    assert_eq!(decision.key, KeyDecision::Same);
    assert!(decision.diff.is_empty(), "{:?}", decision.diff);
    assert!(decision.revoke.is_empty());
}

#[test]
fn the_same_or_a_lower_version_is_refused() {
    for v in ["1.2.0", "1.1.9", "1.2.0-rc.1", "0.9.0"] {
        let error = update(&version(&installed(), v)).unwrap_err();
        assert!(error.contains("1.2.0"), "{v}: {error}");
    }
}

#[test]
fn a_rollback_may_go_back_but_keeps_the_key_check() {
    let older = version(&installed(), "1.1.0");
    assert!(decide_with(Kind::Rollback, &older, 1, &[]).is_ok());
    let error = decide_with(Kind::Rollback, &older, 2, &[]).unwrap_err();
    assert!(error.contains("not signed by the publisher"), "{error}");
}

#[test]
fn another_plugin_id_is_refused() {
    let mut other = version(&installed(), "2.0.0");
    other["id"] = json!("org.example.other");
    assert!(update(&other).unwrap_err().contains("org.example.other"));
}

#[test]
fn a_package_signed_by_another_key_is_refused() {
    let error = decide_with(Kind::Update, &version(&installed(), "1.3.0"), 2, &[]).unwrap_err();
    assert!(error.contains("not signed by the publisher"), "{error}");
}

fn chain(id: &str, links: &[(u8, u8)]) -> Vec<u8> {
    Rotation::new(
        links
            .iter()
            .map(|(old, new)| Statement::sign(id, &key(*old), &key(*new).public_key()).unwrap())
            .collect(),
    )
    .unwrap()
    .to_json()
}

#[test]
fn a_rotation_chain_from_the_pinned_key_moves_the_pin() {
    let rotation = chain(ID, &[(1, 2), (2, 3)]);
    let decision = decide_with(
        Kind::Update,
        &version(&installed(), "1.3.0"),
        3,
        &[("key-rotation.json", &rotation)],
    )
    .unwrap();
    assert_eq!(
        decision.key,
        KeyDecision::Rotated {
            from: key(1).public_key(),
            to: key(3).public_key()
        }
    );
}

#[test]
fn rotation_abuse_is_refused() {
    // A chain that does not pass through the pinned key: another publisher's keys.
    let foreign = chain(ID, &[(4, 5)]);
    assert!(
        decide_with(
            Kind::Update,
            &version(&installed(), "1.3.0"),
            5,
            &[("key-rotation.json", &foreign)]
        )
        .is_err()
    );
    // A chain about another plugin, even from the pinned key, is refused when the
    // package is checked against its manifest; here, the pin decision refuses it too.
    let other = chain("org.example.other", &[(1, 6)]);
    let bytes = package(
        &version(&installed(), "1.3.0"),
        &key(6),
        &[("key-rotation.json", &other)],
    );
    let verified = read(&bytes).unwrap().verify().unwrap();
    assert!(
        verified
            .check_manifest(&manifest(&version(&installed(), "1.3.0")))
            .is_err()
    );
    assert!(
        decide(
            Kind::Update,
            &manifest(&installed()),
            &key(1).public_key(),
            &granted(),
            &manifest(&version(&installed(), "1.3.0")),
            &verified
        )
        .is_err()
    );
    // A rollback cannot be used to skip the key check either.
    assert!(
        decide_with(
            Kind::Rollback,
            &version(&installed(), "1.0.0"),
            5,
            &[("key-rotation.json", &foreign)]
        )
        .is_err()
    );
}

#[test]
fn added_capabilities_hosts_sites_pieces_and_memory_need_consent() {
    let newer = version(&installed(), "2.0.0");
    let mut cases: Vec<(&str, Value)> = vec![
        (
            "capability",
            with_capabilities(
                newer.clone(),
                &["tabs.read", "net:api.example.org", "history.read"],
                &["tabs.urls"],
            ),
        ),
        (
            "host",
            with_capabilities(
                newer.clone(),
                &["tabs.read", "net:api.example.org", "net:b.example.org"],
                &["tabs.urls"],
            ),
        ),
        (
            "optional capability",
            with_capabilities(
                newer.clone(),
                &["tabs.read", "net:api.example.org"],
                &["tabs.urls", "clipboard.read"],
            ),
        ),
        (
            "sensitive capability",
            with_capabilities(
                newer.clone(),
                &["tabs.read", "net:api.example.org", "automation"],
                &["tabs.urls"],
            ),
        ),
        (
            "now required",
            with_capabilities(
                newer.clone(),
                &["tabs.read", "net:api.example.org", "tabs.urls"],
                &[],
            ),
        ),
    ];
    let mut piece = newer.clone();
    piece["replaces"] = json!(["tab_list"]);
    cases.push(("piece", piece));
    let mut memory = newer.clone();
    memory["logic"]["memory_mib"] = json!(32);
    cases.push(("memory", memory));
    for (what, candidate) in cases {
        let decision = update(&candidate).unwrap();
        assert!(!decision.diff.is_empty(), "{what}");
        assert!(
            !decision.diff.lines().is_empty(),
            "{what}: {:?}",
            decision.diff
        );
    }
}

#[test]
fn added_sites_need_consent() {
    let with_sites = |sites: Value, v: &str| {
        let mut value = with_capabilities(base(ID, v), &["automation"], &[]);
        value["scopes"]["automation"]["sites"] = sites;
        value
    };
    let old = with_sites(json!(["shop.example"]), "1.0.0");
    let decide_sites = |new: Value| {
        let candidate = with_sites(new, "1.1.0");
        let bytes = package(&candidate, &key(1), &[]);
        let verified = read(&bytes).unwrap().verify().unwrap();
        decide(
            Kind::Update,
            &manifest(&old),
            &key(1).public_key(),
            &BTreeSet::from(["automation".to_string()]),
            &manifest(&candidate),
            &verified,
        )
        .unwrap()
        .diff
        .sites
    };
    assert!(decide_sites(json!(["shop.example"])).is_empty());
    assert_eq!(
        decide_sites(json!(["shop.example", "*.shop.example"])),
        ["*.shop.example"]
    );
    assert_eq!(decide_sites(json!(["*"])), ["all sites"]);
}

#[test]
fn a_lower_memory_limit_or_fewer_capabilities_apply_and_revoke_silently() {
    let mut fewer = with_capabilities(version(&installed(), "1.3.0"), &["tabs.read"], &[]);
    fewer["logic"]["memory_mib"] = json!(8);
    let decision = update(&fewer).unwrap();
    assert!(decision.diff.is_empty(), "{:?}", decision.diff);
    assert_eq!(decision.revoke, ["net:api.example.org"]);
}

#[test]
fn a_rollback_can_be_done_once() {
    let old = Record {
        id: ID.to_string(),
        version: "1.2.0".to_string(),
        key: key(1).public_key().to_hex(),
        package_sha256: "a".repeat(64),
        source: Source::FILE,
        installed: 10,
        updated: 10,
        enabled: true,
        auto_update: false,
        grants: granted(),
        event_switches: Default::default(),
        previous: None,
        containers: Default::default(),
    };
    let updated = next_record(
        &old,
        Kind::Update,
        "1.3.0",
        &"b".repeat(64),
        &key(1).public_key(),
        granted(),
        20,
    );
    assert_eq!(
        updated.previous,
        Some(Previous {
            version: "1.2.0".to_string(),
            package_sha256: "a".repeat(64)
        })
    );
    assert_eq!(updated.version, "1.3.0");
    assert_eq!(updated.updated, 20);
    assert_eq!(updated.installed, 10);
    let rolled = next_record(
        &updated,
        Kind::Rollback,
        "1.2.0",
        &"a".repeat(64),
        &key(1).public_key(),
        granted(),
        30,
    );
    assert_eq!(rolled.version, "1.2.0");
    assert_eq!(rolled.previous, None, "nothing is left to roll back to");
}

#[test]
fn allowed_containers_are_kept_only_while_the_grant_is_kept() {
    let mut grants = granted();
    grants.insert("containers.protected".to_string());
    let old = Record {
        id: ID.to_string(),
        version: "1.2.0".to_string(),
        key: key(1).public_key().to_hex(),
        package_sha256: "a".repeat(64),
        source: Source::FILE,
        installed: 10,
        updated: 10,
        enabled: true,
        auto_update: false,
        grants: grants.clone(),
        event_switches: Default::default(),
        previous: None,
        containers: [3, 7].into(),
    };
    let next = |grants| {
        next_record(
            &old,
            Kind::Update,
            "1.3.0",
            &"b".repeat(64),
            &key(1).public_key(),
            grants,
            20,
        )
    };
    assert_eq!(next(grants).containers, [3, 7].into());
    // The new version no longer lists it, so the grant was revoked: no container stays.
    assert!(next(granted()).containers.is_empty());
}
