use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

use sha2::{Digest, Sha256};
use updater::manifest::{self, Artifact, Manifest};

const USAGE: &str = "\
usage:
  editar-release keygen
  editar-release pubkey --key FILE
  editar-release sign --version V --key FILE --base-url URL [--protocol N] [--pub-date D]
                    --artifact KIND=PATH[=URL] ... [--out FILE]
  editar-release verify --pubkey HEX FILE";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest = args.get(1..).unwrap_or(&[]);
    let result = match args.first().map(String::as_str) {
        Some("keygen") => keygen(),
        Some("pubkey") => pubkey(rest),
        Some("sign") => sign(rest),
        Some("verify") => verify(rest),
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

struct Flags {
    values: BTreeMap<String, String>,
    artifacts: Vec<String>,
    positional: Vec<String>,
}

fn parse(args: &[String]) -> Result<Flags, String> {
    let mut flags = Flags {
        values: BTreeMap::new(),
        artifacts: Vec::new(),
        positional: Vec::new(),
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let Some(key) = arg.strip_prefix("--") else {
            flags.positional.push(arg.clone());
            continue;
        };
        let value = args
            .next()
            .ok_or_else(|| format!("--{key} needs a value"))?
            .clone();
        if key == "artifact" {
            flags.artifacts.push(value);
        } else {
            flags.values.insert(key.to_string(), value);
        }
    }
    Ok(flags)
}

impl Flags {
    fn get(&self, key: &str) -> Result<&str, String> {
        self.values
            .get(key)
            .map(String::as_str)
            .ok_or_else(|| format!("missing --{key}"))
    }
}

fn read_seed(path: &str) -> Result<[u8; 32], String> {
    let text = std::fs::read_to_string(path).map_err(|error| format!("{path}: {error}"))?;
    text.split_whitespace()
        .find_map(|token| manifest::decode_key(token).ok())
        .ok_or_else(|| format!("{path} holds no 64-character hex key"))
}

fn keygen() -> Result<(), String> {
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|error| error.to_string())?;
    println!("private {}", hex::encode(seed));
    println!("public  {}", manifest::public_key(&seed));
    Ok(())
}

fn pubkey(args: &[String]) -> Result<(), String> {
    let flags = parse(args)?;
    println!("{}", manifest::public_key(&read_seed(flags.get("key")?)?));
    Ok(())
}

fn digest(path: &Path) -> Result<(String, u64), String> {
    let mut file =
        std::fs::File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    let mut size = 0u64;
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if read == 0 {
            break;
        }
        size += read as u64;
        hasher.update(&buffer[..read]);
    }
    Ok((hex::encode(hasher.finalize()), size))
}

fn now() -> String {
    std::process::Command::new("date")
        .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .unwrap_or_default()
}

fn sign(args: &[String]) -> Result<(), String> {
    let flags = parse(args)?;
    let base = flags.get("base-url")?.trim_end_matches('/').to_string();
    if flags.artifacts.is_empty() {
        return Err(String::from(
            "at least one --artifact KIND=PATH is required",
        ));
    }
    let mut artifacts = BTreeMap::new();
    for spec in &flags.artifacts {
        let mut parts = spec.splitn(3, '=');
        let (Some(kind), Some(path)) = (parts.next(), parts.next()) else {
            return Err(format!("--artifact expects KIND=PATH[=URL], got {spec}"));
        };
        let path = Path::new(path);
        let url = match parts.next() {
            Some(url) => url.to_string(),
            None => format!(
                "{base}/{}",
                path.file_name()
                    .ok_or_else(|| format!("{} has no file name", path.display()))?
                    .to_string_lossy()
            ),
        };
        let (sha256, size) = digest(path)?;
        artifacts.insert(kind.to_string(), Artifact { url, sha256, size });
    }
    let mut manifest = Manifest {
        version: flags.get("version")?.to_string(),
        protocol: flags
            .values
            .get("protocol")
            .map(|value| value.parse().map_err(|_| "--protocol must be a number"))
            .transpose()?
            .unwrap_or(manifest::PROTOCOL),
        pub_date: flags.values.get("pub-date").cloned().unwrap_or_else(now),
        artifacts,
        signature: String::new(),
    };
    manifest.sign(&read_seed(flags.get("key")?)?)?;
    let out = flags
        .values
        .get("out")
        .map(String::as_str)
        .unwrap_or("editar.json");
    let json = serde_json::to_string_pretty(&manifest).map_err(|error| error.to_string())?;
    std::fs::write(out, json + "\n").map_err(|error| format!("{out}: {error}"))?;
    println!("wrote {out}, version {}", manifest.version);
    for (kind, artifact) in &manifest.artifacts {
        println!("  {kind}: {} ({} bytes)", artifact.url, artifact.size);
    }
    Ok(())
}

fn verify(args: &[String]) -> Result<(), String> {
    let flags = parse(args)?;
    let path = flags
        .positional
        .last()
        .ok_or("verify needs a manifest path")?;
    let text = std::fs::read_to_string(path).map_err(|error| format!("{path}: {error}"))?;
    let manifest: Manifest =
        serde_json::from_str(&text).map_err(|error| format!("{path}: {error}"))?;
    manifest.verify(flags.get("pubkey")?)?;
    println!(
        "OK: {path} version {} protocol {}",
        manifest.version, manifest.protocol
    );
    for kind in manifest.artifacts.keys() {
        println!("  {kind}");
    }
    Ok(())
}
