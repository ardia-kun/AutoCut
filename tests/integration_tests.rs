use autocut::battery::read_telemetry;
use autocut::config::{validate_custom_kernel_path, Config, CutMode};
use autocut::daemon::{CutReason, DaemonState};
use autocut::logging::{LogLevel, Logger};
use autocut::switches::{probe_switches, resolve_switch, test_switches};
use autocut::EnvPaths;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

struct MockMtkEnv {
    root: PathBuf,
    paths: EnvPaths,
}

impl MockMtkEnv {
    fn new(name: &str) -> Self {
        let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!(
            "autocut_test_{}_{}_{}",
            name,
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&root);
        let data_dir = root.join("data");
        let sysfs_root = root.join("sysroot");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(sysfs_root.join("sys/class/power_supply/battery")).unwrap();
        fs::create_dir_all(sysfs_root.join("sys/class/power_supply/usb")).unwrap();
        fs::create_dir_all(sysfs_root.join("sys/class/power_supply/mtk-master-charger")).unwrap();
        fs::create_dir_all(sysfs_root.join("proc/mtk_battery_cmd")).unwrap();
        fs::create_dir_all(sysfs_root.join("sys/devices/platform/charger")).unwrap();

        let env = Self {
            root,
            paths: EnvPaths::new(data_dir, sysfs_root),
        };
        env.write_sys("/sys/class/power_supply/battery/type", "Battery\n");
        env.write_sys("/sys/class/power_supply/battery/capacity", "70\n");
        env.write_sys("/sys/class/power_supply/battery/status", "Charging\n");
        env.write_sys("/sys/class/power_supply/battery/health", "Good\n");
        env.write_sys("/sys/class/power_supply/battery/temp", "350\n");
        env.write_sys("/sys/class/power_supply/battery/voltage_now", "4100000\n");
        env.write_sys("/sys/class/power_supply/battery/current_now", "2500000\n");

        env.write_sys("/sys/class/power_supply/usb/type", "USB_DCP\n");
        env.write_sys("/sys/class/power_supply/usb/online", "1\n");

        env.write_sys("/proc/mtk_battery_cmd/current_cmd", "0 0\n");
        env.write_sys("/proc/mtk_battery_cmd/en_power_path", "1\n");
        env.write_sys("/sys/class/power_supply/battery/input_suspend", "0\n");
        env.write_sys("/sys/class/power_supply/battery/charging_enabled", "1\n");
        env.write_sys(
            "/sys/class/power_supply/mtk-master-charger/charge_control_limit",
            "0\n",
        );

        env
    }

    fn write_sys(&self, abs: &str, content: &str) {
        let p = self.paths.resolve_sys_path(abs);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, content).unwrap();
    }

    fn read_sys(&self, abs: &str) -> String {
        let p = self.paths.resolve_sys_path(abs);
        fs::read_to_string(p).unwrap().trim().to_string()
    }

    fn remove_sys(&self, abs: &str) {
        let p = self.paths.resolve_sys_path(abs);
        let _ = fs::remove_file(p);
    }

    fn logger(&self) -> Logger {
        Logger::new(self.paths.log_path(), LogLevel::Debug)
    }
}

impl Drop for MockMtkEnv {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn test_auto_probing_priority() {
    let env = MockMtkEnv::new("probe_prio");
    let cfg = Config::default();

    // Initially no bypass_charger -> mtk_current_cmd wins over battery_input_suspend
    let sw1 = resolve_switch(&env.paths, &cfg).unwrap();
    assert_eq!(sw1.id, "mtk_current_cmd");

    // Add higher-priority hardware bypass_charger -> should win
    env.write_sys("/sys/devices/platform/charger/bypass_charger", "0\n");
    let sw2 = resolve_switch(&env.paths, &cfg).unwrap();
    assert_eq!(sw2.id, "mtk_bypass_charger");

