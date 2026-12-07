//! Underscore spellings of known checksum algorithms (`SHA_256`), which some
//! servers send for the TEA 1.0.0 names (`SHA-256`).

use libtea_core::enums::EnumKnowledge;
use libtea_core::{
    parse_artifact, verify_checksums, Checksum, ChecksumAlgorithm, IntegrityOutcome, LockFile, Tei,
};

const KNOWN: [(ChecksumAlgorithm, &str); 11] = [
    (ChecksumAlgorithm::Sha1, "SHA-1"),
    (ChecksumAlgorithm::Sha256, "SHA-256"),
    (ChecksumAlgorithm::Sha384, "SHA-384"),
    (ChecksumAlgorithm::Sha512, "SHA-512"),
    (ChecksumAlgorithm::Sha3_256, "SHA3-256"),
    (ChecksumAlgorithm::Sha3_384, "SHA3-384"),
    (ChecksumAlgorithm::Sha3_512, "SHA3-512"),
    (ChecksumAlgorithm::Blake2b256, "BLAKE2b-256"),
    (ChecksumAlgorithm::Blake2b384, "BLAKE2b-384"),
    (ChecksumAlgorithm::Blake2b512, "BLAKE2b-512"),
    (ChecksumAlgorithm::Blake3, "BLAKE3"),
];

// SHA-1("tea"), and a 64-hex value that is not SHA-256("tea").
const WRONG_SHA256: &str = "0000000000000000000000000000000000000000000000000000000000000000";
const SHA1_TEA: &str = "75490f32c06a50051804339453d3fe2f0cd5564b";

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn checksum_json(alg: &str, value: &str) -> String {
    format!(r#"{{"algType": "{alg}", "algValue": "{value}"}}"#)
}

#[test]
fn every_known_algorithm_reads_its_underscore_spelling() {
    for (variant, canonical) in KNOWN {
        assert_eq!(ChecksumAlgorithm::from_wire_lenient(canonical), variant);
        let alias = canonical.replace('-', "_");
        assert_eq!(
            ChecksumAlgorithm::from_wire_lenient(&alias),
            variant,
            "{alias}"
        );
        assert_eq!(
            ChecksumAlgorithm::from_wire_lenient(&alias).as_str(),
            canonical
        );
        let parsed: ChecksumAlgorithm = serde_json::from_str(&format!("\"{alias}\"")).unwrap();
        assert_eq!(parsed, variant);
        assert_eq!(
            serde_json::to_string(&parsed).unwrap(),
            format!("\"{canonical}\"")
        );
    }
}

#[test]
fn from_wire_stays_exact() {
    assert_eq!(
        ChecksumAlgorithm::from_wire("SHA_256"),
        ChecksumAlgorithm::Other("SHA_256".to_owned())
    );
}

#[test]
fn case_and_other_unknown_names_stay_other_unchanged() {
    for name in [
        "sha_256",
        "Sha_256",
        "sha-256",
        "BLAKE2B_256",
        "blake3",
        "SHA__256",
        "_SHA-256",
        "SHA-256_",
        "SHA_3_256",
        "SHA_257",
        "MD5",
        "MD_5",
        "_",
        "",
    ] {
        let parsed = ChecksumAlgorithm::from_wire_lenient(name);
        assert_eq!(parsed, ChecksumAlgorithm::Other(name.to_owned()), "{name}");
        assert_eq!(parsed.knowledge(), EnumKnowledge::Unknown);
        assert_eq!(parsed.as_str(), name);
    }
}

#[test]
fn a_checksum_with_an_underscore_name_reads_and_writes_the_spec_name() {
    let hex = sha256_hex(b"tea");
    let checksum: Checksum = serde_json::from_str(&checksum_json("SHA_256", &hex)).unwrap();
    assert_eq!(checksum.algorithm(), &ChecksumAlgorithm::Sha256);
    let written = serde_json::to_value(&checksum).unwrap();
    assert_eq!(written["algType"], "SHA-256");
    assert_eq!(written["algValue"], hex.as_str());
}

#[test]
fn an_underscore_sha256_is_verified_not_unsupported() {
    let checksum: Checksum =
        serde_json::from_str(&checksum_json("SHA_256", &sha256_hex(b"tea"))).unwrap();
    let report = verify_checksums(b"tea", &[checksum]);
    assert_eq!(report.outcome, IntegrityOutcome::Verified);
    assert_eq!(report.checks[0].algorithm, "SHA-256");
    assert!(report.checks[0].supported);

    let wrong: Checksum = serde_json::from_str(&checksum_json("SHA_256", WRONG_SHA256)).unwrap();
    assert_eq!(
        verify_checksums(b"tea", &[wrong]).outcome,
        IntegrityOutcome::Failed
    );
}

#[test]
fn an_underscore_sha1_is_still_weak() {
    let checksum: Checksum = serde_json::from_str(&checksum_json("SHA_1", SHA1_TEA)).unwrap();
    assert_eq!(checksum.algorithm(), &ChecksumAlgorithm::Sha1);
    assert!(checksum.algorithm().is_weak());
    let report = verify_checksums(b"tea", &[checksum]);
    assert_eq!(report.outcome, IntegrityOutcome::Weak);
    assert!(report.checks[0].weak);
}

#[test]
fn a_known_alias_must_have_the_digest_length() {
    // As `Other`, a 40-character value was accepted; as SHA-256 it is too short.
    assert!(serde_json::from_str::<Checksum>(&checksum_json("SHA_256", SHA1_TEA)).is_err());
}

#[test]
fn artifact_metadata_with_an_underscore_name_parses_to_the_known_algorithm() {
    let json = format!(
        r#"{{
          "uuid": "2ff3ae7c-8eab-4e0b-9b8b-1a0c4c4c1c2d",
          "version": 1,
          "type": "BOM",
          "createdDate": "2026-01-02T03:04:05Z",
          "formats": [{{"mediaType": "application/json", "url": "https://cdn.example.com/sbom.json",
                        "checksums": [{}, {}]}}]
        }}"#,
        checksum_json("SHA3_512", &"a".repeat(128)),
        checksum_json("sha_256", &"b".repeat(64)),
    );
    let artifact = parse_artifact(json.as_bytes()).unwrap();
    let checksums = artifact.formats[0].checksums.as_ref().unwrap();
    assert_eq!(checksums[0].algorithm(), &ChecksumAlgorithm::Sha3_512);
    assert_eq!(
        checksums[1].algorithm(),
        &ChecksumAlgorithm::Other("sha_256".to_owned())
    );
}

