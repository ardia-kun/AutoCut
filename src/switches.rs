use crate::battery::{read_telemetry, read_trimmed};
use crate::config::{validate_custom_kernel_path, Config, CutMode};
use crate::{json_escape, sys, EnvPaths};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct WriteStep {
    pub path: String,
    pub value: String,
}

#[derive(Debug, Clone)]
pub struct ResolvedSwitch {
    pub id: String,
    pub description: String,
    pub primary_path: String,
    pub supports_bypass: bool,
    pub suppresses_online_in_bypass: bool,
    pub suppresses_online_in_cut: bool,
    pub enable_steps: Vec<WriteStep>,
    pub bypass_steps: Vec<WriteStep>,
    pub cut_steps: Vec<WriteStep>,
}

impl ResolvedSwitch {
    pub fn suppresses_online(&self, mode: CutMode) -> bool {
        match mode {
            CutMode::Bypass => self.suppresses_online_in_bypass,
            CutMode::Cut => self.suppresses_online_in_cut,
        }
    }

    pub fn cut_steps_for(&self, mode: CutMode) -> &[WriteStep] {
        match mode {
            CutMode::Bypass => &self.bypass_steps,
            CutMode::Cut => &self.cut_steps,
        }
    }

    pub fn apply_enable(&self, paths: &EnvPaths) -> Result<(), String> {
        for step in &self.enable_steps {
            let resolved = paths.resolve_sys_path(&step.path);
            if resolved.exists() {
                write_kernel_node(&resolved, &step.value)?;
            }
        }
        Ok(())
    }

    pub fn apply_cut(&self, paths: &EnvPaths, mode: CutMode) -> Result<(), String> {
        // Capture current limit before zeroing when using mtk_current_limit_zero
        if self.id == "mtk_current_limit_zero" {
            ensure_orig_current_saved(paths, &self.primary_path);
        }
        for step in self.cut_steps_for(mode) {
            let resolved = paths.resolve_sys_path(&step.path);
            if resolved.exists() {
                write_kernel_node(&resolved, &step.value)?;
            }
        }
        Ok(())
    }

