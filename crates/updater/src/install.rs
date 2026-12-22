use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

const DIR_PREFIX: &str = ".editar-update-";
const READY: &str = "ready";
pub const READY_FLAG: &str = "--update-ready";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Install {
    AppImage(PathBuf),
    MacApp(PathBuf),
    WindowsSetup(PathBuf),
    Manual,
}

impl Install {
    pub fn can_update(&self) -> bool {
        !matches!(self, Install::Manual)
    }

    fn base(&self) -> Option<PathBuf> {
        match self {
            Install::AppImage(path) | Install::MacApp(path) => path.parent().map(Path::to_path_buf),
            Install::WindowsSetup(_) => Some(std::env::temp_dir()),
            Install::Manual => None,
        }
    }
}

static IMAGE: OnceLock<Option<PathBuf>> = OnceLock::new();
const RUNTIME: [&str; 4] = ["APPDIR", "APPIMAGE", "ARGV0", "OWD"];

pub fn adopt() {
    let _ = IMAGE.set(find_appimage());
    for key in RUNTIME {
        unsafe { std::env::remove_var(key) };
    }
}

pub fn appimage() -> Option<PathBuf> {
    IMAGE.get().cloned().unwrap_or_else(find_appimage)
}

fn find_appimage() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os("APPIMAGE")?);
    let mount = PathBuf::from(std::env::var_os("APPDIR")?);
    let exe = std::env::current_exe().ok()?;
    let inside = exe
        .canonicalize()
        .unwrap_or(exe)
        .starts_with(mount.canonicalize().unwrap_or(mount));
    (inside && path.is_file()).then_some(path)
}

pub fn detect() -> Install {
    if let Some(path) = appimage() {
        return Install::AppImage(path);
    }
    let Some(exe) = std::env::current_exe()
        .ok()
        .map(|exe| exe.canonicalize().unwrap_or(exe))
    else {
        return Install::Manual;
    };
    if cfg!(target_os = "macos")
        && let Some(bundle) = exe
            .ancestors()
            .find(|path| path.extension().is_some_and(|ext| ext == "app"))
        && !bundle.to_string_lossy().contains("AppTranslocation")
    {
        return Install::MacApp(bundle.to_path_buf());
    }
    if cfg!(windows)
        && let Some(dir) = exe.parent()
        && dir.join("unins000.exe").is_file()
    {
        return Install::WindowsSetup(dir.to_path_buf());
    }
    Install::Manual
}

pub struct Prepared {
    pub dir: PathBuf,
    pub payload: PathBuf,
    install: Install,
    lock_path: PathBuf,
    _lock: File,
}

