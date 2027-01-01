use std::env;
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};

#[path = "src/list.rs"]
mod list;
#[path = "src/sha.rs"]
mod sha;

fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=app.ico");
    embed_resource::compile("app.rc", embed_resource::NONE)
        .manifest_required()
        .expect("resource compiler");
    // Static imports resolve from System32 only, never from the folder we are started in.
    println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");

    println!("cargo:rerun-if-env-changed=HUSHWISP_PAYLOAD");
    let files = match env::var_os("HUSHWISP_PAYLOAD") {
        Some(folder) if !folder.is_empty() => payload(Path::new(&folder)),
        _ => String::new(),
    };
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let code = format!("&[{files}]");
    fs::write(out.join("payload.in"), code).expect("write payload.in");
}

/// One tuple of name, content and hash per file. The folder must hold exactly the closed list.
fn payload(folder: &Path) -> String {
    let folder = folder.canonicalize().expect("HUSHWISP_PAYLOAD");
    println!("cargo:rerun-if-changed={}", folder.display());
    let mut found: Vec<String> = fs::read_dir(&folder)
        .expect("HUSHWISP_PAYLOAD")
        .map(|entry| entry.expect("HUSHWISP_PAYLOAD").file_name())
        .map(|name| name.into_string().expect("a plain file name"))
        .collect();
    found.sort();
    let mut wanted = list::FILES.map(str::to_owned);
    wanted.sort();
    assert!(
        found == wanted,
        "the payload must be exactly {wanted:?}, but the folder holds {found:?}"
    );
    let mut out = String::new();
    for name in list::FILES {
        let path = folder.join(name);
        println!("cargo:rerun-if-changed={}", path.display());
        let bytes = fs::read(&path).expect(name);
        let hash = sha::sha256(&bytes).expect("SHA-256");
        write!(out, "({name:?}, include_bytes!({path:?}), {hash:?}),").expect("format");
    }
    out
}
