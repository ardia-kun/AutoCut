use crate::{json_escape, EnvPaths};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct BatteryTelemetry {
    pub battery_supply_name: String,
    pub capacity: u8,
    pub status: String,
    pub health: String,
    pub temp_c: f32,
    pub voltage_mv: i32,
    pub current_ma: i32,
    pub power_mw: i32,
    pub charge_full_mah: Option<i32>,
    pub charge_design_mah: Option<i32>,
    pub charger_online: bool,
    pub charger_type: String,
    pub vbus_mv: Option<i32>,
    pub has_vbus_sensor: bool,
    pub is_plugged: bool,
}

impl BatteryTelemetry {
    pub fn to_json(&self) -> String {
        let vbus_str = match self.vbus_mv {
            Some(v) => v.to_string(),
            None => "null".to_string(),
        };
        let full_str = match self.charge_full_mah {
            Some(v) => v.to_string(),
            None => "null".to_string(),
        };
        let design_str = match self.charge_design_mah {
            Some(v) => v.to_string(),
            None => "null".to_string(),
        };
        format!(
            "{{\"supply\":\"{}\",\"capacity\":{},\"status\":\"{}\",\"health\":\"{}\",\
             \"temp_c\":{:.1},\"voltage_mv\":{},\"current_ma\":{},\"power_mw\":{},\
             \"charge_full_mah\":{},\"charge_design_mah\":{},\"charger_online\":{},\
             \"charger_type\":\"{}\",\"vbus_mv\":{},\"has_vbus_sensor\":{},\"is_plugged\":{}}}",
            json_escape(&self.battery_supply_name),
            self.capacity,
            json_escape(&self.status),
            json_escape(&self.health),
            self.temp_c,
            self.voltage_mv,
            self.current_ma,
            self.power_mw,
            full_str,
            design_str,
            self.charger_online,
            json_escape(&self.charger_type),
            vbus_str,
            self.has_vbus_sensor,
            self.is_plugged,
        )
    }
}

pub fn read_telemetry(paths: &EnvPaths) -> Result<BatteryTelemetry, String> {
    let ps_dir = paths.resolve_sys_path("/sys/class/power_supply");
    let battery_dir = find_battery_dir(&ps_dir).ok_or_else(|| {
        format!(
            "no battery power_supply found under {}",
            ps_dir.display()
        )
    })?;

    let battery_supply_name = battery_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("battery")
        .to_string();

    let capacity = read_i64(&battery_dir.join("capacity"))
        .unwrap_or(0)
        .clamp(0, 100) as u8;
    let status = read_trimmed(&battery_dir.join("status")).unwrap_or_else(|| "Unknown".to_string());
    let health = read_trimmed(&battery_dir.join("health")).unwrap_or_else(|| "Unknown".to_string());

    let raw_temp = read_i64(&battery_dir.join("temp")).unwrap_or(250);
    let temp_c = normalize_temp_c(raw_temp);

    let raw_volt = read_i64(&battery_dir.join("voltage_now")).unwrap_or(0);
    let voltage_mv = normalize_mv(raw_volt);

    let raw_curr = read_i64(&battery_dir.join("current_now")).unwrap_or(0);
    let current_ma = normalize_ma(raw_curr);

    let power_mw = ((voltage_mv as i64 * current_ma.abs() as i64) / 1000) as i32;

    let charge_full_mah = read_i64(&battery_dir.join("charge_full")).map(normalize_mah);
    let charge_design_mah = read_i64(&battery_dir.join("charge_full_design")).map(normalize_mah);

    let mut charger_online = false;
    let mut best_vbus_mv: Option<i32> = None;
    let mut detected_type: Option<String> = None;

    if let Ok(entries) = fs::read_dir(&ps_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path == battery_dir {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let ps_type = read_trimmed(&path.join("type")).unwrap_or_default();
            if !is_charger_supply(&name, &ps_type) {
                continue;
            }

            let online_path = path.join("online");
            let present_path = path.join("present");
            let is_this_online = if online_path.exists() {
                read_i64(&online_path) == Some(1)
            } else {
                read_i64(&present_path) == Some(1)
            };

            if is_this_online {
                charger_online = true;
                let usb_type = parse_usb_type(&path);
                if let Some(t) = usb_type {
                    detected_type = Some(t);
                } else if detected_type.is_none() && !ps_type.is_empty() {
                    detected_type = Some(ps_type.clone());
                }
            }

            if let Some(raw_vbus) = read_i64(&path.join("voltage_now")) {
                let vbus = normalize_mv(raw_vbus);
                best_vbus_mv = Some(match best_vbus_mv {
                    Some(prev) => prev.max(vbus),
                    None => vbus,
                });
            }
        }
    }

    // MediaTek specific VBUS ADC node
    let mtk_adc_vbus = paths.resolve_sys_path("/sys/devices/platform/charger/ADC_Charger_Voltage");
    if let Some(raw_adc) = read_i64(&mtk_adc_vbus) {
        let vbus = normalize_mv(raw_adc);
        best_vbus_mv = Some(match best_vbus_mv {
            Some(prev) => prev.max(vbus),
            None => vbus,
        });
    }

    // Fallback MediaTek charger type node
    if charger_online && detected_type.is_none() {
        let mtk_chr_type = paths.resolve_sys_path("/sys/devices/platform/charger/chr_type");
        if let Some(t) = read_trimmed(&mtk_chr_type) {
            if !t.is_empty() && t != "Unknown" {
                detected_type = Some(t);
            }
        }
    }

    let has_vbus_sensor = best_vbus_mv.is_some();
    let vbus_high = best_vbus_mv.map_or(false, |v| v >= 3500);
    let is_plugged = charger_online || vbus_high || status == "Charging";

    let charger_type = if is_plugged {
        detected_type.unwrap_or_else(|| {
            if vbus_high {
                "USB".to_string()
            } else {
                "Charger".to_string()
            }
        })
    } else {
        "None".to_string()
    };

    Ok(BatteryTelemetry {
        battery_supply_name,
        capacity,
        status,
        health,
        temp_c,
        voltage_mv,
        current_ma,
        power_mw,
        charge_full_mah,
        charge_design_mah,
        charger_online,
        charger_type,
        vbus_mv: best_vbus_mv,
        has_vbus_sensor,
        is_plugged,
    })
}

