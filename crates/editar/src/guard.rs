#[cfg(unix)]
use std::{collections::HashSet, time::Duration};
use std::{ffi::OsStr, process::Command};

const FLAG: &str = "--supervise";

pub fn command(program: impl AsRef<OsStr>) -> Command {
    wrapped(program.as_ref(), 0)
}

pub fn gentle(program: impl AsRef<OsStr>) -> Command {
    wrapped(program.as_ref(), 10)
}

#[cfg(windows)]
fn wrapped(program: &OsStr, nice: i32) -> Command {
    if cfg!(test) {
        return crate::os::command(program);
    }
    let mut command = Command::new(std::env::current_exe().unwrap_or_default());
    command
        .args([FLAG, &std::process::id().to_string(), &nice.to_string()])
        .arg(program);
    command
}

#[cfg(unix)]
fn wrapped(program: &OsStr, nice: i32) -> Command {
    use std::os::unix::process::CommandExt;
    if cfg!(test) {
        return Command::new(program);
    }
    let own = if cfg!(target_os = "linux") {
        "/proc/self/exe".into()
    } else {
        std::env::current_exe().unwrap_or_default()
    };
    let mut command = Command::new(own);
    command
        .arg0("editar")
        .args([FLAG, &std::process::id().to_string(), &nice.to_string()])
        .arg(program);
    command
}

#[cfg(windows)]
fn parents() -> Vec<(u32, u32)> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::*,
    };
    let mut out = Vec::new();
    unsafe {
        let all = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if all == INVALID_HANDLE_VALUE {
            return out;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of_val(&entry) as u32;
        let mut more = Process32FirstW(all, &mut entry);
        while more != 0 {
            out.push((entry.th32ProcessID, entry.th32ParentProcessID));
            more = Process32NextW(all, &mut entry);
        }
        CloseHandle(all);
    }
    out
}

#[cfg(unix)]
fn parents() -> Vec<(u32, u32)> {
    if cfg!(target_os = "linux") {
        let folders = std::fs::read_dir("/proc").into_iter().flatten().flatten();
        return folders
            .filter_map(|entry| {
                let pid = entry.file_name().to_str()?.parse().ok()?;
                let text = std::fs::read_to_string(entry.path().join("stat")).ok()?;
                let mut rest = text.rsplit_once(')')?.1.split_whitespace();
                let state = rest.next()?;
                (state != "Z").then_some((pid, rest.next()?.parse().ok()?))
            })
            .collect();
    }
    let listed = Command::new("ps")
        .args(["-axo", "pid=,ppid="])
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        .unwrap_or_default();
    listed
        .lines()
        .filter_map(|line| {
            line.split_whitespace()
                .map(|one| one.parse().ok())
                .collect::<Option<Vec<u32>>>()
        })
        .filter_map(|pair| Some((*pair.first()?, *pair.get(1)?)))
        .collect()
}

pub fn family(pid: u32) -> Vec<u32> {
    let all = parents();
    let mut out = vec![pid];
    let mut at = 0;
    while at < out.len() {
        let parent = out[at];
        out.extend(
            all.iter()
                .filter(|(_, own)| *own == parent)
                .map(|(pid, _)| *pid)
                .filter(|pid| !out.contains(pid))
                .collect::<Vec<_>>(),
        );
        at += 1;
    }
    out
}

#[cfg(unix)]
pub fn stop(mut child: std::process::Child) {
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    std::thread::spawn(move || child.wait());
}

#[cfg(not(unix))]
pub fn stop(mut child: std::process::Child) {
    let _ = child.kill();
    std::thread::spawn(move || child.wait());
}

#[cfg(unix)]
fn wait_for_end(parent: i32) {
    #[cfg(target_os = "linux")]
    unsafe {
        let handle = libc::syscall(libc::SYS_pidfd_open, parent, 0) as i32;
        if handle >= 0 && libc::getppid() == parent {
            let mut watched = libc::pollfd {
                fd: handle,
                events: libc::POLLIN,
                revents: 0,
            };
            while libc::poll(&mut watched, 1, -1) < 0 {}
            return;
        }
    }
    while unsafe { libc::getppid() } == parent {
        std::thread::sleep(Duration::from_millis(500));
    }
}

