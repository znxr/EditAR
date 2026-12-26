use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    process::Command,
};

#[cfg(unix)]
pub use std::os::unix::net::{UnixListener, UnixStream};
#[cfg(windows)]
pub use uds_windows::{UnixListener, UnixStream};

#[cfg(windows)]
const NO_WINDOW: u32 = 0x0800_0000;

pub fn home() -> PathBuf {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map_or_else(|| "/".into(), PathBuf::from)
}

pub fn real(path: &Path) -> std::io::Result<PathBuf> {
    let path = path.canonicalize()?;
    let plain = path
        .to_str()
        .filter(|_| cfg!(windows))
        .and_then(|text| text.strip_prefix(r"\\?\"))
        .filter(|text| !text.starts_with("UNC"));
    Ok(plain.map(PathBuf::from).unwrap_or(path))
}

pub fn slashed(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.into_owned()
    }
}

pub fn runnable(path: PathBuf) -> Option<PathBuf> {
    if cfg!(windows)
        && path.extension().is_none_or(|end| {
            !["exe", "cmd", "bat", "com"]
                .iter()
                .any(|known| end.eq_ignore_ascii_case(known))
        })
    {
        return ["exe", "cmd", "bat"].iter().find_map(|end| {
            let mut full = path.clone().into_os_string();
            full.push(format!(".{end}"));
            Some(PathBuf::from(full)).filter(|full| full.is_file())
        });
    }
    path.is_file().then_some(path)
}

pub fn on_path(program: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .find_map(|folder| runnable(folder.join(program)))
}

#[cfg(not(windows))]
pub fn command(program: impl AsRef<OsStr>) -> Command {
    Command::new(program)
}

#[cfg(windows)]
pub fn command(program: impl AsRef<OsStr>) -> Command {
    use std::os::windows::process::CommandExt;
    let program = program.as_ref();
    let path = Path::new(program);
    let found = if path.components().count() > 1 {
        runnable(path.into())
    } else {
        program.to_str().and_then(on_path)
    };
    let mut command = Command::new(found.as_deref().map_or(program, Path::as_os_str));
    command.creation_flags(NO_WINDOW);
    command
}

pub fn script(text: &str) -> Vec<&str> {
    if cfg!(windows) {
        vec!["powershell", "-NoProfile", "-Command", text]
    } else {
        vec!["sh", "-c", text]
    }
}

pub fn private(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if path.is_dir() { 0o700 } else { 0o600 };
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }
    #[cfg(windows)]
    let _ = path;
}

fn outcome(output: std::io::Result<std::process::Output>) -> Result<(), String> {
    match output {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => Err(String::from_utf8_lossy(&output.stderr).trim().to_string()),
        Err(error) => Err(error.to_string()),
    }
}

#[cfg(target_os = "linux")]
pub fn free_memory() -> Option<f32> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let of = |name: &str| -> Option<f32> {
        let line = text.lines().find_map(|line| line.strip_prefix(name))?;
        line.split_whitespace().next()?.parse().ok()
    };
    Some(of("MemAvailable:")? / of("MemTotal:")?)
}

#[cfg(target_os = "macos")]
pub fn free_memory() -> Option<f32> {
    let (mut level, mut size) = (0i32, std::mem::size_of::<i32>());
    let done = unsafe {
        libc::sysctlbyname(
            c"kern.memorystatus_level".as_ptr(),
            (&raw mut level).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (done == 0).then_some(level as f32 / 100.)
}

#[cfg(windows)]
pub fn free_memory() -> Option<f32> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut now: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    now.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    let done = unsafe { GlobalMemoryStatusEx(&mut now) };
    (done != 0).then_some(1. - now.dwMemoryLoad as f32 / 100.)
}

#[cfg(target_os = "macos")]
pub fn trash(path: &Path) -> Result<(), String> {
    let own = Path::new("/usr/bin/trash");
    if own.is_file() {
        return outcome(Command::new(own).arg(path).output());
    }
    let bin = home().join(".Trash");
    let name = path.file_name().ok_or("It has no name")?;
    let free = (1..)
        .map(|count| {
            if count == 1 {
                bin.join(name)
            } else {
                bin.join(format!("{} {count}", name.to_string_lossy()))
            }
        })
        .find(|place| place.symlink_metadata().is_err());
    std::fs::rename(path, free.unwrap_or(bin)).map_err(|error| error.to_string())
}

#[cfg(target_os = "linux")]
pub fn trash(path: &Path) -> Result<(), String> {
    outcome(Command::new("gio").args(["trash", "--"]).arg(path).output())
}

#[cfg(windows)]
pub fn trash(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHFILEOPSTRUCTW,
        SHFileOperationW,
    };
    let from: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .map(|unit| {
            if unit == '/' as u16 {
                '\\' as u16
            } else {
                unit
            }
        })
        .chain([0, 0])
        .collect();
    let mut work: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    work.wFunc = FO_DELETE;
    work.pFrom = from.as_ptr();
    work.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as u16;
    match unsafe { SHFileOperationW(&mut work) } {
        0 if work.fAnyOperationsAborted == 0 => Ok(()),
        code => outcome(Err(std::io::Error::from_raw_os_error(code))),
    }
}

