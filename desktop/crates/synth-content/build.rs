//! Embeds `content/help/` (at the repository root, shared with the JS app) in the binary, so the
//! desktop app is self-contained (plan R6). Writes `embedded.rs` with one `include_str!` per file.

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let help = manifest.join("../../../content/help");
    println!("cargo:rerun-if-changed={}", help.display());
    let mut files = Vec::new();
    for dir in ["sections", "controls"] {
        let full = help.join(dir);
        println!("cargo:rerun-if-changed={}", full.display());
        let Ok(entries) = fs::read_dir(&full) else { continue };
        let mut names: Vec<String> =
            entries.filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        for name in
            names.into_iter().filter(|n| std::path::Path::new(n).extension().is_some_and(|e| e == "md"))
        {
            let path = full.join(&name);
            println!("cargo:rerun-if-changed={}", path.display());
            files.push((format!("{dir}/{name}"), path));
        }
    }
    let mut out = String::from("pub(crate) static FILES: &[(&str, &str)] = &[\n");
    for (rel, path) in &files {
        writeln!(out, "    ({rel:?}, include_str!({:?})),", path.display().to_string()).unwrap();
    }
    out.push_str("];\n");
    let glossary = help.join("glossary.yml");
    println!("cargo:rerun-if-changed={}", glossary.display());
    if glossary.is_file() {
        writeln!(
            out,
            "pub(crate) static GLOSSARY: Option<&str> = Some(include_str!({:?}));",
            glossary.display().to_string()
        )
        .unwrap();
    } else {
        out.push_str("pub(crate) static GLOSSARY: Option<&str> = None;\n");
    }
    let dest = PathBuf::from(env::var("OUT_DIR").expect("set by cargo")).join("embedded.rs");
    fs::write(dest, out).expect("write embedded.rs");
}
