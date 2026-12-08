pub mod battery;
pub mod cli;
pub mod config;
pub mod daemon;
pub mod logging;
pub mod switches;
pub mod sys;

use std::path::{Path, PathBuf};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const MODULE_ID: &str = "autocut_advan_x1";

#[derive(Debug, Clone)]
pub struct EnvPaths {
    pub data_dir: PathBuf,
    pub sysfs_root: PathBuf,
}

impl EnvPaths {
    pub fn from_env() -> Self {
        let data_dir = std::env::var_os("AUTOCUT_DATA_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/data/adb/autocut"));
        let sysfs_root = std::env::var_os("AUTOCUT_SYSFS_ROOT")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        Self {
            data_dir,
            sysfs_root,
        }
    }

    pub fn new(data_dir: impl Into<PathBuf>, sysfs_root: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            sysfs_root: sysfs_root.into(),
        }
    }

    pub fn resolve_sys_path(&self, abs_path: &str) -> PathBuf {
        let trimmed = abs_path.trim_start_matches('/');
        if self.sysfs_root == Path::new("/") {
            PathBuf::from(abs_path)
        } else {
            self.sysfs_root.join(trimmed)
        }
    }

    pub fn config_path(&self) -> PathBuf {
        self.data_dir.join("config.conf")
    }

    pub fn status_path(&self) -> PathBuf {
        self.data_dir.join("status.json")
    }

    pub fn pid_path(&self) -> PathBuf {
        self.data_dir.join("autocutd.pid")
    }

    pub fn log_path(&self) -> PathBuf {
        self.data_dir.join("autocut.log")
    }
}

pub fn json_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 4);
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

pub fn read_device_props() -> (String, String) {
    let model = std::env::var("AUTOCUT_DEVICE_MODEL")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| run_getprop("ro.product.model"))
        .unwrap_or_else(|| "Unknown".to_string());
    let hw = std::env::var("AUTOCUT_HARDWARE")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| run_getprop("ro.hardware"))
        .or_else(|| run_getprop("ro.board.platform"))
        .unwrap_or_else(|| "Unknown".to_string());
    (model, hw)
}

fn run_getprop(prop: &str) -> Option<String> {
    let output = std::process::Command::new("getprop")
        .arg(prop)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}