#[test]
fn the_lock_file_keeps_algorithm_text_as_written() {
    // The lock is this crate's own strict format and is written with spec
    // names. An alias in a hand-made lock is not rewritten: it stays an
    // unknown algorithm, as before.
    let lock = format!(
        r#"{{
  "schemaVersion": 1,
  "tei": "tei://example.com/uuid/2ff3ae7c-8eab-4e0b-9b8b-1a0c4c4c1c2d",
  "server": "https://tea.example.com/",
  "apiVersion": "1.0.0",
  "specCommit": "962a0228af1bfcc1232ac3f79239317ff33fdb04",
  "productRelease": "2ff3ae7c-8eab-4e0b-9b8b-1a0c4c4c1c2d",
  "collectionVersion": 1,
  "artifacts": [
    {{
      "uuid": "11111111-1111-4111-8111-111111111111",
      "revision": 1,
      "type": "BOM",
      "mediaType": "text/plain",
      "size": 3,
      "checksums": [{{"algorithm": "SHA_256", "value": "{}"}}],
      "integrity": "Verified",
      "fetchedAt": "2026-11-08T00:00:00Z"
    }}
  ]
}}
"#,
        sha256_hex(b"tea")
    );
    let parsed = LockFile::parse(lock.as_bytes()).unwrap();
    assert_eq!(parsed.artifacts[0].checksums[0].algorithm, "SHA_256");
    assert!(parsed.to_json().unwrap().contains("\"SHA_256\""));
}

#[test]
fn a_tei_hash_type_must_use_the_spec_name() {
    let hex = sha256_hex(b"tea");
    let canonical = Tei::parse(&format!("tei://example.com/hash/SHA-256:{hex}")).unwrap();
    canonical.validate_registry().unwrap();
    let alias = Tei::parse(&format!("tei://example.com/hash/SHA_256:{hex}")).unwrap();
    assert!(alias.validate_registry().is_err());
}