pub fn browse(url: &str, cx: &gpui::App) {
    if is_web(url) {
        cx.open_url(url);
    }
}

fn is_web(url: &str) -> bool {
    let start = url.split(':').next().unwrap_or_default().to_lowercase();
    ["http", "https", "mailto"].contains(&start.as_str())
}

pub fn reveal(path: &Path) {
    let folder = if path.is_dir() {
        path
    } else {
        path.parent().unwrap_or(path)
    };
    let _ = if cfg!(target_os = "macos") {
        Command::new("open").arg("-R").arg(path).spawn()
    } else if cfg!(windows) {
        Command::new("explorer")
            .arg(if path.is_dir() {
                path.as_os_str().to_owned()
            } else {
                format!("/select,{}", path.display()).into()
            })
            .spawn()
    } else {
        Command::new("xdg-open").arg(folder).spawn()
    };
}

#[cfg(target_os = "linux")]
pub fn folder_of(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

#[cfg(target_os = "macos")]
pub fn folder_of(pid: u32) -> Option<PathBuf> {
    use std::{ffi::CStr, os::unix::ffi::OsStrExt};
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = size_of_val(&info) as libc::c_int;
    let kind = libc::PROC_PIDVNODEPATHINFO;
    let read = unsafe { libc::proc_pidinfo(pid as i32, kind, 0, (&raw mut info).cast(), size) };
    let text = unsafe { CStr::from_ptr(info.pvi_cdir.vip_path.as_ptr().cast()) };
    (read == size && !text.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(text.to_bytes())))
}

#[cfg(windows)]
pub fn folder_of(_: u32) -> Option<PathBuf> {
    None
}

#[cfg(windows)]
pub fn leave_setup() -> bool {
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetProcessMitigationPolicy, ProcessRedirectionTrustPolicy,
    };
    let mut flags = 0u32;
    let read = unsafe {
        let policy = (&raw mut flags).cast();
        GetProcessMitigationPolicy(
            GetCurrentProcess(),
            ProcessRedirectionTrustPolicy,
            policy,
            4,
        )
    };
    if read == 0 || flags & 1 == 0 {
        return false;
    }
    let mark = crate::settings::cache_dir().join("left-setup");
    let recent = std::fs::metadata(&mark)
        .and_then(|data| data.modified())
        .is_ok_and(|time| time.elapsed().is_ok_and(|age| age.as_secs() < 60));
    let _ = std::fs::create_dir_all(crate::settings::cache_dir());
    !recent
        && std::fs::write(&mark, "").is_ok()
        && std::env::current_exe()
            .is_ok_and(|own| Command::new("explorer").arg(own).spawn().is_ok())
}