fn find_battery_dir(ps_dir: &Path) -> Option<PathBuf> {
    let direct = ps_dir.join("battery");
    if direct.is_dir() {
        return Some(direct);
    }
    let entries = fs::read_dir(ps_dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if let Some(t) = read_trimmed(&path.join("type")) {
            if t.eq_ignore_ascii_case("Battery") {
                return Some(path);
            }
        }
    }
    None
}

fn is_charger_supply(name: &str, ps_type: &str) -> bool {
    let lower_name = name.to_ascii_lowercase();
    if matches!(
        lower_name.as_str(),
        "usb" | "ac" | "charger" | "mtk-master-charger" | "mtk-slave-charger" | "wireless"
    ) {
        return true;
    }
    if lower_name.contains("charger") || lower_name.contains("usb") {
        return true;
    }
    let lower_type = ps_type.to_ascii_lowercase();
    lower_type.starts_with("usb") || lower_type == "mains" || lower_type == "wireless"
}

fn parse_usb_type(dir: &Path) -> Option<String> {
    let raw = read_trimmed(&dir.join("usb_type"))?;
    if let (Some(start), Some(end)) = (raw.find('['), raw.find(']')) {
        if end > start + 1 {
            let active = raw[start + 1..end].trim();
            if !active.is_empty() && !active.eq_ignore_ascii_case("Unknown") {
                return Some(active.to_string());
            }
        }
    }
    if !raw.is_empty() && !raw.eq_ignore_ascii_case("Unknown") {
        return Some(raw);
    }
    None
}

pub fn normalize_mv(raw: i64) -> i32 {
    if raw.abs() > 100_000 {
        (raw / 1000) as i32
    } else {
        raw as i32
    }
}

pub fn normalize_ma(raw: i64) -> i32 {
    if raw.abs() > 15_000 {
        (raw / 1000) as i32
    } else {
        raw as i32
    }
}

pub fn normalize_temp_c(raw: i64) -> f32 {
    if raw.abs() > 1000 {
        raw as f32 / 1000.0
    } else {
        raw as f32 / 10.0
    }
}

pub fn normalize_mah(raw: i64) -> i32 {
    if raw.abs() > 100_000 {
        (raw / 1000) as i32
    } else {
        raw as i32
    }
}

pub fn read_trimmed(path: &Path) -> Option<String> {
    let s = fs::read_to_string(path).ok()?;
    Some(s.trim().to_string())
}

pub fn read_i64(path: &Path) -> Option<i64> {
    let s = read_trimmed(path)?;
    s.parse::<i64>().ok()
}
