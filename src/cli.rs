use crate::battery::{read_telemetry, read_trimmed};
use crate::config::{parse_bool, Config, CutMode};
use crate::daemon::{render_status_json, run_daemon, CutReason};
use crate::logging::tail_lines;
use crate::switches::{probe_switches, resolve_switch, test_switches};
use crate::sys::{is_daemon_running, send_signal, SIGTERM, SIGUSR1};
use crate::{json_escape, read_device_props, EnvPaths, VERSION};
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

pub fn run_cli(args: &[String], paths: &EnvPaths) -> i32 {
    if args.is_empty() {
        print_help();
        return 0;
    }

    let cmd = args[0].as_str();
    let rest = &args[1..];

    let result = match cmd {
        "status" => cmd_status(rest, paths),
        "set" => cmd_set(rest, paths),
        "config" => cmd_config(rest, paths),
        "enable" => cmd_toggle_enabled(true, paths),
        "disable" => cmd_toggle_enabled(false, paths),
        "mode" => cmd_mode(rest, paths),
        "once" => cmd_once(rest, paths),
        "bypass" => cmd_bypass(rest, paths),
        "probe" => cmd_probe(rest, paths),
        "test" => cmd_test(rest, paths),
        "daemon" => cmd_daemon(rest, paths),
        "log" => cmd_log(rest, paths),
        "reset" => cmd_reset(paths),
        "dump-sysfs" => cmd_dump_sysfs(paths),
        "version" | "-v" | "--version" => {
            println!("AutoCut Charger v{} (Advan X1 / MediaTek MT6789)", VERSION);
            Ok(())
        }
        "help" | "-h" | "--help" => {
            print_help();
            Ok(())
        }
        other => Err(format!(
            "unknown command '{}'. Run 'autocut help' for usage.",
            other
        )),
    };

    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {}", e);
            1
        }
    }
}

fn cmd_status(args: &[String], paths: &EnvPaths) -> Result<(), String> {
    let as_json = args.iter().any(|a| a == "--json");
    let config = Config::load_or_create(&paths.config_path())?;
    let telemetry = read_telemetry(paths)?;
    let running_pid = is_daemon_running(&paths.pid_path());
    let daemon_running = running_pid.is_some();
    let pid = running_pid.unwrap_or(0);

    let (mut cut_active, mut cut_reason, mut enforce_count, mut model, mut hw) = (
        false,
        CutReason::None,
        0u64,
        String::new(),
        String::new(),
    );

    if let Ok(raw_status) = fs::read_to_string(&paths.status_path()) {
        if daemon_running {
            cut_active = extract_json_bool(&raw_status, "cut_active").unwrap_or(false);
            cut_reason = extract_json_str(&raw_status, "cut_reason")
                .map(|s| CutReason::parse(&s))
                .unwrap_or(CutReason::None);
            enforce_count = extract_json_u64(&raw_status, "enforce_count").unwrap_or(0);
        }
        model = extract_json_str(&raw_status, "device_model").unwrap_or_default();
        hw = extract_json_str(&raw_status, "hardware").unwrap_or_default();
    }

    if model.is_empty() || hw.is_empty() {
        let (m, h) = read_device_props();
        if model.is_empty() {
            model = m;
        }
        if hw.is_empty() {
            hw = h;
        }
    }

    let sw = resolve_switch(paths, &config);
    let sw_id = sw.as_ref().map(|s| s.id.as_str());
    let sw_bypass = sw.as_ref().map_or(false, |s| s.supports_bypass);

    if as_json {
        println!(
            "{}",
            render_status_json(
                daemon_running,
                pid,
                cut_active,
                cut_reason,
                sw_id,
                sw_bypass,
                enforce_count,
                &model,
                &hw,
                &telemetry,
                &config,
            )
        );
        return Ok(());
    }

    println!("=== AutoCut Charger v{} (Advan X1) ===", VERSION);
    if daemon_running {
        println!("Daemon      : RUNNING (pid {})", pid);
    } else {
        println!("Daemon      : STOPPED");
    }
    println!("Device      : {} ({})", model, hw);
    println!(
        "Enabled     : {} | Mode: {}",
        config.enabled,
        config.cut_mode.as_str()
    );
    println!(
        "Limits      : Stop {}% | Resume {}%",
        config.stop_level, config.resume_level
    );
    println!(
        "Thermal     : {} (cut >= {:.1}C, resume <= {:.1}C)",
        config.temp_protect, config.max_temp_c, config.resume_temp_c
    );
    println!(
        "Voltage Cap : {}",
        if config.max_voltage_mv == 0 {
            "Off".to_string()
        } else {
            format!("{} mV", config.max_voltage_mv)
        }
    );
    println!(
        "Flags       : manual_bypass={} | force_charge_once={}",
        config.manual_bypass, config.force_charge_once
    );
    println!(
        "Switch      : {} (resolved: {}, bypass_cap: {})",
        config.switch,
        sw_id.unwrap_or("none"),
        sw_bypass
    );
    println!(
        "Cut State   : {} (reason: {}, re-asserts: {})",
        if cut_active { "CUT ACTIVE" } else { "PASSING" },
        cut_reason.as_str(),
        enforce_count
    );
    println!("--- Battery Telemetry ({}) ---", telemetry.battery_supply_name);
    println!(
        "Capacity    : {}% | Status: {} | Health: {}",
        telemetry.capacity, telemetry.status, telemetry.health
    );
    println!(
        "Temp/Volt   : {:.1} C | {} mV ({:.2} V)",
        telemetry.temp_c,
        telemetry.voltage_mv,
        telemetry.voltage_mv as f64 / 1000.0
    );
    println!(
        "Current/Pwr : {} mA | {:.2} W",
        telemetry.current_ma,
        telemetry.power_mw as f64 / 1000.0
    );
    println!(
        "Charger     : {} (plugged={}, online={}, type={}, vbus={})",
        if telemetry.is_plugged {
            "Connected"
        } else {
            "Disconnected"
        },
        telemetry.is_plugged,
        telemetry.charger_online,
        telemetry.charger_type,
        telemetry
            .vbus_mv
            .map(|v| format!("{} mV", v))
            .unwrap_or_else(|| "n/a".to_string())
    );
    Ok(())
}

