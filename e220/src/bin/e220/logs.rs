//! The files that `home` and `listen` write. spec/log-format.md describes them.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{Args, Result};

/// A moment in local time.
pub struct Local(libc::tm);

impl Local {
    pub fn at(unix: u32) -> Self {
        let t = unix as libc::time_t;
        // SAFETY: tm is plain data that localtime_r fills in.
        let mut tm = unsafe { std::mem::zeroed() };
        unsafe { libc::localtime_r(&t, &mut tm) };
        Self(tm)
    }

    /// 20260131
    pub fn day(&self) -> String {
        format!("{:04}{:02}{:02}", self.0.tm_year + 1900, self.0.tm_mon + 1, self.0.tm_mday)
    }

    /// 01/31
    pub fn date(&self) -> String {
        format!("{:02}/{:02}", self.0.tm_mon + 1, self.0.tm_mday)
    }

    /// 23:59
    pub fn minute(&self) -> String {
        format!("{:02}:{:02}", self.0.tm_hour, self.0.tm_min)
    }

    /// 23:59:59
    pub fn time(&self) -> String {
        format!("{}:{:02}", self.minute(), self.0.tm_sec)
    }

    /// 235959
    pub fn compact(&self) -> String {
        self.time().replace(':', "")
    }
}

pub fn unix_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// A folder with one file of each kind per day.
#[derive(Clone)]
pub struct Logs(pub PathBuf);

impl Logs {
    /// From `--logs`, or ./logs if there is one. Never makes a folder that
    /// nobody asked for: messages in it would seem lost from elsewhere.
    pub fn from_args(args: &mut Args) -> Result<Option<Self>> {
        if let Some(dir) = args.text("logs") {
            std::fs::create_dir_all(&dir).map_err(|e| format!("{dir}: {e}"))?;
            return Ok(Some(Self(dir.into())));
        }
        let here = PathBuf::from("logs");
        Ok(here.is_dir().then_some(Self(here)))
    }

    /// Adds a line to `KIND-DAY.EXTENSION`, after `header` if the file is new.
    pub fn add(&self, kind: &str, extension: &str, header: &str, at_ms: u64, line: &str) -> io::Result<()> {
        self.append(kind, extension, header, at_ms, line).map(|_| ())
    }

    /// Like `add`, and waits until it is on the disk: it stays there even if
    /// the computer loses its power.
    pub fn add_safely(&self, kind: &str, extension: &str, header: &str, at_ms: u64, line: &str) -> io::Result<()> {
        self.append(kind, extension, header, at_ms, line)?.sync_data()
    }

    fn append(&self, kind: &str, extension: &str, header: &str, at_ms: u64, line: &str) -> io::Result<File> {
        let day = Local::at((at_ms / 1000) as u32).day();
        let mut file =
            OpenOptions::new().create(true).append(true).open(self.0.join(format!("{kind}-{day}.{extension}")))?;
        let new = file.metadata()?.len() == 0;
        // In one go: a reader never sees half a line.
        file.write_all(format!("{}{line}\n", if new { header } else { "" }).as_bytes())?;
        Ok(file)
    }
}

/// A number, or nothing.
pub fn field<T: ToString>(value: Option<T>) -> String {
    value.map_or(String::new(), |v| v.to_string())
}
