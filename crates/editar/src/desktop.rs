use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::Command;

use updater::{install::appimage, trust::trusted};

use crate::{os::on_path, settings};

const FILE: &str = "dev.editar.EditAR.desktop";
const ENTRY: &str = include_str!("../../../assets/linux/dev.editar.EditAR.desktop");
const TYPES: &str = include_str!("../../../assets/linux/editar-mime.xml");
const ICON: &[u8] = include_bytes!("../../../assets/linux/hicolor/256x256/apps/editar.png");
const MARK: &str = "X-EditAR-AppImage=true";
const LEFT_ALONE: [&str; 4] = ["text/html", "image/svg+xml", "text/csv", "inode/directory"];

pub fn is_available() -> bool {
    cfg!(target_os = "linux") && !ui::DEV && on_path("xdg-mime").is_some()
}

fn types() -> impl Iterator<Item = &'static str> {
    ENTRY
        .lines()
        .find_map(|line| line.strip_prefix("MimeType="))
        .unwrap_or_default()
        .split(';')
        .filter(|kind| !kind.is_empty())
}

fn quoted(path: &Path) -> String {
    path.to_string_lossy()
        .chars()
        .fold(String::new(), |mut out, one| {
            match one {
                '"' | '`' | '$' | '\\' => out.extend(['\\', one]),
                '%' => out.push_str("%%"),
                _ => out.push(one),
            }
            out
        })
}

fn entry(program: Option<PathBuf>, mark: bool) -> String {
    let text = program.map_or(ENTRY.into(), |program| {
        ENTRY.replace("Exec=editar", &format!("Exec=\"{}\"", quoted(&program)))
    });
    if mark {
        text.replacen(
            "[Desktop Entry]\n",
            &format!("[Desktop Entry]\n{MARK}\n"),
            1,
        )
    } else {
        text
    }
}

pub fn keep_entry(appimage: &Path) {
    let place = settings::data_dir()
        .with_file_name("applications")
        .join(FILE);
    let current = std::fs::read_to_string(&place).ok();
    let ours = current
        .as_ref()
        .is_none_or(|text| text.contains(MARK) || on_path("editar").is_none());
    if ours
        && trusted(appimage)
        && current.as_deref() != Some(&entry(Some(appimage.into()), true))
        && let Err(error) = register(false)
    {
        eprintln!("editar: it could not be added to the applications menu: {error}");
    }
}

#[cfg(unix)]
fn link_places() -> Vec<PathBuf> {
    let own = crate::os::home().join(".local/bin/editar");
    if cfg!(target_os = "macos") {
        vec!["/usr/local/bin/editar".into(), own]
    } else {
        vec![own]
    }
}

#[cfg(unix)]
pub fn link() -> Result<PathBuf, String> {
    let program = std::env::current_exe()
        .and_then(|program| crate::os::real(&program))
        .map_err(|error| error.to_string())?;
    let source = appimage().unwrap_or(program);
    if !trusted(&source) || source.to_string_lossy().contains("AppTranslocation") {
        return Err("Move EditAR to your applications folder first".into());
    }
    let mut last = String::new();
    for place in link_places() {
        if place.symlink_metadata().is_ok() && std::fs::read_link(&place).is_err() {
            return Err(format!(
                "{} already exists and is not a link",
                place.display()
            ));
        }
        let made = std::fs::create_dir_all(place.parent().unwrap_or(&place)).and_then(|_| {
            let fresh = place.with_extension("new");
            let _ = std::fs::remove_file(&fresh);
            std::os::unix::fs::symlink(&source, &fresh)
                .and_then(|_| std::fs::rename(&fresh, &place))
        });
        match made {
            Ok(()) => return Ok(place),
            #[cfg(target_os = "macos")]
            Err(_) if place.starts_with("/usr/local") => {
                let steps = "do shell script \"mkdir -p /usr/local/bin && ln -sfn \" & quoted form of (item 1 of argv) & \" /usr/local/bin/editar\" with administrator privileges";
                let asked = Command::new("/usr/bin/osascript")
                    .args(["-e", "on run argv", "-e", steps, "-e", "end run"])
                    .arg(&source)
                    .status();
                return if asked.is_ok_and(|status| status.success()) {
                    Ok(place)
                } else {
                    Err("macOS did not allow it".into())
                };
            }
            Err(error) => last = format!("{}: {error}", place.display()),
        }
    }
    Err(last)
}

pub fn register(default: bool) -> Result<(), String> {
    let share = settings::data_dir()
        .parent()
        .map(Path::to_path_buf)
        .ok_or("There is no data folder")?;
    let put = |place: PathBuf, content: &[u8]| {
        std::fs::create_dir_all(place.parent().unwrap_or(&share))
            .and_then(|_| std::fs::write(&place, content))
            .map_err(|error| format!("{}: {error}", place.display()))
    };
    let image = appimage();
    let mark = image.is_some();
    let program = image.or_else(|| {
        std::env::current_exe()
            .ok()
            .filter(|_| on_path("editar").is_none())
    });
    put(
        share.join("applications").join(FILE),
        entry(program, mark).as_bytes(),
    )?;
    put(
        share.join("mime/packages/editar-mime.xml"),
        TYPES.as_bytes(),
    )?;
    let icon = share.join("icons/hicolor/256x256/apps/editar.png");
    if !icon.exists() {
        put(icon, ICON)?;
    }
    let run = |program: &str, folder: &str| {
        drop(crate::os::command(program).arg(share.join(folder)).output())
    };
    run("update-mime-database", "mime");
    run("update-desktop-database", "applications");
    if !default {
        return Ok(());
    }
    let output = crate::os::command("xdg-mime")
        .args(["default", FILE])
        .args(types().filter(|kind| !LEFT_ALONE.contains(kind)))
        .output()
        .map_err(|error| format!("xdg-mime: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_type_is_offered() {
        let offered: Vec<_> = types().collect();
        let own = TYPES.lines().filter_map(|line| {
            line.trim()
                .strip_prefix("<mime-type type=\"")?
                .split('"')
                .next()
        });
        own.for_each(|kind| assert!(offered.contains(&kind), "{kind}"));
        assert!(offered.len() > 80 && LEFT_ALONE.iter().all(|kind| offered.contains(kind)));
        let text = entry(Some("/opt/my apps/100%/editar".into()), true);
        assert!(
            text.contains("Exec=\"/opt/my apps/100%%/editar\" --new-window")
                && text.starts_with(&format!("[Desktop Entry]\n{MARK}\n"))
        );
    }
}
