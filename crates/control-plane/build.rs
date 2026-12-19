//! With the `console` feature, lists the built console for `src/console.rs` to embed in
//! the binary (ADR-0037). Without it, nothing to do.

use std::path::{Path, PathBuf};
use std::{env, fs};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=LGW_CONSOLE_DIST");
    if env::var_os("CARGO_FEATURE_CONSOLE").is_none() {
        return;
    }
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let wanted = env::var_os("LGW_CONSOLE_DIST")
        .map_or_else(|| manifest.join("../../console/dist"), PathBuf::from);
    let dist = wanted.canonicalize().unwrap_or_else(|_| {
        panic!(
            "the `console` feature embeds the built console: run `npm run build` in console/ \
             first (no directory at {})",
            wanted.display()
        )
    });
    // A directory: cargo looks at every file under it.
    println!("cargo:rerun-if-changed={}", dist.display());
    let mut files = Vec::new();
    walk(&dist, &dist, &mut files);
    files.sort();
    assert!(
        files.iter().any(|(name, _)| name == "index.html"),
        "no index.html in {}: is it a build of the console?",
        dist.display()
    );
    let mut table = String::from("static EMBEDDED: &[(&str, &[u8])] = &[\n");
    for (name, path) in &files {
        table.push_str(&format!("    ({name:?}, include_bytes!({path:?})),\n"));
    }
    table.push_str("];\n");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("set by cargo"));
    fs::write(out.join("console_assets.rs"), table).expect("write the list of console files");
}

/// Every file under `dir`, as (path from `root` with `/`, absolute path).
fn walk(root: &Path, dir: &Path, files: &mut Vec<(String, String)>) {
    for entry in fs::read_dir(dir).expect("read the console build") {
        let path = entry.expect("read the console build").path();
        if path.is_dir() {
            walk(root, &path, files);
            continue;
        }
        let name = path
            .strip_prefix(root)
            .expect("under the root")
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        let abs = path.to_str().expect("a UTF-8 path").to_string();
        files.push((name, abs));
    }
}
