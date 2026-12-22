use std::{env, fs, path::Path};

use embed_resource::CompilationResult;

const ICON: &str = "../../assets/windows/editar.ico";
const MANIFEST: &str = "../../assets/windows/editar.manifest";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={ICON}");
    println!("cargo:rerun-if-changed={MANIFEST}");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if let Err(message) = embed_windows_resources() {
        println!("cargo:warning=skipping Windows resources: {message}");
    }
}

fn embed_windows_resources() -> Result<(), String> {
    let out_dir = env::var("OUT_DIR").map_err(|error| error.to_string())?;
    let mut script = format!("1 ICON \"{}\"\n", resource_path(ICON)?);
    if !cfg!(windows) {
        script.push_str(&format!("1 24 \"{}\"\n", resource_path(MANIFEST)?));
    }
    let rc_file = Path::new(&out_dir).join("editar.rc");
    fs::write(&rc_file, script).map_err(|error| error.to_string())?;
    match embed_resource::compile(&rc_file, embed_resource::NONE) {
        CompilationResult::Ok | CompilationResult::NotWindows => Ok(()),
        other => Err(other.to_string()),
    }
}

fn resource_path(relative: &str) -> Result<String, String> {
    let path = fs::canonicalize(relative).map_err(|error| format!("{relative}: {error}"))?;
    let path = path.to_string_lossy();
    let path = path.strip_prefix(r"\\?\").unwrap_or(&path);
    Ok(path.replace('\\', "/"))
}
