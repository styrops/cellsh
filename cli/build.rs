//! With `CELLSH_ROOT` the programs of a signed bank become part of cellsh, so
//! that it is one file. Without it they are in the folder next to it.

fn main() {
    println!("cargo:rustc-check-cfg=cfg(with_root)");
    println!("cargo:rerun-if-env-changed=CELLSH_ROOT");
    if let Ok(path) = std::env::var("CELLSH_ROOT") {
        println!("cargo:rerun-if-changed={path}");
        println!("cargo:rustc-cfg=with_root");
    }
}
