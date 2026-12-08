use std::ffi::{c_char, c_void, CString};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::io::{AsRawFd, RawFd};
use std::path::Path;
use std::sync::atomic::{AtomicI32, Ordering};

const AF_NETLINK: i32 = 16;
const SOCK_DGRAM: i32 = 2;
const NETLINK_KOBJECT_UEVENT: i32 = 15;

const F_GETFD: i32 = 1;
const F_SETFD: i32 = 2;
const FD_CLOEXEC: i32 = 1;
const F_GETFL: i32 = 3;
const F_SETFL: i32 = 4;
const O_NONBLOCK: i32 = 0x800;

const IN_CLOSE_WRITE: u32 = 0x0000_0008;
const IN_MOVED_TO: u32 = 0x0000_0080;
const IN_CREATE: u32 = 0x0000_0100;
const IN_NONBLOCK: i32 = 0x800;
const IN_CLOEXEC: i32 = 0x8_0000;

const LOCK_EX: i32 = 2;
const LOCK_NB: i32 = 4;
const LOCK_UN: i32 = 8;

pub const SIGHUP: i32 = 1;
pub const SIGINT: i32 = 2;
pub const SIGUSR1: i32 = 10;
pub const SIGTERM: i32 = 15;

pub const POLLIN: i16 = 0x0001;

