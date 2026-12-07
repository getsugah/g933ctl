//! Minimal HID++ 2.0 transport over hidraw (long reports 0x11, 20 bytes).

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const REPORT_LONG: u8 = 0x11;
pub const REPORT_SHORT: u8 = 0x10;
pub const LONG_LEN: usize = 20;
pub const DEVICE_INDEX: u8 = 0xFF;
/// Software ids: the GUI and the CLI use different ones so they can run side by side.
pub const SWID_GUI: u8 = 0x0A;
pub const SWID_CLI: u8 = 0x0B;

pub const VENDOR: u16 = 0x046d;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    /// HID++ 2.0 error reply (code).
    Protocol(u8),
    Timeout,
    /// Feature not present on this device.
    Unsupported(u16),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "E/S : {e}"),
            Error::Protocol(5) => write!(f, "casque injoignable (éteint ou hors de portée)"),
            Error::Protocol(c) => write!(f, "erreur HID++ 0x{c:02x} ({})", error_name(*c)),
            Error::Timeout => write!(f, "pas de réponse du dongle"),
            Error::Unsupported(id) => write!(f, "fonction 0x{id:04x} absente"),
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

pub fn error_name(code: u8) -> &'static str {
    match code {
        1 => "inconnue",
        2 => "argument invalide",
        3 => "hors limites",
        4 => "erreur matérielle",
        5 => "interne / appareil absent",
        6 => "index de fonction invalide",
        7 => "fonction invalide",
        8 => "occupé",
        9 => "non supporté",
        _ => "?",
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// A raw HID++ message received from the device.
#[derive(Clone, Copy, Debug)]
pub struct Message {
    pub feature: u8,
    pub function: u8,
    pub swid: u8,
    pub params: [u8; 16],
}

pub struct Device {
    file: File,
    pub path: PathBuf,
    /// Messages received while waiting for a reply (events), drained by `poll_events`.
    pending: Vec<Message>,
    /// Software id of our requests (non-zero, so replies are told apart from events).
    pub swid: u8,
}

/// Find the hidraw node of a Logitech device with one of `pids` exposing the HID++ long report.
pub fn find(pids: &[u16]) -> Option<(PathBuf, u16)> {
    let mut nodes: Vec<_> = std::fs::read_dir("/sys/class/hidraw").ok()?.flatten().collect();
    nodes.sort_by_key(|e| e.file_name());
    for e in nodes {
        let dev = e.path().join("device");
        let Ok(uevent) = std::fs::read_to_string(dev.join("uevent")) else { continue };
        let Some(id) = uevent.lines().find_map(|l| l.strip_prefix("HID_ID=")) else { continue };
        let parts: Vec<_> = id.split(':').collect();
        if parts.len() != 3 {
            continue;
        }
        let vid = u32::from_str_radix(parts[1], 16).unwrap_or(0) as u16;
        let pid = u32::from_str_radix(parts[2], 16).unwrap_or(0) as u16;
        if vid != VENDOR || !pids.contains(&pid) {
            continue;
        }
        let Ok(desc) = std::fs::read(dev.join("report_descriptor")) else { continue };
        // Vendor page 0xFF43 with report id 0x11 = HID++ long report.
        if desc.windows(3).any(|w| w == [0x06, 0x43, 0xff]) && desc.windows(2).any(|w| w == [0x85, 0x11]) {
            return Some((PathBuf::from("/dev").join(e.file_name()), pid));
        }
    }
    None
}

impl Device {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        Ok(Self { file, path: path.to_path_buf(), pending: Vec::new(), swid: SWID_GUI })
    }

    fn wait_readable(&self, timeout: Duration) -> io::Result<bool> {
        let mut pfd = libc::pollfd { fd: self.file.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
        let r = unsafe { libc::poll(&mut pfd, 1, ms) };
        if r < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                return Ok(false);
            }
            return Err(e);
        }
        if pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            return Err(io::Error::new(io::ErrorKind::NotConnected, "dongle débranché"));
        }
        Ok(r > 0)
    }

    /// Read one HID++ message (long or short), or None on timeout / non-HID++ report.
    fn read_msg(&mut self, timeout: Duration) -> io::Result<Option<Message>> {
        if !self.wait_readable(timeout)? {
            return Ok(None);
        }
        let mut buf = [0u8; 64];
        let n = self.file.read(&mut buf)?;
        if n < 7 || !(buf[0] == REPORT_LONG || buf[0] == REPORT_SHORT) || buf[1] != DEVICE_INDEX {
            return Ok(None);
        }
        let mut params = [0u8; 16];
        let len = (n - 4).min(16);
        params[..len].copy_from_slice(&buf[4..4 + len]);
        Ok(Some(Message { feature: buf[2], function: buf[3] >> 4, swid: buf[3] & 0x0f, params }))
    }

    /// Send a request without waiting for the reply (it arrives later as a message).
    pub fn send(&mut self, feature: u8, function: u8, params: &[u8]) -> Result<()> {
        let mut pkt = [0u8; LONG_LEN];
        pkt[0] = REPORT_LONG;
        pkt[1] = DEVICE_INDEX;
        pkt[2] = feature;
        pkt[3] = (function << 4) | self.swid;
        let n = params.len().min(16);
        pkt[4..4 + n].copy_from_slice(&params[..n]);
        self.file.write_all(&pkt)?;
        Ok(())
    }

    /// Send a request and wait for its reply.
    pub fn request(&mut self, feature: u8, function: u8, params: &[u8]) -> Result<[u8; 16]> {
        let mut pkt = [0u8; LONG_LEN];
        pkt[0] = REPORT_LONG;
        pkt[1] = DEVICE_INDEX;
        pkt[2] = feature;
        pkt[3] = (function << 4) | self.swid;
        let n = params.len().min(16);
        pkt[4..4 + n].copy_from_slice(&params[..n]);
        self.file.write_all(&pkt)?;
        let deadline = Instant::now() + Duration::from_millis(1500);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Error::Timeout);
            }
            let Some(m) = self.read_msg(left)? else { continue };
            // Error replies have feature byte 0xFF. The dongle sends
            // `ff <feature> <fn|swid> <code>`; the headset sends the short form `ff <fn|swid> <code>`.
            if m.feature == 0xFF {
                let b3 = (m.function << 4) | m.swid;
                let fs = (function << 4) | self.swid;
                if b3 == feature && m.params[0] == fs {
                    return Err(Error::Protocol(m.params[1]));
                }
                if b3 == fs {
                    return Err(Error::Protocol(m.params[0]));
                }
            }
            if m.feature == feature && m.function == function && m.swid == self.swid {
                return Ok(m.params);
            }
            self.pending.push(m);
        }
    }

    /// Wait up to `timeout` for unsolicited messages (events); returns what arrived.
    pub fn poll_events(&mut self, timeout: Duration) -> io::Result<Vec<Message>> {
        let mut out = std::mem::take(&mut self.pending);
        if out.is_empty() {
            if let Some(m) = self.read_msg(timeout)? {
                out.push(m);
            }
        }
        while let Some(m) = self.read_msg(Duration::ZERO)? {
            out.push(m);
        }
        Ok(out)
    }

    /// Root feature: index of `feature_id`, or None if absent.
    pub fn feature_index(&mut self, feature_id: u16) -> Result<Option<u8>> {
        let r = self.request(0, 0, &feature_id.to_be_bytes())?;
        Ok(if r[0] == 0 && feature_id != 0 { None } else { Some(r[0]) })
    }

    /// Feature set: list of (index, feature id).
    pub fn features(&mut self) -> Result<Vec<(u8, u16)>> {
        let fs = self.feature_index(0x0001)?.ok_or(Error::Unsupported(0x0001))?;
        let count = self.request(fs, 0, &[])?[0];
        let mut out = Vec::new();
        for i in 0..=count {
            let r = self.request(fs, 1, &[i])?;
            out.push((i, u16::from_be_bytes([r[0], r[1]])));
        }
        Ok(out)
    }
}