    let probes = probe_switches(&env.paths, &cfg);
    let selected: Vec<_> = probes.iter().filter(|p| p.selected_by_auto).collect();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].id, "mtk_bypass_charger");

    // Remove bypass_charger and current_cmd -> battery_input_suspend wins
    env.remove_sys("/sys/devices/platform/charger/bypass_charger");
    env.remove_sys("/proc/mtk_battery_cmd/current_cmd");
    let sw3 = resolve_switch(&env.paths, &cfg).unwrap();
    assert_eq!(sw3.id, "battery_input_suspend");

    // Remove input_suspend -> battery_charging_enabled wins
    env.remove_sys("/sys/class/power_supply/battery/input_suspend");
    let sw4 = resolve_switch(&env.paths, &cfg).unwrap();
    assert_eq!(sw4.id, "battery_charging_enabled");
}

#[test]
fn test_mtk_current_cmd_bypass_cut_and_restore_order() {
    let env = MockMtkEnv::new("mtk_cmd");
    let cfg = Config::default();
    let sw = resolve_switch(&env.paths, &cfg).unwrap();
    assert_eq!(sw.id, "mtk_current_cmd");

    // Verify enable_steps ordering: en_power_path=1 FIRST, then current_cmd="0 0"
    assert_eq!(sw.enable_steps.len(), 2);
    assert_eq!(sw.enable_steps[0].path, "/proc/mtk_battery_cmd/en_power_path");
    assert_eq!(sw.enable_steps[0].value, "1");
    assert_eq!(sw.enable_steps[1].path, "/proc/mtk_battery_cmd/current_cmd");
    assert_eq!(sw.enable_steps[1].value, "0 0");

    // Bypass cut -> current_cmd="0 1", en_power_path="1"
    sw.apply_cut(&env.paths, CutMode::Bypass).unwrap();
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/current_cmd"), "0 1");
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/en_power_path"), "1");
    assert_eq!(sw.read_is_cut_applied(&env.paths, CutMode::Bypass), Some(true));

    // Full cut -> current_cmd="0 1", en_power_path="0"
    sw.apply_cut(&env.paths, CutMode::Cut).unwrap();
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/current_cmd"), "0 1");
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/en_power_path"), "0");
    assert_eq!(sw.read_is_cut_applied(&env.paths, CutMode::Cut), Some(true));

    // Restore -> en_power_path="1", current_cmd="0 0"
    sw.apply_enable(&env.paths).unwrap();
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/en_power_path"), "1");
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/current_cmd"), "0 0");
}

#[test]
fn test_hysteresis_cycle() {
    let env = MockMtkEnv::new("hysteresis");
    let mut cfg = Config::default(); // stop=80, resume=75, bypass
    let logger = env.logger();
    let mut state = DaemonState::new("ADVAN X1".into(), "mt6789".into());

    // 79% -> charging active
    env.write_sys("/sys/class/power_supply/battery/capacity", "79\n");
    state.step(&env.paths, &mut cfg, &logger, true, 1).unwrap();
    assert!(!state.cut_active);
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/current_cmd"), "0 0");

    // 80% -> cuts!
    env.write_sys("/sys/class/power_supply/battery/capacity", "80\n");
    env.write_sys("/sys/class/power_supply/battery/status", "Not charging\n");
    state.step(&env.paths, &mut cfg, &logger, true, 1).unwrap();
    assert!(state.cut_active);
    assert_eq!(state.cut_reason, CutReason::CapacityLimit);
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/current_cmd"), "0 1");
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/en_power_path"), "1");

    // 78% -> stays cut!
    env.write_sys("/sys/class/power_supply/battery/capacity", "78\n");
    state.step(&env.paths, &mut cfg, &logger, true, 1).unwrap();
    assert!(state.cut_active);
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/current_cmd"), "0 1");

    // 75% -> resumes charging!
    env.write_sys("/sys/class/power_supply/battery/capacity", "75\n");
    state.step(&env.paths, &mut cfg, &logger, true, 1).unwrap();
    assert!(!state.cut_active);
    assert_eq!(state.cut_reason, CutReason::None);
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/current_cmd"), "0 0");
}

