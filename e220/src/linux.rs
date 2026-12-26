//! Serial port, TUN network interface and pseudo terminal on Linux.

use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::vec::Vec;

use crate::config::Baud;
use crate::transport::Transport;

/// Bytes the kernel can't take at once must follow within this time.
const WRITE_TIMEOUT: Duration = Duration::from_millis(500);

pub struct SerialPort {
    file: File,
}

fn check(result: libc::c_int) -> io::Result<libc::c_int> {
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(result)
}

/// By its device number: 136 to 143 are pseudo terminals.
fn is_pty(file: &File) -> io::Result<bool> {
    Ok((136..=143).contains(&libc::major(file.metadata()?.rdev())))
}

impl SerialPort {
    /// Opens a port, raw 8N1, and drops what it had received. Nobody else can
    /// open it from then on. Someone who already has it open keeps it, and
    /// would take away part of the data. A pseudo terminal, such as
    /// `lora0-raw`, is only kept from other programs that use this driver.
    pub fn open(path: impl AsRef<Path>, baud: Baud) -> io::Result<Self> {
        let file =
            OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK).open(path)?;
        let fd = file.as_raw_fd();
        let speed = match baud {
            Baud::B1200 => libc::B1200,
            Baud::B2400 => libc::B2400,
            Baud::B4800 => libc::B4800,
            Baud::B9600 => libc::B9600,
            Baud::B19200 => libc::B19200,
            Baud::B38400 => libc::B38400,
            Baud::B57600 => libc::B57600,
            Baud::B115200 => libc::B115200,
        };
        let port = Self { file };
        // SAFETY: fd is open for all calls, and termios is plain data that
        // tcgetattr fills in.
        unsafe {
            if libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) < 0 {
                return Err(io::Error::from_raw_os_error(libc::EBUSY));
            }
            // This would outlive a killed program for as long as the other end
            // of a pseudo terminal is open.
            if !is_pty(&port.file)? {
                check(libc::ioctl(fd, libc::TIOCEXCL))?;
            }
            let mut t: libc::termios = std::mem::zeroed();
            check(libc::tcgetattr(fd, &mut t))?;
            libc::cfmakeraw(&mut t);
            t.c_cflag &= !(libc::CSTOPB | libc::CRTSCTS);
            t.c_cflag |= libc::CREAD | libc::CLOCAL;
            t.c_cc[libc::VMIN] = 1;
            t.c_cc[libc::VTIME] = 0;
            check(libc::cfsetspeed(&mut t, speed))?;
            check(libc::tcsetattr(fd, libc::TCSANOW, &t))?;
            check(libc::tcflush(fd, libc::TCIFLUSH))?;
        }
        Ok(port)
    }

    /// Waits until everything written has left for the modem.
    pub fn drain(&self) -> io::Result<()> {
        // SAFETY: fd is open.
        check(unsafe { libc::tcdrain(self.file.as_raw_fd()) }).map(|_| ())
    }

    fn poll(&self, events: libc::c_short, timeout: Duration) {
        let mut p = libc::pollfd { fd: self.file.as_raw_fd(), events, revents: 0 };
        let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
        // SAFETY: one valid pollfd. Errors show up in the next read or write.
        unsafe { libc::poll(&mut p, 1, ms) };
    }
}

impl Drop for SerialPort {
    fn drop(&mut self) {
        // SAFETY: fd is open. Lets others open the port even if someone else
        // still has it open.
        unsafe { libc::ioctl(self.file.as_raw_fd(), libc::TIOCNXCL) };
    }
}

impl AsRawFd for SerialPort {
    fn as_raw_fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }
}

/// Network interface whose packets this program carries.
pub struct Tun {
    file: File,
}

impl Tun {
    /// Attaches to the interface. Creating it takes administrator rights, but
    /// not attaching to one made for this user (`ip tuntap add ... user NAME`).
    pub fn open(name: &str) -> io::Result<Self> {
        // SAFETY: ifreq is plain data.
        let mut request: libc::ifreq = unsafe { std::mem::zeroed() };
        if name.is_empty() || name.len() >= request.ifr_name.len() {
            return Err(io::Error::new(ErrorKind::InvalidInput, "bad interface name"));
        }
        for (to, from) in request.ifr_name.iter_mut().zip(name.bytes()) {
            *to = from as libc::c_char;
        }
        request.ifr_ifru.ifru_flags = (libc::IFF_TUN | libc::IFF_NO_PI) as libc::c_short;
        let file = OpenOptions::new().read(true).write(true).custom_flags(libc::O_NONBLOCK).open("/dev/net/tun")?;
        // SAFETY: fd is open, and the request lives through the call.
        check(unsafe { libc::ioctl(file.as_raw_fd(), libc::TUNSETIFF as _, &mut request) })?;
        Ok(Self { file })
    }