fn cmd_set(args: &[String], paths: &EnvPaths) -> Result<(), String> {
    if args.is_empty() {
        return Err("usage: autocut set <STOP_LEVEL> [RESUME_LEVEL]".to_string());
    }
    let stop: u8 = args[0]
        .parse()
        .map_err(|_| format!("invalid stop_level '{}'", args[0]))?;
    let mut config = Config::load_or_create(&paths.config_path())?;
    config.stop_level = stop;

    if let Some(res_arg) = args.get(1) {
        config.resume_level = res_arg
            .parse()
            .map_err(|_| format!("invalid resume_level '{}'", res_arg))?;
    } else if config.resume_level >= config.stop_level {
        config.resume_level = config.stop_level.saturating_sub(5).max(10);
    }

    config.save_atomic(&paths.config_path())?;
    let notified = notify_daemon(paths);
    println!(
        "Updated limits: stop={}%, resume={}% (daemon notified: {})",
        config.stop_level, config.resume_level, notified
    );
    Ok(())
}

fn cmd_config(args: &[String], paths: &EnvPaths) -> Result<(), String> {
    let as_json = args.iter().any(|a| a == "--json");
    let kv_args: Vec<&String> = args.iter().filter(|a| *a != "--json").collect();
    let mut config = Config::load_or_create(&paths.config_path())?;

    if kv_args.is_empty() {
        if as_json {
            println!("{}", config.to_json());
        } else {
            print!("{}", config.serialize());
        }
        return Ok(());
    }

    for arg in kv_args {
        let Some((k, v)) = arg.split_once('=') else {
            return Err(format!("expected key=value, got '{}'", arg));
        };
        config.apply_kv(k.trim(), v.trim())?;
    }

    config.save_atomic(&paths.config_path())?;
    let notified = notify_daemon(paths);
    if as_json {
        println!("{}", config.to_json());
    } else {
        println!("Configuration saved (daemon notified: {})", notified);
    }
    Ok(())
}

