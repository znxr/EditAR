use std::path::Path;

#[cfg(unix)]
const SHARED_ROOTS: [&str; 8] = [
    "/tmp",
    "/var/tmp",
    "/dev/shm",
    "/run/media",
    "/media",
    "/private/tmp",
    "/private/var/tmp",
    "/Volumes",
];

#[cfg(unix)]
pub fn trusted(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;

    let Ok(path) = path.canonicalize() else {
        return false;
    };
    let temp = std::env::temp_dir().canonicalize().ok();
    if SHARED_ROOTS.iter().any(|root| path.starts_with(root))
        || temp.as_deref().is_some_and(|temp| path.starts_with(temp))
    {
        return false;
    }
    let uid = unsafe { libc::getuid() };
    let mut dir = Some(path.as_path());
    while let Some(current) = dir {
        let Ok(meta) = std::fs::metadata(current) else {
            return false;
        };
        let owner = meta.uid();
        let mode = meta.mode();
        if owner != uid && owner != 0 {
            return false;
        }
        if mode & 0o002 != 0 {
            return false;
        }
        if mode & 0o020 != 0 && owner != 0 {
            return false;
        }
        dir = current.parent();
    }
    true
}

#[cfg(not(unix))]
pub fn trusted(_path: &Path) -> bool {
    true
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn shared_and_temporary_folders_are_not_trusted() {
        let dir = std::env::temp_dir().join(format!("editar-trust-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("EditAR.AppImage");
        std::fs::write(&file, "x").unwrap();
        assert!(!trusted(&file));
        assert!(!trusted(Path::new("/tmp")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_private_folder_in_the_home_is_trusted() {
        let Some(home) = std::env::var_os("HOME") else {
            return;
        };
        let dir = Path::new(&home).join(format!(".editar-trust-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("EditAR.AppImage");
        std::fs::write(&file, "x").unwrap();
        let home_ok = trusted(Path::new(&home));
        assert_eq!(trusted(&file), home_ok);
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(!trusted(&file));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