pub fn prepare(install: &Install) -> Result<Prepared, String> {
    let base = install
        .base()
        .ok_or("This copy of EditAR is updated by downloading it again.")?;
    if let Install::AppImage(target) | Install::MacApp(target) = install
        && !crate::trust::trusted(target)
    {
        return Err(String::from(
            "EditAR is in a folder that other users can change. Move it to your own Applications folder, then update.",
        ));
    }
    let lock_path = base.join(".editar-update.lock");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let lock = options.open(&lock_path).map_err(|error| {
        format!(
            "EditAR can't write to {}, so it can't update itself there: {error}",
            base.display()
        )
    })?;
    lock.try_lock()
        .map_err(|_| String::from("Another update is already running."))?;
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    let dir = base.join(format!("{DIR_PREFIX}{}-{stamp}", std::process::id()));
    std::fs::create_dir(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let payload = dir.join(match install {
        Install::WindowsSetup(_) => "EditAR-setup.exe",
        _ => "payload",
    });
    Ok(Prepared {
        dir,
        payload,
        install: install.clone(),
        lock_path,
        _lock: lock,
    })
}

fn starts_with(path: &Path, magic: &[u8]) -> bool {
    use std::io::Read;
    let mut head = vec![0; magic.len()];
    File::open(path)
        .and_then(|mut file| file.read_exact(&mut head))
        .is_ok()
        && head == magic
}

fn remove(path: &Path) -> std::io::Result<()> {
    if path.is_dir() && !path.is_symlink() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

fn swap(target: &Path, fresh: &Path, previous: &Path) -> Result<(), String> {
    std::fs::rename(target, previous).map_err(|error| format!("{}: {error}", target.display()))?;
    if let Err(error) = std::fs::rename(fresh, target) {
        let _ = std::fs::rename(previous, target);
        return Err(format!("{}: {error}", target.display()));
    }
    Ok(())
}

pub struct Staged {
    target: PathBuf,
    previous: PathBuf,
    launch: PathBuf,
    prepared: Prepared,
}

impl Prepared {
    pub fn stage(self) -> Result<Staged, String> {
        match self.install.clone() {
            Install::AppImage(target) => self.stage_appimage(target),
            Install::MacApp(target) => self.stage_mac(target),
            Install::WindowsSetup(_) | Install::Manual => {
                Err(String::from("This install is not updated in place."))
            }
        }
    }

    fn stage_appimage(self, target: PathBuf) -> Result<Staged, String> {
        if !starts_with(&self.payload, b"\x7fELF") {
            return Err(String::from("The download is not an AppImage."));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&self.payload, std::fs::Permissions::from_mode(0o755))
                .map_err(|error| format!("{}: {error}", self.payload.display()))?;
        }
        let previous = self.dir.join("previous.AppImage");
        swap(&target, &self.payload, &previous)?;
        Ok(Staged {
            launch: target.clone(),
            target,
            previous,
            prepared: self,
        })
    }

    fn stage_mac(self, target: PathBuf) -> Result<Staged, String> {
        let unpacked = self.dir.join("new");
        std::fs::create_dir(&unpacked).map_err(|error| error.to_string())?;
        let status = Command::new("/usr/bin/tar")
            .arg("-xzf")
            .arg(&self.payload)
            .arg("-C")
            .arg(&unpacked)
            .status()
            .map_err(|error| error.to_string())?;
        let app = unpacked.join("EditAR.app");
        if !status.success() || !app.join("Contents/MacOS/editar").is_file() {
            return Err(String::from("The download does not contain EditAR.app."));
        }
        let _ = Command::new("/usr/bin/xattr")
            .args(["-dr", "com.apple.quarantine"])
            .arg(&app)
            .status();
        let previous = self.dir.join("previous.app");
        swap(&target, &app, &previous)?;
        Ok(Staged {
            launch: target.join("Contents/MacOS/editar"),
            target,
            previous,
            prepared: self,
        })
    }

    pub fn run_setup(self) -> Result<(), String> {
        if !starts_with(&self.payload, b"MZ") {
            return Err(String::from("The download is not a Windows installer."));
        }
        Command::new(&self.payload)
            .args([
                "/VERYSILENT",
                "/SUPPRESSMSGBOXES",
                "/NORESTART",
                "/CLOSEAPPLICATIONS",
                "/RELAUNCH=1",
            ])
            .spawn()
            .map(drop)
            .map_err(|error| format!("The installer did not start: {error}"))
    }

    pub fn discard(self) {
        let _ = std::fs::remove_dir_all(&self.dir);
        let _ = std::fs::remove_file(&self.lock_path);
    }
}

impl Staged {
    fn start(&self) -> Result<Child, String> {
        let mut command = Command::new(&self.launch);
        command
            .arg("--foreground")
            .arg(READY_FLAG)
            .arg(self.prepared.dir.join(READY));
        for key in RUNTIME {
            command.env_remove(key);
        }
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        command
            .spawn()
            .map_err(|error| format!("The new version did not start: {error}"))
    }

    fn rollback(&self) -> Result<(), String> {
        remove(&self.target).map_err(|error| format!("{}: {error}", self.target.display()))?;
        std::fs::rename(&self.previous, &self.target)
            .map_err(|error| format!("{}: {error}", self.target.display()))
    }

    pub fn launch(self, timeout: Duration) -> Result<(), String> {
        let ready = self.prepared.dir.join(READY);
        let outcome = self.start().and_then(|mut child| {
            let deadline = Instant::now() + timeout;
            loop {
                if ready.is_file() {
                    return Ok(());
                }
                if let Ok(Some(status)) = child.try_wait() {
                    return Err(format!(
                        "The new version closed before its window opened ({status})."
                    ));
                }
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(String::from(
                        "The new version did not open its window in time.",
                    ));
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        });
        match outcome {
            Ok(()) => {
                let _ = remove(&self.previous);
                self.prepared.discard();
                Ok(())
            }
            Err(error) => match self.rollback() {
                Ok(()) => {
                    self.prepared.discard();
                    Err(format!("{error} The previous version was put back."))
                }
                Err(restore) => Err(format!(
                    "{error} Putting the previous version back failed too ({restore}); it is kept at {}.",
                    self.previous.display()
                )),
            },
        }
    }
}

pub fn ready_marker(args: impl IntoIterator<Item = String>) -> Option<PathBuf> {
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == READY_FLAG {
            return args.next().map(PathBuf::from);
        }
    }
    None
}

pub fn mark_ready(marker: &Path) {
    let expected = marker.file_name().is_some_and(|name| name == READY)
        && marker
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|name| name.to_string_lossy().starts_with(DIR_PREFIX));
    if expected {
        let _ = File::create(marker);
    }
}

