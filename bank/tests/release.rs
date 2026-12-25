//! Reads the releases in `conformance`, and makes new ones.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

use cellsh_bank::git::Objects;
use cellsh_bank::{Draft, Files, Key, Release, decrypt, encrypt, hex, is_encrypted, make, verify};
use serde_json::Value;

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/conformance")
}

fn read(name: &str) -> Vec<u8> {
    std::fs::read(folder().join(name)).unwrap()
}

fn key() -> Key {
    Key::parse(&"11".repeat(32)).unwrap()
}

fn error<T>(result: cellsh_bank::Result<T>) -> String {
    result.err().expect("should be refused").to_string()
}

#[test]
fn every_release_is_judged_as_cases_json_says() {
    let all: Value = serde_json::from_slice(&read("cases.json")).unwrap();
    let cases = all["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 26);
    for case in cases {
        let name = case["file"].as_str().unwrap();
        let mut data = read(name);
        let outcome = case["outcome"].as_str().unwrap();
        assert_eq!(is_encrypted(&data), outcome == "encrypted", "{name}");
        if outcome == "encrypted" {
            assert!(error(decrypt(&data, "wrong")).contains("cannot decrypt"));
            data = decrypt(&data, all["passphrase"].as_str().unwrap()).unwrap();
        }
        match verify(&data) {
            Ok(release) => {
                assert_ne!(outcome, "invalid", "{name} is accepted");
                assert_eq!(release.id, case["release_id"].as_str().unwrap(), "{name}");
                assert_eq!(release.manifest.release.tag, case["tag"].as_str().unwrap(), "{name}");
                assert_eq!(hex(&release.commit), case["commit"].as_str().unwrap(), "{name}");
                assert_eq!(release.files.len() as u64, case["files"].as_u64().unwrap(), "{name}");
                assert_eq!(release.manifest.publisher_id, all["publisher_id"].as_str().unwrap(), "{name}");
            }
            Err(error) => {
                assert_eq!(outcome, "invalid", "{name}: {error}");
                println!("{name}: {error}");
            }
        }
    }
}

#[test]
fn a_changed_byte_never_goes_unnoticed_and_never_crashes() {
    let data = read("valid-1.0.0.bank");
    for at in (0..data.len()).step_by(7) {
        let mut changed = data.clone();
        changed[at] ^= 0x41;
        // Only unused parts of the archive headers may differ.
        if let Ok(release) = verify(&changed) {
            assert_eq!(release.id, verify(&data).unwrap().id, "byte {at}");
        }
        let _ = verify(&data[..at]);
    }
}

#[test]
fn a_damaged_pack_never_crashes() {
    use sha1::{Digest, Sha1};
    // Packed by git, with objects stored as changes.
    let folder = tempfile::tempdir().unwrap();
    let script = "git init -q . && for i in 1 2 3 4 5 6; do seq $i 400 > f; seq 1 $i > g$i; git add .; \
                  git -c user.name=t -c user.email=t@localhost commit -qm $i; done; \
                  git repack -adfq --depth=50; cp .git/objects/pack/*.pack pack";
    assert!(Command::new("sh").args(["-c", script]).current_dir(&folder).status().unwrap().success());
    let pack = std::fs::read(folder.path().join("pack")).unwrap();
    let mut objects = Objects::default();
    objects.add_pack(&pack).unwrap();
    assert_eq!(objects.iter().count(), 6 + 6 + 12);

    let body = &pack[..pack.len() - 20];
    for at in 0..body.len() {
        for change in [1, 0x10, 0x80, 0xff] {
            let mut changed = body.to_vec();
            changed[at] ^= change;
            let checksum = Sha1::digest(&changed);
            changed.extend_from_slice(&checksum);
            // Whether it is refused does not matter here.
            let _ = Objects::default().add_pack(&changed);
        }
    }
}

fn next(files: &Files, version: &str) -> cellsh_bank::Result<(Release, Vec<u8>)> {
    make(&Draft { files, version, source_commit: &[7; 20], time: 1_792_756_800 }, &key())
}

#[test]
fn a_bank_can_be_released_again_with_changes() {
    let mut files = verify(&read("rich-1.0.0.bank")).unwrap().files;
    files.insert("bin/tool".into(), Rc::new(b"\0asm\x01\0\0\0".to_vec()));
    files.insert("bin-other".into(), Rc::new(vec![b'x'; 100_000]));
    let (release, data) = next(&files, "2.5.0").unwrap();
    assert_eq!(release.manifest.bank.version, "2.5.0");
    assert_eq!(release.manifest.release.created_at, "2026-10-23T12:00:00Z");
    assert_eq!(release.files.len(), files.len());
    assert_eq!(release.files["bin/tool"], files["bin/tool"]);

    let clear = decrypt(&encrypt(&data, "secret").unwrap(), "secret").unwrap();
    assert_eq!(clear, data);
}

#[test]
fn git_reads_the_bundle_of_a_release() {
    let files = verify(&read("rich-1.0.0.bank")).unwrap().files;
    let (release, data) = next(&files, "2.0.0").unwrap();
    let folder = tempfile::tempdir().unwrap();
    // The bundle comes first in the archive, after one header.
    let size = release.manifest.bundle.size;
    std::fs::write(folder.path().join("b.bundle"), &data[8 + 512..8 + 512 + size]).unwrap();
    let git = |args: &[&str]| {
        let output = Command::new("git").args(args).current_dir(&folder).output().unwrap();
        assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap()
    };
    git(&["clone", "-q", "--bare", "b.bundle", "copy"]);
    git(&["-C", "copy", "fsck", "--strict", "--full"]);
    assert_eq!(git(&["-C", "copy", "rev-parse", "v2.0.0"]).trim(), hex(&release.commit));
    let names = git(&["-C", "copy", "ls-tree", "-r", "--name-only", "-z", "v2.0.0"]);
    assert_eq!(names.split_terminator('\0').count(), files.len());
}

#[test]
fn a_bank_that_breaks_the_rules_is_not_released() {
    let good = verify(&read("rich-1.0.0.bank")).unwrap().files;
    let source = good.keys().find(|path| path.ends_with("/source.md")).unwrap().clone();
    let original = good
        .keys()
        .find(|path| {
            path.starts_with(source.trim_end_matches("source.md"))
                && !path.ends_with(".md")
                && path.matches('/').count() == 2
        })
        .unwrap()
        .clone();
    let with = |path: &str, text: Option<&str>| {
        let mut files = good.clone();
        match text {
            Some(text) => files.insert(path.to_string(), Rc::new(text.as_bytes().to_vec())),
            None => files.remove(path),
        };
        error(next(&files, "2.0.0"))
    };
    assert!(with("bank.yaml", None).contains("no bank.yaml"));
    assert!(with("index.md", None).contains("no index.md"));
    assert!(with(&source, None).contains("missing"));
    assert!(with(&original, Some("changed")).contains("has changed"), "{original}");
    assert!(with("notes.md", Some("no front matter")).contains("notes.md"));
    assert!(with("notes.md", Some("---\ntype: ''\n---\n")).contains("notes.md"));
    assert!(with("notes.md", Some("---\ntype: Note\n")).contains("does not end"));
    assert!(with("knowledge/a.md", Some("---\ntype: Note\n---\n")).contains("okb_kind"));
    assert!(with("a/index.md", Some("* no link\n")).contains("not a link"));
    assert!(with("log.md", Some("## May 22\n")).contains("not a date"));
    assert!(with("a/.git/config", Some("")).contains("file name"));
    assert!(with("a\\b", Some("")).contains("file name"));
    for version in ["", "1..0", "1 0", "a/b", "1.lock"] {
        assert!(error(next(&good, version)).contains("not a version"), "{version}");
    }
}