#[test]
fn test_thermal_cutoff_and_recovery() {
    let env = MockMtkEnv::new("thermal");
    let mut cfg = Config::default(); // max_temp_c=43.0, resume_temp_c=39.0
    let logger = env.logger();
    let mut state = DaemonState::new("ADVAN X1".into(), "mt6789".into());

    // 50% capacity but 43.5C -> thermal cut!
    env.write_sys("/sys/class/power_supply/battery/capacity", "50\n");
    env.write_sys("/sys/class/power_supply/battery/temp", "435\n");
    state.step(&env.paths, &mut cfg, &logger, true, 1).unwrap();
    assert!(state.cut_active);
    assert_eq!(state.cut_reason, CutReason::ThermalLimit);
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/current_cmd"), "0 1");

    // Cools to 40.0C -> stays cut
    env.write_sys("/sys/class/power_supply/battery/status", "Not charging\n");
    env.write_sys("/sys/class/power_supply/battery/temp", "400\n");
    state.step(&env.paths, &mut cfg, &logger, true, 1).unwrap();
    assert!(state.cut_active);
    assert_eq!(state.cut_reason, CutReason::ThermalLimit);

    // Cools to 38.5C -> resumes charging
    env.write_sys("/sys/class/power_supply/battery/temp", "385\n");
    state.step(&env.paths, &mut cfg, &logger, true, 1).unwrap();
    assert!(!state.cut_active);
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/current_cmd"), "0 0");
}

#[test]
fn test_voltage_ceiling_cutoff() {
    let env = MockMtkEnv::new("voltage");
    let mut cfg = Config {
        max_voltage_mv: 4250,
        ..Config::default()
    };
    let logger = env.logger();
    let mut state = DaemonState::new("ADVAN X1".into(), "mt6789".into());

    env.write_sys("/sys/class/power_supply/battery/capacity", "60\n");
    env.write_sys("/sys/class/power_supply/battery/voltage_now", "4260000\n");
    state.step(&env.paths, &mut cfg, &logger, true, 1).unwrap();
    assert!(state.cut_active);
    assert_eq!(state.cut_reason, CutReason::VoltageLimit);
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/current_cmd"), "0 1");

    // Voltage settles well below ceiling - 80mV -> resumes
    env.write_sys("/sys/class/power_supply/battery/status", "Not charging\n");
    env.write_sys("/sys/class/power_supply/battery/voltage_now", "4150000\n");
    state.step(&env.paths, &mut cfg, &logger, true, 1).unwrap();
    assert!(!state.cut_active);
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/current_cmd"), "0 0");
}

#[test]
fn test_force_charge_once_and_unplug_reset() {
    let env = MockMtkEnv::new("once");
    let mut cfg = Config {
        force_charge_once: true,
        ..Config::default()
    };
    cfg.save_atomic(&env.paths.config_path()).unwrap();
    let logger = env.logger();
    let mut state = DaemonState::new("ADVAN X1".into(), "mt6789".into());

    // Capacity 92% >= stop 80%, should NOT cut because force_charge_once=true
    env.write_sys("/sys/class/power_supply/battery/capacity", "92\n");
    state.step(&env.paths, &mut cfg, &logger, true, 1).unwrap();
    assert!(!state.cut_active);
    assert!(state.last_plugged);
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/current_cmd"), "0 0");

    // Unplug cable -> auto-resets force_charge_once to false on disk
    env.write_sys("/sys/class/power_supply/usb/online", "0\n");
    env.write_sys("/sys/class/power_supply/battery/status", "Discharging\n");
    state.step(&env.paths, &mut cfg, &logger, true, 1).unwrap();
    assert!(!cfg.force_charge_once);
    let reloaded = Config::load_existing(&env.paths.config_path()).unwrap();
    assert!(!reloaded.force_charge_once);
}

