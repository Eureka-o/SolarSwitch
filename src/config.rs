use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use crate::time_util;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ThemeMode {
    Dark = 0,
    Light = 1,
}

impl Serialize for ThemeMode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i32(*self as i32)
    }
}

impl<'de> Deserialize<'de> for ThemeMode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = ThemeMode;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("0, 1, \"Dark\", or \"Light\"")
            }

            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<ThemeMode, E> {
                match v {
                    0 => Ok(ThemeMode::Dark),
                    1 => Ok(ThemeMode::Light),
                    _ => Err(E::custom("invalid ThemeMode integer")),
                }
            }

            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<ThemeMode, E> {
                match v {
                    0 => Ok(ThemeMode::Dark),
                    1 => Ok(ThemeMode::Light),
                    _ => Err(E::custom("invalid ThemeMode integer")),
                }
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<ThemeMode, E> {
                if v.eq_ignore_ascii_case("dark") || v == "0" {
                    Ok(ThemeMode::Dark)
                } else if v.eq_ignore_ascii_case("light") || v == "1" {
                    Ok(ThemeMode::Light)
                } else {
                    Err(E::custom("invalid ThemeMode string"))
                }
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct AppConfig {
    pub latitude: f64,
    pub longitude: f64,
    pub sunrise_offset_min: i32,
    pub sunset_offset_min: i32,

    pub switch_apps: bool,
    pub switch_system: bool,
    pub switch_cursors: bool,
    pub auto_switch_enabled: bool,
    pub light_cursor_scheme: String,
    pub dark_cursor_scheme: String,
    pub taskbar_switch_delay_ms: i32,
    pub sync_windows_theme_file: bool,

    pub gpu_monitoring_enabled: bool,
    pub gpu_threshold_percent: i32,
    pub gpu_retry_seconds: i32,

    pub pre_switch_notify_enabled: bool,
    pub notify_minutes_before: i32,
    pub notify_on_manual_pause: bool,
    pub resume_auto_on_switch_back: bool,
    pub skip_on_lockscreen: bool,
    pub refresh_location_on_startup: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        let (latitude, longitude) = time_util::default_fallback_coordinates();
        Self {
            latitude,
            longitude,
            sunrise_offset_min: 0,
            sunset_offset_min: 0,
            switch_apps: true,
            switch_system: true,
            switch_cursors: false,
            auto_switch_enabled: true,
            light_cursor_scheme: String::new(),
            dark_cursor_scheme: String::new(),
            taskbar_switch_delay_ms: 1200,
            sync_windows_theme_file: true,
            gpu_monitoring_enabled: true,
            gpu_threshold_percent: 30,
            gpu_retry_seconds: 60,
            pre_switch_notify_enabled: true,
            notify_minutes_before: 5,
            notify_on_manual_pause: true,
            resume_auto_on_switch_back: true,
            skip_on_lockscreen: true,
            refresh_location_on_startup: true,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct AppState {
    pub last_auto_cycle_key: Option<String>,
    pub override_cycle_key: Option<String>,
    pub override_theme: Option<ThemeMode>,
    pub paused_by_manual_switch: bool,
    pub manual_pause_theme: Option<ThemeMode>,
    pub manual_pause_cycle_key: Option<String>,
    pub skipped_cycle_key: Option<String>,
    #[serde(with = "time_util::serde_opt_iso8601")]
    pub postponed_until_utc: Option<i64>,
    pub notified_target_key: Option<String>,
}

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn fallback_app_data_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("SolarSwitch")
}

pub fn app_data_dir() -> PathBuf {
    DATA_DIR.get_or_init(resolve_app_data_dir).clone()
}

fn resolve_app_data_dir() -> PathBuf {
    if cfg!(test) {
        return fallback_app_data_dir();
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()));
    let fallback = fallback_app_data_dir();
    let chosen = resolve_data_dir_with(exe_dir.as_deref(), fallback.clone(), is_dir_writable);
    if chosen == fallback {
        migrate_legacy_appdata_if_needed(&chosen);
    }
    chosen
}

fn migrate_legacy_appdata_if_needed(target_dir: &Path) {
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return;
    };
    let legacy_dir = PathBuf::from(appdata).join("AutoDarkModeLite");
    if !legacy_dir.is_dir() {
        return;
    }
    for name in ["config.json", "state.json"] {
        let src = legacy_dir.join(name);
        let dst = target_dir.join(name);
        if src.is_file() && !dst.exists() {
            let _ = fs::create_dir_all(target_dir);
            let _ = fs::copy(&src, &dst);
        }
    }
}

fn resolve_data_dir_with<F>(exe_dir: Option<&Path>, fallback: PathBuf, can_write: F) -> PathBuf
where
    F: FnOnce(&Path) -> bool,
{
    if let Some(dir) = exe_dir {
        if can_write(dir) {
            return dir.to_path_buf();
        }
    }
    fallback
}

fn is_dir_writable(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let probe = dir.join(format!(".solarswitch_probe_{}", std::process::id()));
    match OpenOptions::new().create_new(true).write(true).open(&probe) {
        Ok(f) => {
            drop(f);
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

pub fn config_path() -> PathBuf {
    app_data_dir().join("config.json")
}

pub fn state_path() -> PathBuf {
    app_data_dir().join("state.json")
}

pub fn log_path() -> PathBuf {
    app_data_dir().join("solarswitch.log")
}

static LOG_GATE: Mutex<()> = Mutex::new(());

pub fn log_info(msg: &str) {
    write_log("INFO", msg);
}

pub fn log_warn(msg: &str) {
    write_log("WARN", msg);
}

pub fn log_error(msg: &str) {
    write_log("ERROR", msg);
}

fn write_log(level: &str, msg: &str) {
    let Ok(_guard) = LOG_GATE.lock() else {
        return;
    };
    let dir = app_data_dir();
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = log_path();
    let line = format!(
        "{} | {:<5} | {}\r\n",
        time_util::format_log_timestamp_local(),
        level,
        msg
    );
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = f.write_all(line.as_bytes());
    }
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() > 128 * 1024 {
            if let Ok(text) = fs::read_to_string(&path) {
                let lines: Vec<&str> = text.lines().collect();
                let start = lines.len().saturating_sub(200);
                let trimmed = lines[start..].join("\r\n") + "\r\n";
                let _ = fs::write(&path, trimmed.as_bytes());
            }
        }
    }
}

pub fn load_or_create_config() -> AppConfig {
    let _ = fs::create_dir_all(app_data_dir());
    let path = config_path();
    if path.exists() {
        match fs::read_to_string(&path) {
            Ok(json) => match serde_json::from_str::<AppConfig>(&json) {
                Ok(loaded) => {
                    if !json.contains("\"AutoSwitchEnabled\"")
                        || !json.contains("\"NotifyOnManualPause\"")
                        || !json.contains("\"ResumeAutoOnSwitchBack\"")
                    {
                        save_config(&loaded);
                    }
                    return loaded;
                }
                Err(e) => {
                    log_warn(&format!("Failed to read config.json, using defaults: {e}"));
                }
            },
            Err(e) => {
                log_warn(&format!("Failed to read config.json, using defaults: {e}"));
            }
        }
    }

    let cfg = seed_from_existing_auto_dark_mode();
    save_config(&cfg);
    cfg
}

pub fn save_config(cfg: &AppConfig) {
    let _ = fs::create_dir_all(app_data_dir());
    if let Ok(json) = serde_json::to_string_pretty(cfg) {
        let _ = fs::write(config_path(), json);
    }
}

pub fn load_state() -> AppState {
    let path = state_path();
    if path.exists() {
        match fs::read_to_string(&path) {
            Ok(json) => match serde_json::from_str::<AppState>(&json) {
                Ok(state) => return state,
                Err(e) => log_warn(&format!("Failed to read state.json: {e}")),
            },
            Err(e) => log_warn(&format!("Failed to read state.json: {e}")),
        }
    }
    AppState::default()
}

pub fn save_state(state: &AppState) {
    let _ = fs::create_dir_all(app_data_dir());
    match serde_json::to_string_pretty(state) {
        Ok(json) => {
            if let Err(e) = fs::write(state_path(), json) {
                log_warn(&format!("Failed to save state.json: {e}"));
            }
        }
        Err(e) => log_warn(&format!("Failed to save state.json: {e}")),
    }
}

fn seed_from_existing_auto_dark_mode() -> AppConfig {
    let mut cfg = AppConfig::default();
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let loc_file = PathBuf::from(appdata)
            .join("AutoDarkMode")
            .join("location_data.yaml");
        if let Ok(text) = fs::read_to_string(loc_file) {
            for raw in text.lines() {
                let trimmed = raw.trim();
                if let Some(rest) = trimmed.strip_prefix("Lat:").or_else(|| trimmed.strip_prefix("lat:")) {
                    if let Ok(lat) = rest.trim().parse::<f64>() {
                        cfg.latitude = lat;
                    }
                } else if let Some(rest) = trimmed.strip_prefix("Lon:").or_else(|| trimmed.strip_prefix("lon:")) {
                    if let Ok(lon) = rest.trim().parse::<f64>() {
                        cfg.longitude = lon;
                    }
                }
            }
        }
    }
    cfg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_config_preserves_true_defaults() {
        let cfg: AppConfig = serde_json::from_str("{}").unwrap();
        assert!(cfg.auto_switch_enabled);
        assert!(cfg.notify_on_manual_pause);
        assert!(cfg.resume_auto_on_switch_back);
        assert!(!cfg.switch_cursors);
        assert!(cfg.light_cursor_scheme.is_empty());
        assert!(cfg.dark_cursor_scheme.is_empty());
        assert!((-90.0..=90.0).contains(&cfg.latitude));
        assert!((-180.0..=180.0).contains(&cfg.longitude));
    }

    #[test]
    fn state_roundtrip_compat_with_dotnet_iso_dates() {
        let raw = r#"{
  "PausedByManualSwitch": true,
  "ManualPauseTheme": 1,
  "ManualPauseCycleKey": "2026-12-12:Night",
  "PostponedUntilUtc": "2026-12-12T17:30:00.1234567+00:00"
}"#;
        let state: AppState = serde_json::from_str(raw).unwrap();
        assert!(state.paused_by_manual_switch);
        assert_eq!(state.manual_pause_theme, Some(ThemeMode::Light));
        assert!(state.postponed_until_utc.is_some());
        let back = serde_json::to_string_pretty(&state).unwrap();
        assert!(back.contains("\"ManualPauseTheme\": 1"));
    }

    #[test]
    fn portable_data_dir_prefers_writable_exe_dir_and_falls_back_on_readonly() {
        let exe = Path::new(r"D:\Programs Files\SolarSwitch");
        let fallback = PathBuf::from(r"C:\Users\Test\AppData\Roaming\SolarSwitch");
        assert_eq!(
            resolve_data_dir_with(Some(exe), fallback.clone(), |_| true),
            exe.to_path_buf()
        );
        assert_eq!(
            resolve_data_dir_with(Some(exe), fallback.clone(), |_| false),
            fallback
        );
        assert_eq!(
            resolve_data_dir_with(None, fallback.clone(), |_| true),
            fallback
        );
    }
}