fn cmd_toggle_enabled(enabled: bool, paths: &EnvPaths) -> Result<(), String> {
    let mut config = Config::load_or_create(&paths.config_path())?;
    config.enabled = enabled;
    config.save_atomic(&paths.config_path())?;
    let notified = notify_daemon(paths);

    // Failsafe: when disabling without running daemon, directly restore charging
    if !enabled && !notified {
        if let Some(sw) = resolve_switch(paths, &config) {
            let _ = sw.apply_enable(paths);
        }
    }

    println!(
        "AutoCut {} (daemon notified: {})",
        if enabled { "ENABLED" } else { "DISABLED" },
        notified
    );
    Ok(())
}

fn cmd_mode(args: &[String], paths: &EnvPaths) -> Result<(), String> {
    let Some(mode_str) = args.first() else {
        return Err("usage: autocut mode <bypass|cut>".to_string());
    };
    let mode = CutMode::parse(mode_str)?;
    let mut config = Config::load_or_create(&paths.config_path())?;
    config.cut_mode = mode;
    config.save_atomic(&paths.config_path())?;
    let notified = notify_daemon(paths);
    println!(
        "Cut mode set to '{}' (daemon notified: {})",
        mode.as_str(),
        notified
    );
    Ok(())
}

fn cmd_once(args: &[String], paths: &EnvPaths) -> Result<(), String> {
    let mut config = Config::load_or_create(&paths.config_path())?;
    let val = match args.first() {
        Some(s) => parse_bool(s)?,
        None => !config.force_charge_once,
    };
    config.force_charge_once = val;
    config.save_atomic(&paths.config_path())?;
    let notified = notify_daemon(paths);
    println!(
        "force_charge_once = {} (daemon notified: {})",
        config.force_charge_once, notified
    );
    Ok(())
}

fn cmd_bypass(args: &[String], paths: &EnvPaths) -> Result<(), String> {
    let mut config = Config::load_or_create(&paths.config_path())?;
    let val = match args.first() {
        Some(s) => parse_bool(s)?,
        None => !config.manual_bypass,
    };
    config.manual_bypass = val;
    config.save_atomic(&paths.config_path())?;
    let notified = notify_daemon(paths);
    println!(
        "manual_bypass = {} (daemon notified: {})",
        config.manual_bypass, notified
    );
    Ok(())
}

fn cmd_probe(args: &[String], paths: &EnvPaths) -> Result<(), String> {
    let as_json = args.iter().any(|a| a == "--json");
    let config = Config::load_or_create(&paths.config_path())?;
    let probes = probe_switches(paths, &config);

    if as_json {
        let items: Vec<String> = probes.iter().map(|p| p.to_json()).collect();
        println!("[{}]", items.join(","));
        return Ok(());
    }

    println!("=== Kernel Charging Switches Probe ===");
    let mut found_any = false;
    for p in probes {
        if !p.exists {
            continue;
        }
        found_any = true;
        let auto_mark = if p.selected_by_auto { " [AUTO]" } else { "" };
        println!(
            "- {}{}\n  path: {} | writable: {} | val: '{}' | bypass: {}",
            p.id,
            auto_mark,
            p.primary_path,
            p.writable,
            p.current_value.as_deref().unwrap_or("?"),
            p.supports_bypass
        );
    }
    if !found_any {
        println!("No known charging switch paths found under {}.", paths.sysfs_root.display());
    }
    Ok(())
}