    pub fn read_is_cut_applied(&self, paths: &EnvPaths, mode: CutMode) -> Option<bool> {
        let steps = self.cut_steps_for(mode);
        if steps.is_empty() {
            return None;
        }
        let mut checked_any = false;
        for step in steps {
            let resolved = paths.resolve_sys_path(&step.path);
            if !resolved.exists() {
                continue;
            }
            let current = read_trimmed(&resolved)?;
            checked_any = true;
            if !tokens_equal(&current, &step.value) {
                return Some(false);
            }
        }
        if checked_any {
            Some(true)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProbeResult {
    pub id: String,
    pub description: String,
    pub primary_path: String,
    pub exists: bool,
    pub writable: bool,
    pub current_value: Option<String>,
    pub supports_bypass: bool,
    pub selected_by_auto: bool,
}

impl ProbeResult {
    pub fn to_json(&self) -> String {
        let val_json = match &self.current_value {
            Some(v) => format!("\"{}\"", json_escape(v)),
            None => "null".to_string(),
        };
        format!(
            "{{\"id\":\"{}\",\"description\":\"{}\",\"primary_path\":\"{}\",\
             \"exists\":{},\"writable\":{},\"current_value\":{},\
             \"supports_bypass\":{},\"selected_by_auto\":{}}}",
            json_escape(&self.id),
            json_escape(&self.description),
            json_escape(&self.primary_path),
            self.exists,
            self.writable,
            val_json,
            self.supports_bypass,
            self.selected_by_auto,
        )
    }
}

#[derive(Debug, Clone)]
pub enum SwitchTestOutcome {
    WorkingBypass,
    WorkingCut,
    NoEffect,
    Error(String),
}

impl SwitchTestOutcome {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::WorkingBypass => "working_bypass",
            Self::WorkingCut => "working_cut",
            Self::NoEffect => "no_effect",
            Self::Error(_) => "error",
        }
    }

    pub fn is_working(&self) -> bool {
        matches!(self, Self::WorkingBypass | Self::WorkingCut)
    }
}

#[derive(Debug, Clone)]
pub struct SwitchTestResult {
    pub id: String,
    pub primary_path: String,
    pub baseline_status: String,
    pub baseline_current_ma: i32,
    pub post_status: String,
    pub post_current_ma: i32,
    pub post_charger_online: bool,
    pub outcome: SwitchTestOutcome,
}

impl SwitchTestResult {
    pub fn to_json(&self) -> String {
        let err_str = match &self.outcome {
            SwitchTestOutcome::Error(e) => format!("\"{}\"", json_escape(e)),
            _ => "null".to_string(),
        };
        format!(
            "{{\"id\":\"{}\",\"primary_path\":\"{}\",\"baseline_status\":\"{}\",\
             \"baseline_current_ma\":{},\"post_status\":\"{}\",\"post_current_ma\":{},\
             \"post_charger_online\":{},\"outcome\":\"{}\",\"error\":{}}}",
            json_escape(&self.id),
            json_escape(&self.primary_path),
            json_escape(&self.baseline_status),
            self.baseline_current_ma,
            json_escape(&self.post_status),
            self.post_current_ma,
            self.post_charger_online,
            self.outcome.as_str(),
            err_str,
        )
    }
}

pub const SWITCH_ORDER: &[&str] = &[
    "mtk_bypass_charger",
    "mtk_current_cmd",
    "battery_input_suspend",
    "battery_charging_enabled",
    "battery_mmi_charging_enable",
    "mtk_master_charge_control",
    "mtk_disable_charger",
    "battery_charge_disable",
    "mtk_charger_enable",
    "battery_charger_enable",
    "battery_slate_mode",
    "mtk_current_limit_zero",
];

fn build_known_switch(id: &str, paths: &EnvPaths) -> Option<ResolvedSwitch> {
    match id {
        "mtk_bypass_charger" => Some(ResolvedSwitch {
            id: id.to_string(),
            description: "MediaTek dedicated hardware bypass switch".to_string(),
            primary_path: "/sys/devices/platform/charger/bypass_charger".to_string(),
            supports_bypass: true,
            suppresses_online_in_bypass: false,
            suppresses_online_in_cut: false,
            enable_steps: vec![step("/sys/devices/platform/charger/bypass_charger", "0")],
            bypass_steps: vec![step("/sys/devices/platform/charger/bypass_charger", "1")],
            cut_steps: vec![step("/sys/devices/platform/charger/bypass_charger", "1")],
        }),
        "mtk_current_cmd" => {
            let pp_path = "/proc/mtk_battery_cmd/en_power_path";
            let has_pp = paths.resolve_sys_path(pp_path).exists();
            let mut enable_steps = Vec::new();
            if has_pp {
                enable_steps.push(step(pp_path, "1"));
            }
            enable_steps.push(step("/proc/mtk_battery_cmd/current_cmd", "0 0"));

            let mut bypass_steps = vec![step("/proc/mtk_battery_cmd/current_cmd", "0 1")];
            if has_pp {
                bypass_steps.push(step(pp_path, "1"));
            }

            let mut cut_steps = vec![step("/proc/mtk_battery_cmd/current_cmd", "0 1")];
            if has_pp {
                cut_steps.push(step(pp_path, "0"));
            }

            Some(ResolvedSwitch {
                id: id.to_string(),
                description: "MediaTek mtk_charger proc interface (current_cmd + en_power_path)"
                    .to_string(),
                primary_path: "/proc/mtk_battery_cmd/current_cmd".to_string(),
                supports_bypass: true,
                suppresses_online_in_bypass: false,
                suppresses_online_in_cut: has_pp,
                enable_steps,
                bypass_steps,
                cut_steps,
            })
        }
        "battery_input_suspend" => Some(ResolvedSwitch {
            id: id.to_string(),
            description: "Standard power_supply battery input_suspend".to_string(),
            primary_path: "/sys/class/power_supply/battery/input_suspend".to_string(),
            supports_bypass: false,
            suppresses_online_in_bypass: true,
            suppresses_online_in_cut: true,
            enable_steps: vec![step("/sys/class/power_supply/battery/input_suspend", "0")],
            bypass_steps: vec![step("/sys/class/power_supply/battery/input_suspend", "1")],
            cut_steps: vec![step("/sys/class/power_supply/battery/input_suspend", "1")],
        }),
        "battery_charging_enabled" => Some(ResolvedSwitch {
            id: id.to_string(),
            description: "Power supply battery charging_enabled".to_string(),
            primary_path: "/sys/class/power_supply/battery/charging_enabled".to_string(),
            supports_bypass: true,
            suppresses_online_in_bypass: false,
            suppresses_online_in_cut: false,
            enable_steps: vec![step("/sys/class/power_supply/battery/charging_enabled", "1")],
            bypass_steps: vec![step("/sys/class/power_supply/battery/charging_enabled", "0")],
            cut_steps: vec![step("/sys/class/power_supply/battery/charging_enabled", "0")],
        }),
        "battery_mmi_charging_enable" => Some(ResolvedSwitch {
            id: id.to_string(),
            description: "MMI / GKI battery charging enable node".to_string(),
            primary_path: "/sys/class/power_supply/battery/mmi_charging_enable".to_string(),
            supports_bypass: true,
            suppresses_online_in_bypass: false,
            suppresses_online_in_cut: false,
            enable_steps: vec![step(
                "/sys/class/power_supply/battery/mmi_charging_enable",
                "1",
            )],
            bypass_steps: vec![step(
                "/sys/class/power_supply/battery/mmi_charging_enable",
                "0",
            )],
            cut_steps: vec![step(
                "/sys/class/power_supply/battery/mmi_charging_enable",
                "0",
            )],
        }),
        "mtk_master_charge_control" => Some(ResolvedSwitch {
            id: id.to_string(),
            description: "MediaTek mtk-master-charger charge_control_limit".to_string(),
            primary_path: "/sys/class/power_supply/mtk-master-charger/charge_control_limit"
                .to_string(),
            supports_bypass: false,
            suppresses_online_in_bypass: true,
            suppresses_online_in_cut: true,
            enable_steps: vec![step(
                "/sys/class/power_supply/mtk-master-charger/charge_control_limit",
                "0",
            )],
            bypass_steps: vec![step(
                "/sys/class/power_supply/mtk-master-charger/charge_control_limit",
                "1",
            )],
            cut_steps: vec![step(
                "/sys/class/power_supply/mtk-master-charger/charge_control_limit",
                "1",
            )],
        }),
        "mtk_disable_charger" => Some(ResolvedSwitch {
            id: id.to_string(),
            description: "MediaTek mt-battery disable_charger platform node".to_string(),
            primary_path: "/sys/devices/platform/mt-battery/disable_charger".to_string(),
            supports_bypass: true,
            suppresses_online_in_bypass: false,
            suppresses_online_in_cut: false,
            enable_steps: vec![step(
                "/sys/devices/platform/mt-battery/disable_charger",
                "0",
            )],
            bypass_steps: vec![step(
                "/sys/devices/platform/mt-battery/disable_charger",
                "1",
            )],
            cut_steps: vec![step(
                "/sys/devices/platform/mt-battery/disable_charger",
                "1",
            )],
        }),
        "battery_charge_disable" => Some(ResolvedSwitch {
            id: id.to_string(),
            description: "Power supply battery charge_disable".to_string(),
            primary_path: "/sys/class/power_supply/battery/charge_disable".to_string(),
            supports_bypass: true,
            suppresses_online_in_bypass: false,
            suppresses_online_in_cut: false,
            enable_steps: vec![step("/sys/class/power_supply/battery/charge_disable", "0")],
            bypass_steps: vec![step("/sys/class/power_supply/battery/charge_disable", "1")],
            cut_steps: vec![step("/sys/class/power_supply/battery/charge_disable", "1")],
        }),
        "mtk_charger_enable" => Some(ResolvedSwitch {
            id: id.to_string(),
            description: "MediaTek platform battery ChargerEnable".to_string(),
            primary_path: "/sys/devices/platform/battery/ChargerEnable".to_string(),
            supports_bypass: true,
            suppresses_online_in_bypass: false,
            suppresses_online_in_cut: false,
            enable_steps: vec![step("/sys/devices/platform/battery/ChargerEnable", "1")],
            bypass_steps: vec![step("/sys/devices/platform/battery/ChargerEnable", "0")],
            cut_steps: vec![step("/sys/devices/platform/battery/ChargerEnable", "0")],
        }),
        "battery_charger_enable" => Some(ResolvedSwitch {
            id: id.to_string(),
            description: "Power supply battery ChargerEnable".to_string(),
            primary_path: "/sys/class/power_supply/battery/ChargerEnable".to_string(),
            supports_bypass: true,
            suppresses_online_in_bypass: false,
            suppresses_online_in_cut: false,
            enable_steps: vec![step("/sys/class/power_supply/battery/ChargerEnable", "1")],
            bypass_steps: vec![step("/sys/class/power_supply/battery/ChargerEnable", "0")],
            cut_steps: vec![step("/sys/class/power_supply/battery/ChargerEnable", "0")],
        }),
        "battery_slate_mode" => Some(ResolvedSwitch {
            id: id.to_string(),
            description: "Power supply battery batt_slate_mode".to_string(),
            primary_path: "/sys/class/power_supply/battery/batt_slate_mode".to_string(),
            supports_bypass: false,
            suppresses_online_in_bypass: true,
            suppresses_online_in_cut: true,
            enable_steps: vec![step("/sys/class/power_supply/battery/batt_slate_mode", "0")],
            bypass_steps: vec![step("/sys/class/power_supply/battery/batt_slate_mode", "1")],
            cut_steps: vec![step("/sys/class/power_supply/battery/batt_slate_mode", "1")],
        }),
        "mtk_current_limit_zero" => {
            let mtk_path = "/sys/class/power_supply/mtk-master-charger/constant_charge_current_max";
            let bat_path = "/sys/class/power_supply/battery/constant_charge_current_max";
            let chosen = if paths.resolve_sys_path(mtk_path).exists() {
                mtk_path
            } else {
                bat_path
            };
            let restore_val = read_orig_current_or_live(paths, chosen);
            Some(ResolvedSwitch {
                id: id.to_string(),
                description: "Fallback current throttle (constant_charge_current_max = 0)"
                    .to_string(),
                primary_path: chosen.to_string(),
                supports_bypass: true,
                suppresses_online_in_bypass: false,
                suppresses_online_in_cut: false,
                enable_steps: vec![step(chosen, &restore_val)],
                bypass_steps: vec![step(chosen, "0")],
                cut_steps: vec![step(chosen, "0")],
            })
        }
        _ => None,
    }
}

fn build_custom_switch(config: &Config) -> Result<ResolvedSwitch, String> {
    validate_custom_kernel_path(&config.custom_switch_path)?;
    let p = config.custom_switch_path.trim().to_string();
    Ok(ResolvedSwitch {
        id: "custom".to_string(),
        description: format!("Custom kernel node ({})", p),
        primary_path: p.clone(),
        supports_bypass: false,
        suppresses_online_in_bypass: false,
        suppresses_online_in_cut: false,
        enable_steps: vec![step(&p, config.custom_enable_val.trim())],
        bypass_steps: vec![step(&p, config.custom_disable_val.trim())],
        cut_steps: vec![step(&p, config.custom_disable_val.trim())],
    })
}

pub fn resolve_switch(paths: &EnvPaths, config: &Config) -> Option<ResolvedSwitch> {
    if config.switch == "custom" {
        if let Ok(sw) = build_custom_switch(config) {
            if paths.resolve_sys_path(&sw.primary_path).exists() {
                return Some(sw);
            }
        }
        return None;
    }

    if config.switch != "auto" {
        if let Some(sw) = build_known_switch(&config.switch, paths) {
            if paths.resolve_sys_path(&sw.primary_path).exists() {
                return Some(sw);
            }
        }
        return None;
    }

    // Auto selection: highest priority existing & writable switch
    let mut first_existing: Option<ResolvedSwitch> = None;
    for &id in SWITCH_ORDER {
        if let Some(sw) = build_known_switch(id, paths) {
            let resolved = paths.resolve_sys_path(&sw.primary_path);
            if resolved.exists() {
                if is_node_writable(&resolved) {
                    return Some(sw);
                }
                if first_existing.is_none() {
                    first_existing = Some(sw);
                }
            }
        }
    }
    first_existing
}

pub fn probe_switches(paths: &EnvPaths, config: &Config) -> Vec<ProbeResult> {
    let auto_selected = resolve_switch(
        paths,
        &Config {
            switch: "auto".to_string(),
            ..config.clone()
        },
    )
    .map(|s| s.id);

    let mut results = Vec::new();
    for &id in SWITCH_ORDER {
        if let Some(sw) = build_known_switch(id, paths) {
            let resolved = paths.resolve_sys_path(&sw.primary_path);
            let exists = resolved.exists();
            let writable = if exists {
                is_node_writable(&resolved)
            } else {
                false
            };
            let current_value = if exists {
                read_trimmed(&resolved)
            } else {
                None
            };
            results.push(ProbeResult {
                id: sw.id.clone(),
                description: sw.description,
                primary_path: sw.primary_path,
                exists,
                writable,
                current_value,
                supports_bypass: sw.supports_bypass,
                selected_by_auto: auto_selected.as_deref() == Some(id),
            });
        }
    }

    if config.switch == "custom" || !config.custom_switch_path.trim().is_empty() {
        if let Ok(sw) = build_custom_switch(config) {
            let resolved = paths.resolve_sys_path(&sw.primary_path);
            let exists = resolved.exists();
            let writable = if exists {
                is_node_writable(&resolved)
            } else {
                false
            };
            let current_value = if exists {
                read_trimmed(&resolved)
            } else {
                None
            };
            results.push(ProbeResult {
                id: "custom".to_string(),
                description: sw.description,
                primary_path: sw.primary_path,
                exists,
                writable,
                current_value,
                supports_bypass: false,
                selected_by_auto: false,
            });
        }
    }

    results
}

pub fn test_switches(
    paths: &EnvPaths,
    config: &Config,
    wait_ms: u64,
) -> Result<Vec<SwitchTestResult>, String> {
    let base = read_telemetry(paths)?;
    if !base.is_plugged {
        return Err("Charger must be plugged in to run live switch tests".to_string());
    }

    let mut candidates: Vec<ResolvedSwitch> = Vec::new();
    for &id in SWITCH_ORDER {
        if let Some(sw) = build_known_switch(id, paths) {
            if paths.resolve_sys_path(&sw.primary_path).exists() {
                candidates.push(sw);
            }
        }
    }
    if !config.custom_switch_path.trim().is_empty() {
        if let Ok(sw) = build_custom_switch(config) {
            if paths.resolve_sys_path(&sw.primary_path).exists() {
                candidates.push(sw);
            }
        }
    }

    let mut out = Vec::with_capacity(candidates.len());
    for sw in candidates {
        let pre = read_telemetry(paths).unwrap_or_else(|_| base.clone());
        let mode = if sw.supports_bypass {
            CutMode::Bypass
        } else {
            CutMode::Cut
        };
        let cut_res = sw.apply_cut(paths, mode);
        if let Err(err) = cut_res {
            let _ = sw.apply_enable(paths);
            out.push(SwitchTestResult {
                id: sw.id,
                primary_path: sw.primary_path,
                baseline_status: pre.status,
                baseline_current_ma: pre.current_ma,
                post_status: "Unknown".to_string(),
                post_current_ma: pre.current_ma,
                post_charger_online: pre.charger_online,
                outcome: SwitchTestOutcome::Error(err),
            });
            continue;
        }

        if wait_ms > 0 {
            thread::sleep(Duration::from_millis(wait_ms));
        }

        let post = read_telemetry(paths);
        // ALWAYS restore charging immediately!
        let _ = sw.apply_enable(paths);

        match post {
            Ok(p) => {
                let stopped = p.status != "Charging"
                    || (pre.current_ma.abs() > 100 && p.current_ma.abs() <= 50)
                    || (pre.current_ma.abs() > 200
                        && p.current_ma.abs() * 4 < pre.current_ma.abs());

                let outcome = if stopped {
                    if p.charger_online {
                        SwitchTestOutcome::WorkingBypass
                    } else {
                        SwitchTestOutcome::WorkingCut
                    }
                } else {
                    SwitchTestOutcome::NoEffect
                };

                out.push(SwitchTestResult {
                    id: sw.id,
                    primary_path: sw.primary_path,
                    baseline_status: pre.status,
                    baseline_current_ma: pre.current_ma,
                    post_status: p.status,
                    post_current_ma: p.current_ma,
                    post_charger_online: p.charger_online,
                    outcome,
                });
            }
            Err(e) => {
                out.push(SwitchTestResult {
                    id: sw.id,
                    primary_path: sw.primary_path,
                    baseline_status: pre.status,
                    baseline_current_ma: pre.current_ma,
                    post_status: "Error".to_string(),
                    post_current_ma: 0,
                    post_charger_online: false,
                    outcome: SwitchTestOutcome::Error(e),
                });
            }
        }

        // Short settle between switches
        if wait_ms > 0 {
            thread::sleep(Duration::from_millis((wait_ms / 4).min(300)));
        }
    }

    Ok(out)
}

fn step(path: &str, value: &str) -> WriteStep {
    WriteStep {
        path: path.to_string(),
        value: value.to_string(),
    }
}

fn is_node_writable(path: &Path) -> bool {
    if OpenOptions::new().write(true).open(path).is_ok() {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(path) {
            return (meta.permissions().mode() & 0o200) != 0;
        }
    }
    false
}

fn write_kernel_node(path: &Path, value: &str) -> Result<(), String> {
    let write_once = |p: &Path, v: &str| -> io::Result<()> {
        let mut f = OpenOptions::new().write(true).open(p)?;
        f.write_all(v.as_bytes())?;
        Ok(())
    };

    match write_once(path, value) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            let _ = sys::chmod_path(path, 0o644);
            write_once(path, value)
                .map_err(|e2| format!("failed to write '{}' to {}: {}", value, path.display(), e2))
        }
        Err(e) => Err(format!(
            "failed to write '{}' to {}: {}",
            value,
            path.display(),
            e
        )),
    }
}