#[repr(C)]
struct SockAddrNl {
    nl_family: u16,
    nl_pad: u16,
    nl_pid: u32,
    nl_groups: u32,
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct PollFd {
    pub fd: i32,
    pub events: i16,
    pub revents: i16,
}

extern "C" {
    fn socket(domain: i32, ty: i32, protocol: i32) -> i32;
    fn bind(sockfd: i32, addr: *const SockAddrNl, addrlen: u32) -> i32;
    fn recv(sockfd: i32, buf: *mut c_void, len: usize, flags: i32) -> isize;
    fn read(fd: i32, buf: *mut c_void, count: usize) -> isize;
    fn write(fd: i32, buf: *const c_void, count: usize) -> isize;
    fn close(fd: i32) -> i32;
    fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    fn pipe(pipefd: *mut i32) -> i32;
    fn poll(fds: *mut PollFd, nfds: usize, timeout: i32) -> i32;
    fn signal(signum: i32, handler: usize) -> usize;
    fn flock(fd: i32, operation: i32) -> i32;
    fn kill(pid: i32, sig: i32) -> i32;
    fn chmod(pathname: *const c_char, mode: u32) -> i32;
    fn inotify_init1(flags: i32) -> i32;
    fn inotify_add_watch(fd: i32, pathname: *const c_char, mask: u32) -> i32;
    fn getpid() -> i32;
}

static SIGNAL_WRITE_FD: AtomicI32 = AtomicI32::new(-1);

extern "C" fn handle_signal(sig: i32) {
    let fd = SIGNAL_WRITE_FD.load(Ordering::Relaxed);
    if fd >= 0 {
        let byte = (sig & 0xff) as u8;
        unsafe {
            let _ = write(fd, &byte as *const u8 as *const c_void, 1);
        }
    }
}

fn set_nonblock_cloexec(fd: RawFd) -> io::Result<()> {
    unsafe {
        let fl = fcntl(fd, F_GETFL);
        if fl < 0 {
            return Err(io::Error::last_os_error());
        }
        if fcntl(fd, F_SETFL, fl | O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd_flags = fcntl(fd, F_GETFD);
        if fd_flags >= 0 {
            let _ = fcntl(fd, F_SETFD, fd_flags | FD_CLOEXEC);
        }
    }
    Ok(())
}

pub struct UeventSocket {
    fd: RawFd,
}

impl UeventSocket {
    pub fn open() -> Option<Self> {
        unsafe {
            let fd = socket(AF_NETLINK, SOCK_DGRAM, NETLINK_KOBJECT_UEVENT);
            if fd < 0 {
                return None;
            }
            if set_nonblock_cloexec(fd).is_err() {
                close(fd);
                return None;
            }
            let addr = SockAddrNl {
                nl_family: AF_NETLINK as u16,
                nl_pad: 0,
                nl_pid: getpid() as u32,
                nl_groups: 1,
            };
            if bind(fd, &addr as *const SockAddrNl, std::mem::size_of::<SockAddrNl>() as u32) < 0 {
                close(fd);
                return None;
            }
            Some(Self { fd })
        }
    }

    pub fn raw_fd(&self) -> RawFd {
        self.fd
    }

    pub fn drain_power_supply_events(&self) -> bool {
        let mut buf = [0u8; 4096];
        let mut relevant = false;
        loop {
            let n = unsafe { recv(self.fd, buf.as_mut_ptr() as *mut c_void, buf.len(), 0) };
            if n <= 0 {
                break;
            }
            let slice = &buf[..n as usize];
            if contains_ascii_case(slice, b"power_supply")
                || contains_ascii_case(slice, b"battery")
                || contains_ascii_case(slice, b"charger")
            {
                relevant = true;
            }
        }
        relevant
    }
}

impl Drop for UeventSocket {
    fn drop(&mut self) {
        if self.fd >= 0 {
            unsafe {
                close(self.fd);
            }
        }
    }
}

fn contains_ascii_case(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

pub struct DirWatcher {
    fd: RawFd,
}

impl DirWatcher {
    pub fn watch(dir: &Path) -> Option<Self> {
        let cstr = CString::new(dir.as_os_str().as_bytes()).ok()?;
        unsafe {
            let fd = inotify_init1(IN_NONBLOCK | IN_CLOEXEC);
            if fd < 0 {
                return None;
            }
            let wd = inotify_add_watch(fd, cstr.as_ptr(), IN_CLOSE_WRITE | IN_MOVED_TO | IN_CREATE);
            if wd < 0 {
                close(fd);
                return None;
            }
            Some(Self { fd })
        }
    }

    pub fn raw_fd(&self) -> RawFd {
        self.fd
    }

    pub fn drain_events(&self) -> bool {
        let mut buf = [0u8; 2048];
        let mut saw_event = false;
        loop {
            let n = unsafe { read(self.fd, buf.as_mut_ptr() as *mut c_void, buf.len()) };
            if n <= 0 {
                break;
            }
            saw_event = true;
        }
        saw_event
    }
}

impl Drop for DirWatcher {
    fn drop(&mut self) {
        if self.fd >= 0 {
            unsafe {
                close(self.fd);
            }
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SignalActions {
    pub terminate: bool,
    pub reload: bool,
}

pub struct SignalPipe {
    read_fd: RawFd,
    write_fd: RawFd,
}

impl SignalPipe {
    pub fn install() -> io::Result<Self> {
        let mut fds = [-1i32; 2];
        unsafe {
            if pipe(fds.as_mut_ptr()) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        let read_fd = fds[0];
        let write_fd = fds[1];
        if let Err(e) = set_nonblock_cloexec(read_fd).and_then(|_| set_nonblock_cloexec(write_fd)) {
            unsafe {
                close(read_fd);
                close(write_fd);
            }
            return Err(e);
        }

        SIGNAL_WRITE_FD.store(write_fd, Ordering::SeqCst);
        let handler_addr = handle_signal as *const () as usize;
        unsafe {
            signal(SIGTERM, handler_addr);
            signal(SIGINT, handler_addr);
            signal(SIGHUP, handler_addr);
            signal(SIGUSR1, handler_addr);
        }

        Ok(Self { read_fd, write_fd })
    }

    pub fn raw_fd(&self) -> RawFd {
        self.read_fd
    }

    pub fn drain_signals(&self) -> SignalActions {
        let mut actions = SignalActions::default();
        let mut buf = [0u8; 64];
        loop {
            let n = unsafe { read(self.read_fd, buf.as_mut_ptr() as *mut c_void, buf.len()) };
            if n <= 0 {
                break;
            }
            for &b in &buf[..n as usize] {
                match b as i32 {
                    SIGTERM | SIGINT => actions.terminate = true,
                    SIGHUP | SIGUSR1 => actions.reload = true,
                    _ => {}
                }
            }
        }
        actions
    }
}

impl Drop for SignalPipe {
    fn drop(&mut self) {
        let _ = SIGNAL_WRITE_FD.compare_exchange(
            self.write_fd,
            -1,
            Ordering::SeqCst,
            Ordering::Relaxed,
        );
        unsafe {
            signal(SIGTERM, 0);
            signal(SIGINT, 0);
            signal(SIGHUP, 0);
            signal(SIGUSR1, 0);
            if self.read_fd >= 0 {
                close(self.read_fd);
            }
            if self.write_fd >= 0 {
                close(self.write_fd);
            }
        }
    }
}

pub fn poll_fds(fds: &mut [PollFd], timeout_ms: i32) -> io::Result<i32> {
    let rc = unsafe { poll(fds.as_mut_ptr(), fds.len(), timeout_ms) };
    if rc < 0 {
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            return Ok(0);
        }
        return Err(err);
    }
    Ok(rc)
}

pub struct PidLock {
    file: File,
}

impl PidLock {
    pub fn acquire(pid_path: &Path) -> Result<Self, String> {
        if let Some(parent) = pid_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create pid dir {}: {}", parent.display(), e))?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .open(pid_path)
            .map_err(|e| format!("failed to open {}: {}", pid_path.display(), e))?;

        let fd = file.as_raw_fd();
        unsafe {
            let fd_flags = fcntl(fd, F_GETFD);
            if fd_flags >= 0 {
                let _ = fcntl(fd, F_SETFD, fd_flags | FD_CLOEXEC);
            }
            if flock(fd, LOCK_EX | LOCK_NB) != 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::WouldBlock {
                    return Err("daemon already running (pid lock held)".to_string());
                }
                return Err(format!("flock failed: {}", err));
            }
        }

        file.set_len(0)
            .map_err(|e| format!("failed to truncate pidfile: {}", e))?;
        file.seek(SeekFrom::Start(0))
            .map_err(|e| format!("failed to seek pidfile: {}", e))?;
        let pid_str = format!("{}\n", std::process::id());
        file.write_all(pid_str.as_bytes())
            .map_err(|e| format!("failed to write pidfile: {}", e))?;
        let _ = file.flush();

        Ok(Self { file })
    }
}

impl Drop for PidLock {
    fn drop(&mut self) {
        let fd = self.file.as_raw_fd();
        unsafe {
            let _ = flock(fd, LOCK_UN);
        }
    }
}

pub fn is_daemon_running(pid_path: &Path) -> Option<u32> {
    let mut file = OpenOptions::new().read(true).open(pid_path).ok()?;
    let fd = file.as_raw_fd();
    let rc = unsafe { flock(fd, LOCK_EX | LOCK_NB) };
    if rc == 0 {
        unsafe {
            let _ = flock(fd, LOCK_UN);
        }
        return None;
    }
    let err = io::Error::last_os_error();
    if err.kind() == io::ErrorKind::WouldBlock {
        let mut buf = String::new();
        let _ = file.read_to_string(&mut buf);
        return buf.trim().parse::<u32>().ok().or(Some(0));
    }
    None
}

pub fn send_signal(pid: u32, sig: i32) -> Result<(), String> {
    if pid == 0 {
        return Err("invalid pid 0".to_string());
    }
    let rc = unsafe { kill(pid as i32, sig) };
    if rc != 0 {
        let err = io::Error::last_os_error();
        return Err(format!("kill({}, {}) failed: {}", pid, sig, err));
    }
    Ok(())
}

pub fn chmod_path(path: &Path, mode: u32) -> io::Result<()> {
    let cstr = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "interior NUL in path"))?;
    let rc = unsafe { chmod(cstr.as_ptr(), mode) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