fn cmd_test(args: &[String], paths: &EnvPaths) -> Result<(), String> {
    let as_json = args.iter().any(|a| a == "--json");
    let apply = args.iter().any(|a| a == "--apply");
    let wait_ms = if std::env::var_os("AUTOCUT_FAST_TEST").is_some() {
        10
    } else {
        2500
    };

    let mut config = Config::load_or_create(&paths.config_path())?;
    let results = test_switches(paths, &config, wait_ms)?;

    let best_working = results
        .iter()
        .find(|r| matches!(r.outcome, crate::switches::SwitchTestOutcome::WorkingBypass))
        .or_else(|| results.iter().find(|r| r.outcome.is_working()));

    if apply {
        if let Some(best) = best_working {
            config.switch = best.id.clone();
            config.save_atomic(&paths.config_path())?;
            let _ = notify_daemon(paths);
        }
    }

    if as_json {
        let items: Vec<String> = results.iter().map(|r| r.to_json()).collect();
        println!(
            "{{\"results\":[{}],\"recommended\":{}}}",
            items.join(","),
            best_working
                .map(|b| format!("\"{}\"", json_escape(&b.id)))
                .unwrap_or_else(|| "null".to_string())
        );
        return Ok(());
    }

    println!("=== Live Switch Test Results ===");
    for r in &results {
        println!(
            "- {} ({}) -> {} | status: {} -> {} | current: {}mA -> {}mA | online: {}",
            r.id,
            r.primary_path,
            r.outcome.as_str(),
            r.baseline_status,
            r.post_status,
            r.baseline_current_ma,
            r.post_current_ma,
            r.post_charger_online
        );
    }
    if let Some(best) = best_working {
        println!("Recommended switch: {}", best.id);
        if apply {
            println!("Applied '{}' to config.conf", best.id);
        }
    } else {
        println!("No working switch confirmed during test.");
    }
    Ok(())
}

fn cmd_daemon(args: &[String], paths: &EnvPaths) -> Result<(), String> {
    let sub = args.first().map(|s| s.as_str()).unwrap_or("status");
    match sub {
        "run" => run_daemon(paths),
        "start" => daemon_start(paths),
        "stop" => daemon_stop(paths),
        "restart" => {
            if is_daemon_running(&paths.pid_path()).is_some() {
                daemon_stop(paths)?;
            }
            daemon_start(paths)
        }
        "status" => {
            if let Some(pid) = is_daemon_running(&paths.pid_path()) {
                println!("autocutd is running (pid {})", pid);
            } else {
                println!("autocutd is stopped");
            }
            Ok(())
        }
        other => Err(format!(
            "unknown daemon subcommand '{}': expected run|start|stop|restart|status",
            other
        )),
    }
}

fn daemon_start(paths: &EnvPaths) -> Result<(), String> {
    if let Some(pid) = is_daemon_running(&paths.pid_path()) {
        println!("autocutd is already running (pid {})", pid);
        return Ok(());
    }
    let exe = std::env::current_exe()
        .map_err(|e| format!("failed to resolve current executable: {}", e))?;
    let mut child = Command::new(exe)
        .args(["daemon", "run"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to spawn autocutd: {}", e))?;

    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if let Some(pid) = is_daemon_running(&paths.pid_path()) {
            println!("autocutd started (pid {})", pid);
            return Ok(());
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!("autocutd exited prematurely with status {}", status));
        }
        thread::sleep(Duration::from_millis(50));
    }

    Err("timed out waiting for autocutd to acquire pid lock".to_string())
}

fn daemon_stop(paths: &EnvPaths) -> Result<(), String> {
    let Some(pid) = is_daemon_running(&paths.pid_path()) else {
        println!("autocutd is not running");
        return Ok(());
    };

    send_signal(pid, SIGTERM)?;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if is_daemon_running(&paths.pid_path()).is_none() {
            println!("autocutd stopped (was pid {})", pid);
            return Ok(());
        }
        thread::sleep(Duration::from_millis(50));
    }

    Err(format!(
        "timed out waiting for autocutd (pid {}) to stop",
        pid
    ))
}

fn cmd_log(args: &[String], paths: &EnvPaths) -> Result<(), String> {
    let lines_count: usize = args
        .first()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(50)
        .clamp(1, 500);
    let log_path = paths.log_path();
    if !log_path.exists() {
        println!("(no log file yet at {})", log_path.display());
        return Ok(());
    }
    let lines = tail_lines(&log_path, lines_count)
        .map_err(|e| format!("failed to read {}: {}", log_path.display(), e))?;
    for line in lines {
        println!("{}", line);
    }
    Ok(())
}

fn cmd_reset(paths: &EnvPaths) -> Result<(), String> {
    let cfg = Config::default();
    cfg.save_atomic(&paths.config_path())?;
    let notified = notify_daemon(paths);
    println!(
        "Reset configuration to Advan X1 defaults (stop=80%, resume=75%, mode=bypass, daemon notified: {})",
        notified
    );
    Ok(())
}

