use crate::battery::{read_telemetry, BatteryTelemetry};
use crate::config::{Config, CutMode};
use crate::logging::{current_epoch_secs, LogLevel, Logger};
use crate::switches::{resolve_switch, ResolvedSwitch};
use crate::sys::{DirWatcher, PidLock, PollFd, SignalPipe, UeventSocket, POLLIN};
use crate::{json_escape, read_device_props, EnvPaths};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CutReason {
    None,
    CapacityLimit,
    ThermalLimit,
    VoltageLimit,
    ManualBypass,
}

impl CutReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::CapacityLimit => "capacity_limit",
            Self::ThermalLimit => "thermal_limit",
            Self::VoltageLimit => "voltage_limit",
            Self::ManualBypass => "manual_bypass",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim() {
            "capacity_limit" => Self::CapacityLimit,
            "thermal_limit" => Self::ThermalLimit,
            "voltage_limit" => Self::VoltageLimit,
            "manual_bypass" => Self::ManualBypass,
            _ => Self::None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DaemonState {
    pub cut_active: bool,
    pub cut_reason: CutReason,
    pub last_plugged: bool,
    pub active_switch_id: Option<String>,
    pub active_switch_supports_bypass: bool,
    pub enforce_count: u64,
    pub device_model: String,
    pub hardware: String,
}

impl DaemonState {
    pub fn new(device_model: String, hardware: String) -> Self {
        Self {
            cut_active: false,
            cut_reason: CutReason::None,
            last_plugged: false,
            active_switch_id: None,
            active_switch_supports_bypass: false,
            enforce_count: 0,
            device_model,
            hardware,
        }
    }

    pub fn step(
        &mut self,
        paths: &EnvPaths,
        config: &mut Config,
        logger: &Logger,
        daemon_running: bool,
        pid: u32,
    ) -> Result<(), String> {
        let telemetry = read_telemetry(paths)?;
        let sw_opt = resolve_switch(paths, config);

        self.active_switch_id = sw_opt.as_ref().map(|s| s.id.clone());
        self.active_switch_supports_bypass = sw_opt.as_ref().map_or(false, |s| s.supports_bypass);

        let suppresses_online = sw_opt
            .as_ref()
            .map_or(false, |s| s.suppresses_online(config.cut_mode));

        let plugged = if self.cut_active && suppresses_online {
            if telemetry.has_vbus_sensor {
                telemetry.charger_online || telemetry.vbus_mv.map_or(false, |v| v >= 3500)
            } else {
                // Keep latched while cut is active and switch hides usb/online without VBUS sensor
                true
            }
        } else {
            telemetry.is_plugged
        };

        let unplug_transition = self.last_plugged && !plugged;
        if unplug_transition {
            logger.info("Charger unplugged");
            if config.force_charge_once || config.manual_bypass {
                config.force_charge_once = false;
                config.manual_bypass = false;
                if let Err(e) = config.save_atomic(&paths.config_path()) {
                    logger.warn(&format!("Failed to auto-reset temporary flags on unplug: {}", e));
                } else {
                    logger.info("Auto-reset force_charge_once and manual_bypass on unplug");
                }
            }
        }

        let (desired_cut, desired_reason) = self.compute_desired_state(&telemetry, config, plugged);

        if let Some(ref sw) = sw_opt {
            self.apply_switch_transition(
                paths,
                sw,
                config.cut_mode,
                &telemetry,
                desired_cut,
                desired_reason,
                unplug_transition,
                logger,
            );
        } else if desired_cut && !self.cut_active {
            logger.warn("Cut condition met but no working charging switch was detected");
        }

        self.cut_active = desired_cut;
        self.cut_reason = desired_reason;
        self.last_plugged = plugged;

        let status_json = render_status_json(
            daemon_running,
            pid,
            self.cut_active,
            self.cut_reason,
            self.active_switch_id.as_deref(),
            self.active_switch_supports_bypass,
            self.enforce_count,
            &self.device_model,
            &self.hardware,
            &telemetry,
            config,
        );
        if let Err(e) = write_atomic_file(&paths.status_path(), &status_json) {
            logger.warn(&format!("Failed to write status.json: {}", e));
        }

        Ok(())
    }

    fn compute_desired_state(
        &self,
        telemetry: &BatteryTelemetry,
        config: &Config,
        plugged: bool,
    ) -> (bool, CutReason) {
        if !plugged {
            return (false, CutReason::None);
        }
        if !config.enabled {
            return (false, CutReason::None);
        }

        if config.force_charge_once {
            if config.temp_protect && self.thermal_should_cut(telemetry.temp_c, config) {
                return (true, CutReason::ThermalLimit);
            }
            return (false, CutReason::None);
        }

        // Priority 1: Thermal Guard
        if config.temp_protect && self.thermal_should_cut(telemetry.temp_c, config) {
            return (true, CutReason::ThermalLimit);
        }

        // Priority 2: Manual Bypass (Gaming Mode)
        if config.manual_bypass {
            return (true, CutReason::ManualBypass);
        }

        // Priority 3: Voltage Ceiling
        if config.max_voltage_mv > 0 {
            let max_mv = config.max_voltage_mv as i32;
            if telemetry.voltage_mv >= max_mv
                || (self.cut_active
                    && self.cut_reason == CutReason::VoltageLimit
                    && telemetry.voltage_mv > max_mv - 80)
            {
                return (true, CutReason::VoltageLimit);
            }
        }

        // Priority 4: Capacity Limit with Hysteresis
        if telemetry.capacity >= config.stop_level
            || (self.cut_active
                && self.cut_reason == CutReason::CapacityLimit
                && telemetry.capacity > config.resume_level)
        {
            return (true, CutReason::CapacityLimit);
        }

        (false, CutReason::None)
    }

    fn thermal_should_cut(&self, temp_c: f32, config: &Config) -> bool {
        temp_c >= config.max_temp_c
            || (self.cut_active
                && self.cut_reason == CutReason::ThermalLimit
                && temp_c > config.resume_temp_c)
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_switch_transition(
        &mut self,
        paths: &EnvPaths,
        sw: &ResolvedSwitch,
        cut_mode: CutMode,
        telemetry: &BatteryTelemetry,
        desired_cut: bool,
        desired_reason: CutReason,
        unplug_transition: bool,
        logger: &Logger,
    ) {
        if desired_cut {
            let transitioning = !self.cut_active;
            let still_charging = self.cut_active && telemetry.status == "Charging";
            let node_reverted = self.cut_active
                && sw.read_is_cut_applied(paths, cut_mode) == Some(false);

            if transitioning || still_charging || node_reverted {
                if !transitioning {
                    self.enforce_count += 1;
                    logger.debug(&format!(
                        "Re-asserting cut #{} on '{}' (status={}, node_reverted={})",
                        self.enforce_count, sw.id, telemetry.status, node_reverted
                    ));
                } else {
                    logger.info(&format!(
                        "Applying {} cut (reason={}, cap={}%, temp={:.1}C, volt={}mV, switch={})",
                        cut_mode.as_str(),
                        desired_reason.as_str(),
                        telemetry.capacity,
                        telemetry.temp_c,
                        telemetry.voltage_mv,
                        sw.id
                    ));
                }

                if let Err(e) = sw.apply_cut(paths, cut_mode) {
                    logger.error(&format!("Failed to apply cut via '{}': {}", sw.id, e));
                }
            }
        } else if self.cut_active || unplug_transition {
            logger.info(&format!(
                "Restoring charging (cap={}%, temp={:.1}C, switch={})",
                telemetry.capacity, telemetry.temp_c, sw.id
            ));
            if let Err(e) = sw.apply_enable(paths) {
                logger.error(&format!("Failed to restore charging via '{}': {}", sw.id, e));
            }
        }
    }
}

pub fn run_daemon(paths: &EnvPaths) -> Result<(), String> {
    fs::create_dir_all(&paths.data_dir)
        .map_err(|e| format!("failed to create data dir {}: {}", paths.data_dir.display(), e))?;

    let _pid_lock = PidLock::acquire(&paths.pid_path())?;
    let sig_pipe = SignalPipe::install()
        .map_err(|e| format!("failed to install signal handlers: {}", e))?;

    let mut config = Config::load_or_create(&paths.config_path())?;
    let logger = Logger::new(paths.log_path(), LogLevel::parse(&config.log_level));
    let (model, hw) = read_device_props();
    let pid = std::process::id();

    logger.info(&format!(
        "autocutd v{} started (pid={}, model={}, hw={}, stop={}%, resume={}%, mode={})",
        crate::VERSION,
        pid,
        model,
        hw,
        config.stop_level,
        config.resume_level,
        config.cut_mode.as_str()
    ));

    let uevent = UeventSocket::open();
    if uevent.is_none() {
        logger.debug("NETLINK_KOBJECT_UEVENT unavailable; using timed polling + inotify");
    }
    let dir_watcher = DirWatcher::watch(&paths.data_dir);
    if dir_watcher.is_none() {
        logger.warn("inotify directory watch unavailable; config reloads will rely on signal/poll");
    }

    let mut state = DaemonState::new(model.clone(), hw.clone());
    if let Err(e) = state.step(paths, &mut config, &logger, true, pid) {
        logger.warn(&format!("Initial telemetry evaluation skipped: {}", e));
    }

    loop {
        let timeout_ms: i32 = if state.last_plugged || state.cut_active {
            (config.poll_interval_sec.clamp(2, 120) * 1000) as i32
        } else {
            60_000
        };

        let mut fds = Vec::with_capacity(3);
        let sig_idx = 0usize;
        fds.push(PollFd {
            fd: sig_pipe.raw_fd(),
            events: POLLIN,
            revents: 0,
        });

        let dir_idx = dir_watcher.as_ref().map(|w| {
            let idx = fds.len();
            fds.push(PollFd {
                fd: w.raw_fd(),
                events: POLLIN,
                revents: 0,
            });
            idx
        });

        let uevent_idx = uevent.as_ref().map(|u| {
            let idx = fds.len();
            fds.push(PollFd {
                fd: u.raw_fd(),
                events: POLLIN,
                revents: 0,
            });
            idx
        });

        match crate::sys::poll_fds(&mut fds, timeout_ms) {
            Ok(_) => {}
            Err(e) => {
                logger.error(&format!("poll() error: {}", e));
                break;
            }
        }

        let mut should_eval = false;
        let mut should_reload = false;

        if fds[sig_idx].revents != 0 {
            let sigs = sig_pipe.drain_signals();
            if sigs.terminate {
                logger.info("Termination signal received; shutting down");
                break;
            }
            if sigs.reload {
                should_reload = true;
                should_eval = true;
            }
        }

        if let Some(idx) = dir_idx {
            if fds[idx].revents != 0 {
                if let Some(ref w) = dir_watcher {
                    if w.drain_events() {
                        should_reload = true;
                        should_eval = true;
                    }
                }
            }
        }

        if let Some(idx) = uevent_idx {
            if fds[idx].revents != 0 {
                if let Some(ref u) = uevent {
                    if u.drain_power_supply_events() {
                        should_eval = true;
                    }
                }
            }
        }

        // Periodic timeout check
        if !should_eval && !should_reload {
            should_eval = true;
        }

        if should_reload {
            match Config::load_existing(&paths.config_path()) {
                Ok(new_cfg) => {
                    if new_cfg != config {
                        logger.set_level(LogLevel::parse(&new_cfg.log_level));
                        logger.info(&format!(
                            "Reloaded config (enabled={}, stop={}%, resume={}%, mode={}, switch={}, bypass={}, once={})",
                            new_cfg.enabled,
                            new_cfg.stop_level,
                            new_cfg.resume_level,
                            new_cfg.cut_mode.as_str(),
                            new_cfg.switch,
                            new_cfg.manual_bypass,
                            new_cfg.force_charge_once
                        ));
                        config = new_cfg;
                    }
                }
                Err(e) => {
                    logger.warn(&format!("Ignoring invalid config reload: {}", e));
                }
            }
        }

        if should_eval {
            if let Err(e) = state.step(paths, &mut config, &logger, true, pid) {
                logger.warn(&format!("Evaluation cycle error: {}", e));
            }
        }
    }

    // Guaranteed failsafe cleanup: ALWAYS re-enable charging on exit
    if let Some(sw) = resolve_switch(paths, &config) {
        if let Err(e) = sw.apply_enable(paths) {
            logger.error(&format!("Failed to restore charging on exit: {}", e));
        } else {
            logger.info(&format!("Charging restored via '{}' on daemon exit", sw.id));
        }
    }

    state.cut_active = false;
    state.cut_reason = CutReason::None;
    if let Ok(telemetry) = read_telemetry(paths) {
        let status_json = render_status_json(
            false,
            0,
            false,
            CutReason::None,
            state.active_switch_id.as_deref(),
            state.active_switch_supports_bypass,
            state.enforce_count,
            &state.device_model,
            &state.hardware,
            &telemetry,
            &config,
        );
        let _ = write_atomic_file(&paths.status_path(), &status_json);
    }

    logger.info("autocutd stopped cleanly");
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn render_status_json(
    daemon_running: bool,
    pid: u32,
    cut_active: bool,
    cut_reason: CutReason,
    active_switch: Option<&str>,
    active_switch_supports_bypass: bool,
    enforce_count: u64,
    device_model: &str,
    hardware: &str,
    telemetry: &BatteryTelemetry,
    config: &Config,
) -> String {
    let sw_json = match active_switch {
        Some(s) => format!("\"{}\"", json_escape(s)),
        None => "null".to_string(),
    };
    format!(
        "{{\"daemon_running\":{},\"pid\":{},\"timestamp\":{},\"cut_active\":{},\
         \"cut_reason\":\"{}\",\"active_switch\":{},\"active_switch_supports_bypass\":{},\
         \"enforce_count\":{},\"device_model\":\"{}\",\"hardware\":\"{}\",\
         \"battery\":{},\"config\":{}}}",
        daemon_running,
        pid,
        current_epoch_secs(),
        cut_active,
        cut_reason.as_str(),
        sw_json,
        active_switch_supports_bypass,
        enforce_count,
        json_escape(device_model),
        json_escape(hardware),
        telemetry.to_json(),
        config.to_json(),
    )
}

pub fn write_atomic_file(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create dir {}: {}", parent.display(), e))?;
    }
    let tmp = path.with_extension("json.tmp");
    {
        let mut f = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&tmp)
            .map_err(|e| format!("failed to open {}: {}", tmp.display(), e))?;
        f.write_all(content.as_bytes())
            .map_err(|e| format!("failed to write {}: {}", tmp.display(), e))?;
        let _ = f.sync_all();
    }
    fs::rename(&tmp, path)
        .map_err(|e| format!("failed to rename {}: {}", path.display(), e))?;
    Ok(())
}