#[cfg(windows)]
pub fn join_console() {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

#[cfg(not(target_os = "macos"))]
pub fn move_window(window: &gpui::Window) {
    window.start_window_move();
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
pub fn move_window(_: &gpui::Window) {
    use objc::{class, msg_send, runtime::Object, sel, sel_impl};
    unsafe {
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        let event: *mut Object = msg_send![app, currentEvent];
        let window: *mut Object = msg_send![event, window];
        let _: () = msg_send![window, performWindowDragWithEvent: event];
    }
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
pub fn blur(on: bool) {
    use objc::{class, msg_send, runtime::Object, sel, sel_impl};
    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn CGSMainConnectionID() -> *mut Object;
        fn CGSSetWindowBackgroundBlurRadius(owner: *mut Object, window: isize, radius: i64) -> i32;
    }
    unsafe {
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        let windows: *mut Object = msg_send![app, windows];
        let count: usize = msg_send![windows, count];
        for ix in 0..count {
            let window: *mut Object = msg_send![windows, objectAtIndex: ix];
            let number: isize = msg_send![window, windowNumber];
            if number > 0 {
                CGSSetWindowBackgroundBlurRadius(
                    CGSMainConnectionID(),
                    number,
                    if on { 40 } else { 0 },
                );
            }
        }
    }
}

#[cfg(target_os = "macos")]
pub fn from_finder() -> bool {
    unsafe { libc::getppid() == 1 }
}

#[cfg(unix)]
fn shell_path() -> Option<String> {
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|shell| Path::new(shell).is_file())?;
    let mark = "__editar__";
    let (sender, found) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let null = std::process::Stdio::null;
        let output = Command::new(shell)
            .args(["-ilc", &format!("printf '{mark}%s{mark}' \"$PATH\"")])
            .stdin(null())
            .stderr(null())
            .output();
        let _ = sender.send(
            output
                .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
                .unwrap_or_default(),
        );
    });
    let text = found.recv_timeout(std::time::Duration::from_secs(5)).ok()?;
    text.split(mark)
        .nth(1)
        .filter(|path| path.contains('/'))
        .map(str::to_string)
}

#[cfg(unix)]
pub fn use_shell_path() {
    if unsafe { libc::isatty(0) + libc::isatty(1) + libc::isatty(2) } > 0 {
        return;
    }
    let kept = crate::settings::cache_dir().join("path");
    let fresh = |kept: &Path| {
        let path = shell_path()?;
        let _ = std::fs::create_dir_all(kept.parent()?).and_then(|_| std::fs::write(kept, &path));
        Some(path)
    };
    let found = match std::fs::read_to_string(&kept)
        .ok()
        .filter(|path| !path.is_empty())
    {
        Some(path) => {
            std::thread::spawn(move || fresh(&kept));
            path
        }
        None => fresh(&kept).unwrap_or_default(),
    };
    let current = std::env::var("PATH").unwrap_or_default();
    let usual: &[&str] = if cfg!(target_os = "macos") {
        &["/opt/homebrew/bin", "/usr/local/bin"]
    } else {
        &[]
    };
    let mut all: Vec<&str> = Vec::new();
    for folder in found
        .split(':')
        .chain(current.split(':'))
        .chain(usual.iter().copied())
    {
        if !folder.is_empty() && !all.contains(&folder) {
            all.push(folder);
        }
    }
    unsafe { std::env::set_var("PATH", all.join(":")) };
}

#[derive(Clone, Copy, Debug)]
pub struct Clock {
    pub day: i64,
    pub weekday: usize,
    pub minute: u32,
}

#[cfg(unix)]
pub fn clock() -> Option<Clock> {
    let now = std::time::UNIX_EPOCH.elapsed().ok()?.as_secs() as i64;
    let mut parts: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&(now as libc::time_t), &mut parts) }.is_null() {
        return None;
    }
    let shifted = now + parts.tm_gmtoff as i64;
    Some(at(shifted))
}

#[cfg(windows)]
pub fn clock() -> Option<Clock> {
    use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetLocalTime};
    let mut parts: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut parts) };
    let text = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:00Z",
        parts.wYear, parts.wMonth, parts.wDay, parts.wHour, parts.wMinute
    );
    Some(at(crate::git::pulls::epoch(&text)))
}

fn at(local: i64) -> Clock {
    let day = local.div_euclid(86_400);
    Clock {
        day,
        weekday: (day + 3).rem_euclid(7) as usize,
        minute: (local.rem_euclid(86_400) / 60) as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_links_leave_the_editor() {
        assert!(is_web("https://a.b") && is_web("HTTP://a.b") && is_web("mailto:a@b.c"));
        assert!(!is_web("file:///x.desktop") && !is_web("javascript://x") && !is_web("vscode://x"));
    }

    #[test]
    fn finds_programs() {
        assert!(
            on_path(if cfg!(windows) { "cmd" } else { "sh" })
                .is_some_and(|path| path.is_absolute())
        );
        assert_eq!(on_path("surely-not-a-program"), None);
        assert_eq!(slashed(Path::new("a").join("b").as_path()), "a/b");
    }
}