    /// The next packet from the computer, if there is one.
    pub fn read(&mut self, buf: &mut [u8]) -> io::Result<Option<usize>> {
        match self.file.read(buf) {
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => Ok(None),
            other => other.map(Some),
        }
    }

    pub fn write(&mut self, packet: &[u8]) -> io::Result<()> {
        self.file.write(packet).map(|_| ())
    }
}

impl AsRawFd for Tun {
    fn as_raw_fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }
}

/// A pseudo terminal that looks like a serial port to another program. It is
/// found under a symbolic link, as its own name changes.
pub struct Pty {
    file: File,
    /// Kept open, so that reading doesn't fail while no program uses it.
    _other_end: File,
    link: PathBuf,
}

impl Pty {
    pub fn open(link: impl Into<PathBuf>) -> io::Result<Self> {
        let link = link.into();
        let (mut ours, mut theirs) = (0, 0);
        let null = std::ptr::null_mut;
        // SAFETY: openpty fills in both descriptors, which nobody else owns;
        // termios is plain data. The name buffer is long enough (PATH_MAX).
        let (file, other_end, name) = unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            libc::cfmakeraw(&mut t);
            t.c_cflag |= libc::CREAD | libc::CS8;
            check(libc::openpty(&mut ours, &mut theirs, null(), &t, std::ptr::null()))?;
            let (file, other_end) = (File::from_raw_fd(ours), File::from_raw_fd(theirs));
            check(libc::fcntl(ours, libc::F_SETFL, libc::O_NONBLOCK))?;
            // A child process that holds them would hide the end of this one.
            for fd in [ours, theirs] {
                check(libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC))?;
            }
            let mut name = [0 as libc::c_char; libc::PATH_MAX as usize];
            match libc::ptsname_r(ours, name.as_mut_ptr(), name.len()) {
                0 => {}
                e => return Err(io::Error::from_raw_os_error(e)),
            }
            (file, other_end, std::ffi::CStr::from_ptr(name.as_ptr()).to_string_lossy().into_owned())
        };
        // One left behind by an earlier run. Never any other kind of file.
        if link.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
            std::fs::remove_file(&link)?;
        }
        std::os::unix::fs::symlink(name, &link)?;
        Ok(Self { file, _other_end: other_end, link })
    }

    /// What the program has written, if anything.
    pub fn read(&mut self, buf: &mut [u8]) -> io::Result<Option<usize>> {
        match self.file.read(buf) {
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => Ok(None),
            other => other.map(Some),
        }
    }

    /// Dropped if there is no room, as when no program reads.
    pub fn write(&mut self, bytes: &[u8]) {
        let _ = self.file.write(bytes);
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.link);
    }
}

impl AsRawFd for Pty {
    fn as_raw_fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }
}

/// Waits until one of them has something to read, at most `ms`.
pub fn wait_any(fds: &[RawFd], ms: u32) {
    let mut p: Vec<_> = fds.iter().map(|&fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 }).collect();
    // SAFETY: the pointer and length describe `p`.
    unsafe { libc::poll(p.as_mut_ptr(), p.len() as _, ms.min(i32::MAX as u32) as i32) };
}

impl Transport for SerialPort {
    type Error = io::Error;

    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.file.read(buf) {
            Ok(0) if !buf.is_empty() => Err(io::Error::new(ErrorKind::UnexpectedEof, "port closed")),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => Ok(0),
            other => other,
        }
    }

    fn write(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        let end = Instant::now() + WRITE_TIMEOUT;
        while !bytes.is_empty() {
            match self.file.write(bytes) {
                Ok(n) => bytes = &bytes[n..],
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    let left = end.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(io::Error::new(ErrorKind::TimedOut, "port doesn't take data"));
                    }
                    self.poll(libc::POLLOUT, left);
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn wait(&mut self, ms: u32) {
        self.poll(libc::POLLIN, Duration::from_millis(ms as u64));
    }
}