pub fn clean_stale(install: &Install) {
    let Some(base) = install.base() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(&base) else {
        return;
    };
    let hour = Duration::from_secs(3600);
    for entry in entries.flatten() {
        let stale = entry.file_name().to_string_lossy().starts_with(DIR_PREFIX)
            && entry.file_type().is_ok_and(|kind| kind.is_dir())
            && entry
                .metadata()
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|time| time.elapsed().ok())
                .is_some_and(|age| age > hour);
        if stale {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/updater-tests")
            .join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn script(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, body).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn staged(base: &Path, payload_body: &str) -> Staged {
        let target = base.join("EditAR.AppImage");
        script(&target, "#!/bin/sh\necho old\n");
        let install = Install::AppImage(target.clone());
        let prepared = prepare(&install).unwrap();
        script(&prepared.payload, payload_body);
        let previous = prepared.dir.join("previous.AppImage");
        swap(&target, &prepared.payload, &previous).unwrap();
        Staged {
            launch: target.clone(),
            target,
            previous,
            prepared,
        }
    }

    fn leftovers(base: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(base)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .filter(|name| name.starts_with(".editar-update"))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_version_that_opens_its_window_replaces_the_old_one() {
        let base = scratch("ok");
        let staged = staged(
            &base,
            "#!/bin/sh\n[ \"$2\" = --update-ready ] && : > \"$3\"\nsleep 5\n",
        );
        staged.launch(Duration::from_secs(10)).unwrap();
        assert!(
            std::fs::read_to_string(base.join("EditAR.AppImage"))
                .unwrap()
                .contains("update-ready")
        );
        assert!(leftovers(&base).is_empty());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_version_that_dies_is_rolled_back() {
        let base = scratch("dies");
        let staged = staged(&base, "#!/bin/sh\nexit 3\n");
        let error = staged.launch(Duration::from_secs(10)).unwrap_err();
        assert!(error.contains("put back"), "{error}");
        assert_eq!(
            std::fs::read_to_string(base.join("EditAR.AppImage")).unwrap(),
            "#!/bin/sh\necho old\n"
        );
        assert!(leftovers(&base).is_empty());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_version_that_hangs_is_rolled_back() {
        let base = scratch("hangs");
        let staged = staged(&base, "#!/bin/sh\nsleep 30\n");
        assert!(staged.launch(Duration::from_millis(800)).is_err());
        assert_eq!(
            std::fs::read_to_string(base.join("EditAR.AppImage")).unwrap(),
            "#!/bin/sh\necho old\n"
        );
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_payload_that_is_not_an_appimage_never_replaces_anything() {
        let base = scratch("garbage");
        let target = base.join("EditAR.AppImage");
        script(&target, "#!/bin/sh\necho old\n");
        let prepared = prepare(&Install::AppImage(target.clone())).unwrap();
        std::fs::write(&prepared.payload, "<html>").unwrap();
        assert!(prepared.stage().is_err());
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "#!/bin/sh\necho old\n"
        );
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn only_one_update_runs_at_a_time() {
        let base = scratch("lock");
        let target = base.join("EditAR.AppImage");
        script(&target, "#!/bin/sh\n");
        let install = Install::AppImage(target);
        let first = prepare(&install).unwrap();
        assert!(prepare(&install).is_err());
        first.discard();
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn the_ready_marker_is_only_written_inside_an_update_folder() {
        let base = scratch("marker");
        let stray = base.join("ready");
        mark_ready(&stray);
        assert!(!stray.exists());
        let folder = base.join(format!("{DIR_PREFIX}1-2"));
        std::fs::create_dir(&folder).unwrap();
        mark_ready(&folder.join("ready"));
        assert!(folder.join("ready").exists());
        mark_ready(&folder.join("other"));
        assert!(!folder.join("other").exists());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn the_ready_flag_is_read_from_arguments() {
        let args = ["editar", "--update-ready", "/x/ready"].map(String::from);
        assert_eq!(ready_marker(args), Some(PathBuf::from("/x/ready")));
        assert_eq!(ready_marker(["editar".to_string()]), None);
    }
}