#[test]
fn test_manual_bypass_and_unplug_reset() {
    let env = MockMtkEnv::new("manual_bypass");
    let mut cfg = Config {
        manual_bypass: true,
        ..Config::default()
    };
    cfg.save_atomic(&env.paths.config_path()).unwrap();
    let logger = env.logger();
    let mut state = DaemonState::new("ADVAN X1".into(), "mt6789".into());

    // Capacity only 40%, manual_bypass=true cuts immediately
    env.write_sys("/sys/class/power_supply/battery/capacity", "40\n");
    state.step(&env.paths, &mut cfg, &logger, true, 1).unwrap();
    assert!(state.cut_active);
    assert_eq!(state.cut_reason, CutReason::ManualBypass);
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/current_cmd"), "0 1");

    // Unplug with VBUS ADC reporting 0 mV
    env.write_sys("/sys/devices/platform/charger/ADC_Charger_Voltage", "0\n");
    env.write_sys("/sys/class/power_supply/usb/online", "0\n");
    env.write_sys("/sys/class/power_supply/battery/status", "Discharging\n");
    state.step(&env.paths, &mut cfg, &logger, true, 1).unwrap();
    assert!(!state.cut_active);
    assert!(!cfg.manual_bypass);
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/current_cmd"), "0 0");
    let reloaded = Config::load_existing(&env.paths.config_path()).unwrap();
    assert!(!reloaded.manual_bypass);
}

#[test]
fn test_mtk_reassertion_when_kernel_reverts() {
    let env = MockMtkEnv::new("reassert");
    let mut cfg = Config::default();
    let logger = env.logger();
    let mut state = DaemonState::new("ADVAN X1".into(), "mt6789".into());

    env.write_sys("/sys/class/power_supply/battery/capacity", "82\n");
    state.step(&env.paths, &mut cfg, &logger, true, 1).unwrap();
    assert!(state.cut_active);
    assert_eq!(state.enforce_count, 0);
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/current_cmd"), "0 1");

    // Kernel flips current_cmd back to 0 0 and sets status=Charging
    env.write_sys("/proc/mtk_battery_cmd/current_cmd", "0 0\n");
    env.write_sys("/sys/class/power_supply/battery/status", "Charging\n");

    state.step(&env.paths, &mut cfg, &logger, true, 1).unwrap();
    assert!(state.cut_active);
    assert_eq!(state.enforce_count, 1);
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/current_cmd"), "0 1");
}

#[test]
fn test_suppresses_online_latch_protection() {
    let env = MockMtkEnv::new("latch");
    let mut cfg = Config {
        cut_mode: CutMode::Cut,
        ..Config::default()
    };
    let logger = env.logger();
    let mut state = DaemonState::new("ADVAN X1".into(), "mt6789".into());

    // Note: No VBUS sensor in this test; when en_power_path=0 happens, usb/online drops to 0.
    env.write_sys("/sys/class/power_supply/battery/capacity", "82\n");
    state.step(&env.paths, &mut cfg, &logger, true, 1).unwrap();
    assert!(state.cut_active);
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/en_power_path"), "0");

    // Simulate PMIC dropping usb/online=0 and status="Not charging" because power_path is 0
    env.write_sys("/sys/class/power_supply/usb/online", "0\n");
    env.write_sys("/sys/class/power_supply/battery/status", "Not charging\n");
    env.write_sys("/sys/class/power_supply/battery/capacity", "80\n");

    // Daemon MUST NOT oscillate or think cable unplugged
    state.step(&env.paths, &mut cfg, &logger, true, 1).unwrap();
    assert!(state.cut_active);
    assert!(state.last_plugged);
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/en_power_path"), "0");

    // Drops to resume_level 75% -> restores charging!
    env.write_sys("/sys/class/power_supply/battery/capacity", "75\n");
    state.step(&env.paths, &mut cfg, &logger, true, 1).unwrap();
    assert!(!state.cut_active);
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/en_power_path"), "1");
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/current_cmd"), "0 0");
}

#[test]
fn test_custom_switch_path_validation() {
    assert!(validate_custom_kernel_path("/sys/class/power_supply/battery/custom_node").is_ok());
    assert!(validate_custom_kernel_path("/proc/mtk_custom_chg").is_ok());
    assert!(validate_custom_kernel_path("/etc/passwd").is_err());
    assert!(validate_custom_kernel_path("/data/local/tmp/node").is_err());
    assert!(validate_custom_kernel_path("/sys/../etc/passwd").is_err());
    assert!(validate_custom_kernel_path("").is_err());
}