fn ensure_orig_current_saved(paths: &EnvPaths, sys_node: &str) {
    let save_file = paths.data_dir.join("orig_current_max");
    if save_file.exists() {
        return;
    }
    let resolved = paths.resolve_sys_path(sys_node);
    if let Some(cur) = read_trimmed(&resolved) {
        if let Ok(v) = cur.parse::<i64>() {
            if v > 0 {
                let _ = fs::create_dir_all(&paths.data_dir);
                let _ = fs::write(&save_file, format!("{}\n", v));
            }
        }
    }
}

fn read_orig_current_or_live(paths: &EnvPaths, sys_node: &str) -> String {
    let save_file = paths.data_dir.join("orig_current_max");
    if let Some(saved) = read_trimmed(&save_file) {
        if let Ok(v) = saved.parse::<i64>() {
            if v > 0 {
                return v.to_string();
            }
        }
    }
    let resolved = paths.resolve_sys_path(sys_node);
    if let Some(cur) = read_trimmed(&resolved) {
        if let Ok(v) = cur.parse::<i64>() {
            if v > 0 {
                return v.to_string();
            }
        }
    }
    "3000000".to_string()
}

fn tokens_equal(a: &str, b: &str) -> bool {
    let mut it_a = a.split_whitespace();
    let mut it_b = b.split_whitespace();
    loop {
        match (it_a.next(), it_b.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) if x == y => continue,
            _ => return false,
        }
    }
}
