use crate::json_escape;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CutMode {
    Bypass,
    Cut,
}

impl CutMode {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "bypass" | "idle" => Ok(Self::Bypass),
            "cut" | "disconnect" | "stop" => Ok(Self::Cut),
            other => Err(format!(
                "invalid cut_mode '{}': expected 'bypass' or 'cut'",
                other
            )),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Bypass => "bypass",
            Self::Cut => "cut",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub enabled: bool,
    pub stop_level: u8,
    pub resume_level: u8,
    pub cut_mode: CutMode,
    pub temp_protect: bool,
    pub max_temp_c: f32,
    pub resume_temp_c: f32,
    pub max_voltage_mv: u32,
    pub switch: String,
    pub custom_switch_path: String,
    pub custom_enable_val: String,
    pub custom_disable_val: String,
    pub force_charge_once: bool,
    pub manual_bypass: bool,
    pub poll_interval_sec: u64,
    pub log_level: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: true,
            stop_level: 80,
            resume_level: 75,
            cut_mode: CutMode::Bypass,
            temp_protect: true,
            max_temp_c: 43.0,
            resume_temp_c: 39.0,
            max_voltage_mv: 0,
            switch: "auto".to_string(),
            custom_switch_path: String::new(),
            custom_enable_val: "1".to_string(),
            custom_disable_val: "0".to_string(),
            force_charge_once: false,
            manual_bypass: false,
            poll_interval_sec: 15,
            log_level: "info".to_string(),
        }
    }
}