#[test]
fn test_live_daemon_process_inotify_and_sigterm() {
    let env = MockMtkEnv::new("live_daemon");
    // Start at 82% so initial stop=80% cuts, or start at 82% with stop=90% then set to 80%!
    env.write_sys("/sys/class/power_supply/battery/capacity", "82\n");
    let cfg = Config {
        stop_level: 90,
        resume_level: 85,
        ..Config::default()
    };
    cfg.save_atomic(&env.paths.config_path()).unwrap();

    let bin = env!("CARGO_BIN_EXE_autocut");
    let mut child = Command::new(bin)
        .args(["daemon", "run"])
        .env("AUTOCUT_DATA_DIR", &env.paths.data_dir)
        .env("AUTOCUT_SYSFS_ROOT", &env.paths.sysfs_root)
        .env("AUTOCUT_DEVICE_MODEL", "ADVAN X1")
        .env("AUTOCUT_HARDWARE", "mt6789")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn autocut daemon");

    // Wait for status.json & pid file
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if env.paths.status_path().exists() && env.paths.pid_path().exists() {
            let s = fs::read_to_string(env.paths.status_path()).unwrap_or_default();
            if s.contains("\"daemon_running\":true") {
                break;
            }
        }
        thread::sleep(Duration::from_millis(30));
    }

    let initial_status = fs::read_to_string(env.paths.status_path()).unwrap();
    assert!(initial_status.contains("\"daemon_running\":true"));
    assert!(initial_status.contains("\"cut_active\":false"));
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/current_cmd"), "0 0");

    // Update stop_level to 80 via CLI subprocess; inotify should trigger reload & cut at 82%!
    let set_status = Command::new(bin)
        .args(["set", "80", "75"])
        .env("AUTOCUT_DATA_DIR", &env.paths.data_dir)
        .env("AUTOCUT_SYSFS_ROOT", &env.paths.sysfs_root)
        .status()
        .expect("run autocut set");
    assert!(set_status.success());

    let cut_deadline = Instant::now() + Duration::from_secs(5);
    let mut cut_seen = false;
    while Instant::now() < cut_deadline {
        let s = fs::read_to_string(env.paths.status_path()).unwrap_or_default();
        if s.contains("\"stop_level\":80") && s.contains("\"cut_active\":true") {
            cut_seen = true;
            break;
        }
        thread::sleep(Duration::from_millis(30));
    }
    assert!(cut_seen, "Daemon did not react to config update via inotify/SIGUSR1");
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/current_cmd"), "0 1");

    // Stop daemon cleanly via CLI `daemon stop` -> sends SIGTERM & verifies exit
    let stop_status = Command::new(bin)
        .args(["daemon", "stop"])
        .env("AUTOCUT_DATA_DIR", &env.paths.data_dir)
        .env("AUTOCUT_SYSFS_ROOT", &env.paths.sysfs_root)
        .status()
        .expect("run autocut daemon stop");
    assert!(stop_status.success());

    let exit_status = child.wait().expect("wait for daemon exit");
    assert!(exit_status.success());

    // Charging MUST be restored on clean exit!
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/current_cmd"), "0 0");
    let final_status = fs::read_to_string(env.paths.status_path()).unwrap();
    assert!(final_status.contains("\"daemon_running\":false"));
    assert!(final_status.contains("\"cut_active\":false"));
}

#[test]
fn test_telemetry_and_live_switch_test_helper() {
    let env = MockMtkEnv::new("telemetry_test");
    env.write_sys("/sys/devices/platform/charger/ADC_Charger_Voltage", "5050\n");
    let tel = read_telemetry(&env.paths).unwrap();
    assert_eq!(tel.capacity, 70);
    assert_eq!(tel.voltage_mv, 4100);
    assert_eq!(tel.current_ma, 2500);
    assert_eq!(tel.vbus_mv, Some(5050));
    assert!(tel.has_vbus_sensor);
    assert!(tel.is_plugged);

    let cfg = Config::default();
    let results = test_switches(&env.paths, &cfg, 10).unwrap();
    assert!(!results.is_empty());
    // Ensure switch was restored after live test
    assert_eq!(env.read_sys("/proc/mtk_battery_cmd/current_cmd"), "0 0");
    assert!(!Path::new("/tmp/nonexistent").exists());
}