#[cfg(unix)]
fn sweep() {
    let own = std::process::id();
    let mut known: HashSet<u32> = HashSet::new();
    for round in 0..50 {
        known.extend(family(own).into_iter().filter(|pid| *pid != own));
        while unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) } > 0 {}
        let alive: HashSet<u32> = parents().into_iter().map(|(pid, _)| pid).collect();
        known.retain(|pid| alive.contains(pid));
        if known.is_empty() {
            return;
        }
        let signal = if round < 12 {
            libc::SIGTERM
        } else {
            libc::SIGKILL
        };
        for pid in &known {
            unsafe { libc::kill(*pid as i32, signal) };
        }
        std::thread::sleep(Duration::from_millis(60));
    }
}

#[cfg(windows)]
pub fn supervise() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::{JobObjects::*, Threading::*};
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|first| first != FLAG) {
        return;
    }
    let mut number = || {
        args.next()
            .and_then(|text| text.to_str()?.parse::<u32>().ok())
            .unwrap_or(0)
    };
    let (parent, nice) = (number(), number());
    let Some(program) = args.next() else {
        std::process::exit(2);
    };
    let (program, args) = crate::remote::wrap(program, args.collect());
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        );
        AssignProcessToJobObject(job, GetCurrentProcess());
        if nice > 0 {
            SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS);
        }
    }
    let mut child = match crate::os::command(&program).args(args).spawn() {
        Ok(child) => child,
        Err(error) => {
            eprintln!("{}: {error}", program.to_string_lossy());
            std::process::exit(127);
        }
    };
    let ended = unsafe {
        let parent = OpenProcess(PROCESS_SYNCHRONIZE, 0, parent);
        !parent.is_null()
            && WaitForMultipleObjects(2, [child.as_raw_handle(), parent].as_ptr(), 0, INFINITE) == 0
    };
    let code = if ended {
        child.wait().ok().and_then(|status| status.code())
    } else {
        None
    };
    std::process::exit(code.unwrap_or(143));
}

#[cfg(unix)]
extern "C" fn noticed(_: libc::c_int) {}

#[cfg(unix)]
pub fn supervise() {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|first| first != FLAG) {
        return;
    }
    let mut number = || {
        args.next()
            .and_then(|text| text.to_str()?.parse::<i32>().ok())
            .unwrap_or(0)
    };
    let (parent, nice) = (number(), number());
    let Some(program) = args.next() else {
        std::process::exit(2);
    };
    let (program, args) = crate::remote::wrap(program, args.collect());
    let mut signals = unsafe { std::mem::zeroed() };
    unsafe {
        libc::sigemptyset(&mut signals);
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP, libc::SIGCHLD] {
            libc::sigaddset(&mut signals, signal);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &signals, std::ptr::null_mut());
        libc::signal(libc::SIGCHLD, noticed as *const () as libc::sighandler_t);
        libc::setpriority(libc::PRIO_PROCESS, 0, nice);
        #[cfg(target_os = "linux")]
        libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1);
    }
    let mut command = Command::new(&program);
    command.args(args);
    if nice > 0 && std::env::var_os("CARGO_BUILD_JOBS").is_none() {
        let half = std::thread::available_parallelism().map_or(1, |count| (count.get() / 2).max(1));
        command.env("CARGO_BUILD_JOBS", half.to_string());
    }
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut command, move || {
            libc::pthread_sigmask(libc::SIG_UNBLOCK, &signals, std::ptr::null_mut());
            Ok(())
        });
    }
    let child = match command.spawn() {
        Ok(child) => child.id() as i32,
        Err(error) => {
            eprintln!("{}: {error}", program.to_string_lossy());
            std::process::exit(127);
        }
    };
    unsafe {
        for file in 0..3 {
            libc::close(file);
        }
    }
    std::thread::spawn(move || {
        wait_for_end(parent);
        unsafe { libc::kill(libc::getpid(), libc::SIGTERM) };
    });
    loop {
        let mut signal = 0;
        unsafe { libc::sigwait(&signals, &mut signal) };
        if signal != libc::SIGCHLD {
            sweep();
            std::process::exit(143);
        }
        let mut status = 0;
        loop {
            let gone = unsafe { libc::waitpid(-1, &mut status, libc::WNOHANG) };
            if gone == child {
                sweep();
                std::process::exit(if libc::WIFEXITED(status) {
                    libc::WEXITSTATUS(status)
                } else {
                    128 + libc::WTERMSIG(status)
                });
            }
            if gone <= 0 {
                break;
            }
        }
    }
}