impl Config {
    pub fn load_or_create(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            let cfg = Self::default();
            cfg.save_atomic(path)?;
            return Ok(cfg);
        }
        Self::load_existing(path)
    }

    pub fn load_existing(path: &Path) -> Result<Self, String> {
        let content = fs::read_to_string(path)
            .map_err(|e| format!("failed to read {}: {}", path.display(), e))?;
        let mut cfg = Self::default();
        for (idx, raw_line) in content.lines().enumerate() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                return Err(format!("malformed line {} in config: '{}'", idx + 1, line));
            };
            let key = k.trim();
            let val = v.trim();
            if let Err(e) = cfg.apply_kv(key, val) {
                return Err(format!("config line {} ({}): {}", idx + 1, key, e));
            }
        }
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn apply_kv(&mut self, key: &str, val: &str) -> Result<(), String> {
        match key {
            "enabled" => self.enabled = parse_bool(val)?,
            "stop_level" => {
                self.stop_level = val
                    .parse::<u8>()
                    .map_err(|_| format!("invalid integer '{}' for stop_level", val))?;
            }
            "resume_level" => {
                self.resume_level = val
                    .parse::<u8>()
                    .map_err(|_| format!("invalid integer '{}' for resume_level", val))?;
            }
            "cut_mode" => self.cut_mode = CutMode::parse(val)?,
            "temp_protect" => self.temp_protect = parse_bool(val)?,
            "max_temp_c" => {
                self.max_temp_c = val
                    .parse::<f32>()
                    .map_err(|_| format!("invalid float '{}' for max_temp_c", val))?;
            }
            "resume_temp_c" => {
                self.resume_temp_c = val
                    .parse::<f32>()
                    .map_err(|_| format!("invalid float '{}' for resume_temp_c", val))?;
            }
            "max_voltage_mv" => {
                self.max_voltage_mv = val
                    .parse::<u32>()
                    .map_err(|_| format!("invalid integer '{}' for max_voltage_mv", val))?;
            }
            "switch" => {
                if val.is_empty() {
                    return Err("switch cannot be empty".to_string());
                }
                self.switch = val.to_string();
            }
            "custom_switch_path" => self.custom_switch_path = val.to_string(),
            "custom_enable_val" => {
                if val.is_empty() {
                    return Err("custom_enable_val cannot be empty".to_string());
                }
                self.custom_enable_val = val.to_string();
            }
            "custom_disable_val" => {
                if val.is_empty() {
                    return Err("custom_disable_val cannot be empty".to_string());
                }
                self.custom_disable_val = val.to_string();
            }
            "force_charge_once" => self.force_charge_once = parse_bool(val)?,
            "manual_bypass" => self.manual_bypass = parse_bool(val)?,
            "poll_interval_sec" => {
                self.poll_interval_sec = val
                    .parse::<u64>()
                    .map_err(|_| format!("invalid integer '{}' for poll_interval_sec", val))?;
            }
            "log_level" => {
                let norm = val.to_ascii_lowercase();
                match norm.as_str() {
                    "error" | "warn" | "info" | "debug" => self.log_level = norm,
                    _ => {
                        return Err(format!(
                            "invalid log_level '{}': expected error|warn|info|debug",
                            val
                        ))
                    }
                }
            }
            _ => {
                // Ignore unknown keys gracefully for forward/backward compatibility
            }
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<(), String> {
        if !(20..=99).contains(&self.stop_level) {
            return Err(format!(
                "stop_level {} out of range (allowed: 20..=99)",
                self.stop_level
            ));
        }
        if !(10..=98).contains(&self.resume_level) {
            return Err(format!(
                "resume_level {} out of range (allowed: 10..=98)",
                self.resume_level
            ));
        }
        if self.resume_level >= self.stop_level {
            return Err(format!(
                "resume_level ({}) must be strictly less than stop_level ({})",
                self.resume_level, self.stop_level
            ));
        }
        if !self.max_temp_c.is_finite() || !(30.0..=55.0).contains(&self.max_temp_c) {
            return Err(format!(
                "max_temp_c {} out of range (allowed: 30.0..=55.0)",
                self.max_temp_c
            ));
        }
        if !self.resume_temp_c.is_finite() || !(25.0..=50.0).contains(&self.resume_temp_c) {
            return Err(format!(
                "resume_temp_c {} out of range (allowed: 25.0..=50.0)",
                self.resume_temp_c
            ));
        }
        if self.resume_temp_c >= self.max_temp_c {
            return Err(format!(
                "resume_temp_c ({:.1}) must be strictly less than max_temp_c ({:.1})",
                self.resume_temp_c, self.max_temp_c
            ));
        }
        if self.max_voltage_mv != 0 && !(3800..=4450).contains(&self.max_voltage_mv) {
            return Err(format!(
                "max_voltage_mv {} out of range (use 0 to disable or 3800..=4450)",
                self.max_voltage_mv
            ));
        }
        if !(2..=120).contains(&self.poll_interval_sec) {
            return Err(format!(
                "poll_interval_sec {} out of range (allowed: 2..=120)",
                self.poll_interval_sec
            ));
        }
        if self.switch == "custom" {
            validate_custom_kernel_path(&self.custom_switch_path)?;
        }
        Ok(())
    }

    pub fn save_atomic(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create config dir {}: {}", parent.display(), e))?;
        }
        let tmp_path = path.with_extension("conf.tmp");
        let serialized = self.serialize();
        {
            let mut f = OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&tmp_path)
                .map_err(|e| format!("failed to open {}: {}", tmp_path.display(), e))?;
            f.write_all(serialized.as_bytes())
                .map_err(|e| format!("failed to write {}: {}", tmp_path.display(), e))?;
            f.sync_all()
                .map_err(|e| format!("failed to sync {}: {}", tmp_path.display(), e))?;
        }
        fs::rename(&tmp_path, path)
            .map_err(|e| format!("failed to rename temp config to {}: {}", path.display(), e))?;
        Ok(())
    }

    pub fn serialize(&self) -> String {
        format!(
            "# AutoCut Charger Configuration (Advan X1 / MediaTek MT6789)\n\
             enabled={}\n\
             stop_level={}\n\
             resume_level={}\n\
             cut_mode={}\n\
             temp_protect={}\n\
             max_temp_c={:.1}\n\
             resume_temp_c={:.1}\n\
             max_voltage_mv={}\n\
             switch={}\n\
             custom_switch_path={}\n\
             custom_enable_val={}\n\
             custom_disable_val={}\n\
             force_charge_once={}\n\
             manual_bypass={}\n\
             poll_interval_sec={}\n\
             log_level={}\n",
            self.enabled,
            self.stop_level,
            self.resume_level,
            self.cut_mode.as_str(),
            self.temp_protect,
            self.max_temp_c,
            self.resume_temp_c,
            self.max_voltage_mv,
            self.switch,
            self.custom_switch_path,
            self.custom_enable_val,
            self.custom_disable_val,
            self.force_charge_once,
            self.manual_bypass,
            self.poll_interval_sec,
            self.log_level,
        )
    }

    pub fn to_json(&self) -> String {
        format!(
            "{{\"enabled\":{},\"stop_level\":{},\"resume_level\":{},\"cut_mode\":\"{}\",\
             \"temp_protect\":{},\"max_temp_c\":{:.1},\"resume_temp_c\":{:.1},\
             \"max_voltage_mv\":{},\"switch\":\"{}\",\"custom_switch_path\":\"{}\",\
             \"custom_enable_val\":\"{}\",\"custom_disable_val\":\"{}\",\
             \"force_charge_once\":{},\"manual_bypass\":{},\"poll_interval_sec\":{},\
             \"log_level\":\"{}\"}}",
            self.enabled,
            self.stop_level,
            self.resume_level,
            self.cut_mode.as_str(),
            self.temp_protect,
            self.max_temp_c,
            self.resume_temp_c,
            self.max_voltage_mv,
            json_escape(&self.switch),
            json_escape(&self.custom_switch_path),
            json_escape(&self.custom_enable_val),
            json_escape(&self.custom_disable_val),
            self.force_charge_once,
            self.manual_bypass,
            self.poll_interval_sec,
            json_escape(&self.log_level),
        )
    }
}

pub fn validate_custom_kernel_path(path: &str) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("custom_switch_path cannot be empty when switch=custom".to_string());
    }
    if !(trimmed.starts_with("/sys/") || trimmed.starts_with("/proc/")) {
        return Err(format!(
            "custom_switch_path '{}' must start with /sys/ or /proc/",
            trimmed
        ));
    }
    if trimmed.split('/').any(|seg| seg == "..") || trimmed.contains('\0') {
        return Err(format!(
            "custom_switch_path '{}' contains forbidden path traversal",
            trimmed
        ));
    }
    Ok(())
}

pub fn parse_bool(s: &str) -> Result<bool, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "on" | "yes" | "enable" | "enabled" => Ok(true),
        "false" | "0" | "off" | "no" | "disable" | "disabled" => Ok(false),
        other => Err(format!("invalid boolean '{}'", other)),
    }
}
