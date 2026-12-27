//! Moving files and folders to another place.

use cellsh_shell::files::{BUSY, Files, Found, IS_A_FOLDER, NOT_A_FOLDER, NOT_EMPTY, NOT_FOUND, READ_ONLY};

fn text(files: &Files, path: &str) -> Option<Vec<u8>> {
    match files.find(path)? {
        Found::File(content) => Some(content.bytes.borrow().clone()),
        Found::Folder => None,
    }
}

fn some() -> Files {
    let files = Files::default();
    files.put("/a/one", b"1".to_vec()).unwrap();
    files.put("/b/two", b"2".to_vec()).unwrap();
    files.make_folders("/empty").unwrap();
    files
}

#[test]
fn a_file_replaces_another() {
    let files = some();
    files.rename("/a/one", "/b/two").unwrap();
    assert_eq!((text(&files, "/a/one"), text(&files, "/b/two")), (None, Some(b"1".to_vec())));
    files.rename("/b/two", "/b/two").unwrap();
    assert_eq!(text(&files, "/b/two"), Some(b"1".to_vec()));
}

#[test]
fn a_folder_takes_its_files_along() {
    let files = some();
    files.rename("/a", "/empty").unwrap();
    assert_eq!(text(&files, "/empty/one"), Some(b"1".to_vec()));
    assert!(files.find("/a").is_none());
}

#[test]
fn nothing_is_lost_when_it_cannot_be_moved() {
    let files = some();
    files.set_writable("/fixed", false).unwrap();
    files.put("/fixed/three", b"3".to_vec()).unwrap();
    for (from, to, reason) in [
        ("/none", "/b/x", NOT_FOUND),
        ("/a/one", "/none/x", NOT_FOUND),
        ("/a/one", "/b", IS_A_FOLDER),
        ("/a", "/b/two", NOT_A_FOLDER),
        ("/a", "/b", NOT_EMPTY),
        ("/a", "/a/inside", BUSY),
        ("/", "/x", BUSY),
        ("/fixed", "/x", BUSY),
        ("/fixed/three", "/x", READ_ONLY),
        ("/a/one", "/fixed/three", READ_ONLY),
    ] {
        assert_eq!(files.rename(from, to), Err(reason), "{from} to {to}");
    }
    assert_eq!(text(&files, "/a/one"), Some(b"1".to_vec()));
    assert_eq!(text(&files, "/b/two"), Some(b"2".to_vec()));
    assert_eq!(text(&files, "/fixed/three"), Some(b"3".to_vec()));
}