fn cmd_dump_sysfs(paths: &EnvPaths) -> Result<(), String> {
    let (model, hw) = read_device_props();
    println!("=== AutoCut System & Kernel Dump ===");
    println!("Model: {} | Hardware: {}", model, hw);

    let ps_dir = paths.resolve_sys_path("/sys/class/power_supply");
    println!("\n-- {} --", ps_dir.display());
    if let Ok(entries) = fs::read_dir(&ps_dir) {
        let mut names: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        names.sort();
        for dir in names {
            if !dir.is_dir() {
                continue;
            }
            println!("[{}]", dir.display());
            dump_dir_files(&dir);
        }
    } else {
        println!("(unavailable)");
    }

    for extra in [
        "/proc/mtk_battery_cmd",
        "/sys/devices/platform/charger",
        "/sys/devices/platform/mt-battery",
        "/sys/devices/platform/battery",
    ] {
        let p = paths.resolve_sys_path(extra);
        println!("\n-- {} --", p.display());
        if p.is_dir() {
            dump_dir_files(&p);
        } else {
            println!("(not present)");
        }
    }
    Ok(())
}

fn dump_dir_files(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        println!("  (unreadable)");
        return;
    };
    let mut files: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    files.sort();
    for f in files {
        let meta = match fs::symlink_metadata(&f) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if !meta.is_file() {
            continue;
        }
        let name = f.file_name().and_then(|s| s.to_str()).unwrap_or("?");
        if let Some(val) = read_trimmed(&f) {
            let preview: String = val.chars().take(80).collect();
            println!("  {} = {}", name, preview.replace('\n', " "));
        }
    }
}

fn notify_daemon(paths: &EnvPaths) -> bool {
    if let Some(pid) = is_daemon_running(&paths.pid_path()) {
        return send_signal(pid, SIGUSR1).is_ok();
    }
    false
}

fn print_help() {
    println!(
        "AutoCut Charger v{} - KernelSU Controller for Advan X1 (MT6789)\n\n\
         USAGE:\n\
           autocut <COMMAND> [ARGS]\n\n\
         COMMANDS:\n\
           status [--json]           Show live battery telemetry & AutoCut state\n\
           set <STOP> [RESUME]       Set stop (20-99) and optional resume (10-98) %\n\
           config [--json] [k=v ...] Show or update config.conf parameters\n\
           enable | disable          Enable or disable AutoCut controller\n\
           mode <bypass|cut>         Set cut mode (bypass=gaming passthrough, cut=full)\n\
           once [on|off]             Toggle or set charge-to-100% once until unplug\n\
           bypass [on|off]           Toggle or set immediate manual bypass mode\n\
           probe [--json]            Scan & display Advan X1 / MTK kernel switch nodes\n\
           test [--apply] [--json]   Live test charging switches (requires cable plugged)\n\
           daemon <run|start|stop|restart|status>\n\
                                     Manage autocutd background daemon\n\
           log [N]                   Show last N lines of autocut.log (default 50)\n\
           reset                     Reset config.conf to Advan X1 defaults\n\
           dump-sysfs                Dump power_supply and MTK charger kernel nodes\n\
           version | help            Show version or this help\n",
        VERSION
    );
}

fn extract_json_bool(json: &str, key: &str) -> Option<bool> {
    let pat = format!("\"{}\":", key);
    let idx = json.find(&pat)? + pat.len();
    let rest = json[idx..].trim_start();
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

fn extract_json_u64(json: &str, key: &str) -> Option<u64> {
    let pat = format!("\"{}\":", key);
    let idx = json.find(&pat)? + pat.len();
    let rest = json[idx..].trim_start();
    let num_str: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    num_str.parse::<u64>().ok()
}

fn extract_json_str(json: &str, key: &str) -> Option<String> {
    let pat = format!("\"{}\":\"", key);
    let idx = json.find(&pat)? + pat.len();
    let rest = &json[idx..];
    let mut out = String::new();
    let mut escaped = false;
    for ch in rest.chars() {
        if escaped {
            out.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            return Some(out);
        } else {
            out.push(ch);
        }
    }
    None
}
