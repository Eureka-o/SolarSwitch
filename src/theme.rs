use std::collections::HashMap;
use std::ffi::c_void;
use std::fs;
use std::ptr::{null, null_mut};
use std::time::Duration;

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows_sys::Win32::System::StationsAndDesktops::{
    CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, UOI_NAME,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, SendMessageTimeoutW, SystemParametersInfoW, HWND_BROADCAST, SMTO_ABORTIFHUNG,
    SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SPI_SETCURSORS, WM_SETTINGCHANGE, WM_THEMECHANGED,
};

use crate::config::{log_info, log_warn, AppConfig, ThemeMode};
use crate::win32::{
    reg_enum_hkcu_string_values, reg_enum_hklm_string_values, reg_get_dword, reg_get_hklm_string,
    reg_get_string, reg_set_dword, reg_set_string, run_hidden_command, to_wide,
};

const PERSONALIZE_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const THEMES_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes";
const CURSORS_SUBKEY: &str = r"Control Panel\Cursors";
const CURSOR_SCHEMES_SUBKEY: &str = r"Control Panel\Cursors\Schemes";
const HKLM_CURSOR_SCHEMES_SUBKEY: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Control Panel\Cursors\Schemes";

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CursorSchemeList {
    pub custom: Vec<String>,
    pub system: Vec<String>,
}

pub const CURSOR_VALUE_NAMES: [&str; 17] = [
    "Arrow",
    "Help",
    "AppStarting",
    "Wait",
    "Crosshair",
    "IBeam",
    "NWPen",
    "No",
    "SizeNS",
    "SizeWE",
    "SizeNWSE",
    "SizeNESW",
    "SizeAll",
    "UpArrow",
    "Hand",
    "Pin",
    "Person",
];

#[repr(C)]
struct IThemeManager2Vtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    init: unsafe extern "system" fn(*mut c_void, u32) -> i32,
    init_async: unsafe extern "system" fn(*mut c_void, HWND, i32) -> i32,
    refresh: unsafe extern "system" fn(*mut c_void) -> i32,
    refresh_async: unsafe extern "system" fn(*mut c_void, HWND, i32) -> i32,
    refresh_complete: unsafe extern "system" fn(*mut c_void) -> i32,
    get_theme_count: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32,
    get_theme: unsafe extern "system" fn(*mut c_void, i32, *mut *mut c_void) -> i32,
    is_theme_disabled: unsafe extern "system" fn(*mut c_void, i32, *mut i32) -> i32,
    get_current_theme: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32,
    set_current_theme: unsafe extern "system" fn(*mut c_void, HWND, i32, i32, u32, u32) -> i32,
}

#[repr(C)]
struct IThemeManager2Obj {
    vtbl: *const IThemeManager2Vtbl,
}

pub fn get_personalize_pair() -> (i32, i32) {
    let apps = if reg_get_dword(PERSONALIZE_SUBKEY, "AppsUseLightTheme") == Some(1) {
        1
    } else {
        0
    };
    let sys = if reg_get_dword(PERSONALIZE_SUBKEY, "SystemUsesLightTheme") == Some(1) {
        1
    } else {
        0
    };
    (apps, sys)
}

pub fn get_current_effective_theme() -> ThemeMode {
    let (apps, sys) = get_personalize_pair();
    if apps == 1 || sys == 1 {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    }
}

pub fn target_cursor_scheme(target: ThemeMode, config: &AppConfig) -> &str {
    if target == ThemeMode::Light {
        &config.light_cursor_scheme
    } else {
        &config.dark_cursor_scheme
    }
}

pub fn should_check_cursor_sync(
    switch_cursors: bool,
    expected_scheme: &str,
    scheme_available: bool,
) -> bool {
    switch_cursors && !expected_scheme.trim().is_empty() && scheme_available
}

pub fn is_theme_fully_synced(target: ThemeMode, config: &AppConfig) -> bool {
    let expected = if target == ThemeMode::Light { 1u32 } else { 0u32 };

    if config.switch_apps
        && reg_get_dword(PERSONALIZE_SUBKEY, "AppsUseLightTheme") != Some(expected)
    {
        return false;
    }
    if config.switch_system
        && reg_get_dword(PERSONALIZE_SUBKEY, "SystemUsesLightTheme") != Some(expected)
    {
        return false;
    }
    let expected_cursor = target_cursor_scheme(target, config).trim();
    if config.switch_cursors
        && !expected_cursor.is_empty()
        && should_check_cursor_sync(
            true,
            expected_cursor,
            lookup_cursor_scheme(expected_cursor).is_some(),
        )
        && reg_get_string(CURSORS_SUBKEY, "").as_deref() != Some(expected_cursor)
    {
        return false;
    }
    true
}

pub fn wait_for_desktop_shell_ready() {
    let cls_w = to_wide("Shell_TrayWnd");
    unsafe {
        if !FindWindowW(cls_w.as_ptr(), null()).is_null() {
            return;
        }
        log_info("Waiting for Explorer taskbar before applying boot theme switch...");
        for _ in 0..48 {
            std::thread::sleep(Duration::from_millis(250));
            if !FindWindowW(cls_w.as_ptr(), null()).is_null() {
                std::thread::sleep(Duration::from_millis(1500));
                return;
            }
        }
    }
}

pub fn is_lockscreen_active() -> bool {
    const DESKTOP_READOBJECTS: u32 = 0x0001;
    unsafe {
        let h_desk = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if h_desk.is_null() {
            return true;
        }
        let mut buf = [0u16; 128];
        let mut needed: u32 = 0;
        let ok = GetUserObjectInformationW(
            h_desk,
            UOI_NAME as i32,
            buf.as_mut_ptr() as *mut c_void,
            (buf.len() * 2) as u32,
            &mut needed,
        );
        CloseDesktop(h_desk);
        if ok == 0 {
            return false;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let name = String::from_utf16_lossy(&buf[..end]);
        !name.eq_ignore_ascii_case("Default")
    }
}

pub fn apply_theme(target: ThemeMode, config: &AppConfig) {
    let light_val = if target == ThemeMode::Light { 1u32 } else { 0u32 };
    if config.switch_apps {
        reg_set_dword(PERSONALIZE_SUBKEY, "AppsUseLightTheme", light_val);
    }
    if config.switch_system {
        reg_set_dword(PERSONALIZE_SUBKEY, "SystemUsesLightTheme", light_val);
    }

    let cursor_name = target_cursor_scheme(target, config).trim();
    let mut applied_cursors = None;
    if config.switch_cursors && !cursor_name.is_empty() {
        applied_cursors = apply_cursor_scheme(cursor_name);
    }

    if config.sync_windows_theme_file {
        if let Some(theme_path) = reg_get_string(THEMES_SUBKEY, "CurrentTheme") {
            if !theme_path.trim().is_empty() && std::path::Path::new(&theme_path).exists() {
                if sync_theme_file(
                    &theme_path,
                    target,
                    config.switch_apps,
                    config.switch_system,
                    applied_cursors.as_ref().map(|_| cursor_name),
                    applied_cursors.as_ref(),
                ) {
                    apply_theme_manager2_isolated();
                }
            }
        }
    }

    broadcast_theme_change("ImmersiveColorSet");

    if config.switch_system && config.taskbar_switch_delay_ms > 0 {
        std::thread::sleep(Duration::from_millis(config.taskbar_switch_delay_ms as u64));
        broadcast_theme_change("ImmersiveColorSet");
        unsafe {
            let mut result: usize = 0;
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_THEMECHANGED,
                0,
                0,
                SMTO_ABORTIFHUNG,
                1000,
                &mut result,
            );
        }
    }

    log_info(&format!(
        "Applied theme {:?} (Apps={}, System={}, Cursors={}).",
        target,
        config.switch_apps,
        config.switch_system,
        applied_cursors.is_some()
    ));
}

pub fn parse_cursor_scheme_entries(raw_csv: &str) -> Option<HashMap<String, String>> {
    if raw_csv.trim().is_empty() {
        return None;
    }
    let parts: Vec<&str> = raw_csv.split(',').collect();
    if parts.len() < CURSOR_VALUE_NAMES.len() {
        return None;
    }
    let mut map = HashMap::with_capacity(CURSOR_VALUE_NAMES.len());
    for (idx, name) in CURSOR_VALUE_NAMES.iter().enumerate() {
        map.insert((*name).to_ascii_lowercase(), parts[idx].trim().to_string());
    }
    Some(map)
}

fn lookup_cursor_scheme_source(scheme_name: &str) -> Option<(HashMap<String, String>, bool)> {
    let trimmed = scheme_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(raw) = reg_get_string(CURSOR_SCHEMES_SUBKEY, trimmed) {
        if let Some(map) = parse_cursor_scheme_entries(&raw) {
            return Some((map, false));
        }
    }
    if let Some(raw) = reg_get_hklm_string(HKLM_CURSOR_SCHEMES_SUBKEY, trimmed) {
        if let Some(map) = parse_cursor_scheme_entries(&raw) {
            return Some((map, true));
        }
    }
    None
}

fn lookup_cursor_scheme(scheme_name: &str) -> Option<HashMap<String, String>> {
    lookup_cursor_scheme_source(scheme_name).map(|(map, _)| map)
}

pub fn build_cursor_scheme_list(
    hkcu_entries: Vec<(String, String)>,
    hklm_entries: Vec<(String, String)>,
) -> CursorSchemeList {
    let mut seen = std::collections::HashSet::new();
    let mut custom = Vec::new();
    for (name, val) in hkcu_entries {
        let trimmed = name.trim();
        if trimmed.is_empty() || parse_cursor_scheme_entries(&val).is_none() {
            continue;
        }
        if seen.insert(trimmed.to_ascii_lowercase()) {
            custom.push(trimmed.to_string());
        }
    }
    custom.sort_by(|a, b| a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()));

    let mut system = Vec::new();
    for (name, val) in hklm_entries {
        let trimmed = name.trim();
        if trimmed.is_empty() || parse_cursor_scheme_entries(&val).is_none() {
            continue;
        }
        if seen.insert(trimmed.to_ascii_lowercase()) {
            system.push(trimmed.to_string());
        }
    }
    system.sort_by(|a, b| a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()));

    CursorSchemeList { custom, system }
}

pub fn list_cursor_schemes() -> CursorSchemeList {
    build_cursor_scheme_list(
        reg_enum_hkcu_string_values(CURSOR_SCHEMES_SUBKEY),
        reg_enum_hklm_string_values(HKLM_CURSOR_SCHEMES_SUBKEY),
    )
}

pub fn apply_cursor_scheme_only(target: ThemeMode, config: &AppConfig) -> bool {
    let cursor_name = target_cursor_scheme(target, config).trim();
    let Some(map) = apply_cursor_scheme(cursor_name) else {
        return false;
    };
    if config.sync_windows_theme_file {
        if let Some(theme_path) = reg_get_string(THEMES_SUBKEY, "CurrentTheme") {
            if !theme_path.trim().is_empty() && std::path::Path::new(&theme_path).exists() {
                let _ = sync_theme_file(
                    &theme_path,
                    target,
                    config.switch_apps,
                    config.switch_system,
                    Some(cursor_name),
                    Some(&map),
                );
            }
        }
    }
    log_info(&format!("Applied cursor scheme for {:?}: {cursor_name}.", target));
    true
}

fn apply_cursor_scheme(scheme_name: &str) -> Option<HashMap<String, String>> {
    let trimmed = scheme_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let Some((map, is_system_scheme)) = lookup_cursor_scheme_source(trimmed) else {
        log_warn(&format!("Cursor scheme not found or invalid: {trimmed}"));
        return None;
    };

    reg_set_string(CURSORS_SUBKEY, "", trimmed);
    reg_set_dword(CURSORS_SUBKEY, "Scheme Source", if is_system_scheme { 1 } else { 2 });
    for key_name in CURSOR_VALUE_NAMES {
        if let Some(val) = map.get(&key_name.to_ascii_lowercase()) {
            reg_set_string(CURSORS_SUBKEY, key_name, val);
        }
    }
    if reg_get_string(CURSORS_SUBKEY, "precisionhair").is_some() {
        if let Some(precision) = map.get("crosshair") {
            reg_set_string(CURSORS_SUBKEY, "precisionhair", precision);
        }
    }

    unsafe {
        SystemParametersInfoW(
            SPI_SETCURSORS,
            0,
            null_mut(),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        );
    }
    Some(map)
}

pub fn update_theme_ini_content(
    content: &str,
    target: ThemeMode,
    update_apps: bool,
    update_system: bool,
    cursor_scheme_name: Option<&str>,
    cursors: Option<&HashMap<String, String>>,
) -> String {
    let mode_word = if target == ThemeMode::Light {
        "Light"
    } else {
        "Dark"
    };
    let normalized = content.replace("\r\n", "\n");
    let mut output: Vec<String> = Vec::new();
    let mut section = String::new();

    for raw_line in normalized.split('\n') {
        let trimmed = raw_line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 2 {
            section = trimmed[1..trimmed.len() - 1].to_string();
            output.push(raw_line.to_string());
            continue;
        }

        if let Some(eq) = raw_line.find('=') {
            let key = raw_line[..eq].trim();
            if section.eq_ignore_ascii_case("VisualStyles") {
                if update_apps && key.eq_ignore_ascii_case("AppMode") {
                    output.push(format!("AppMode={mode_word}"));
                    continue;
                }
                if update_system && key.eq_ignore_ascii_case("SystemMode") {
                    output.push(format!("SystemMode={mode_word}"));
                    continue;
                }
            } else if let Some(cur_map) = cursors {
                if section.eq_ignore_ascii_case(r"Control Panel\Cursors") {
                    if key.eq_ignore_ascii_case("DefaultValue") {
                        if let Some(name) = cursor_scheme_name.filter(|s| !s.is_empty()) {
                            output.push(format!("DefaultValue={name}"));
                            continue;
                        }
                    }
                    if let Some(cur_path) = cur_map.get(&key.to_ascii_lowercase()) {
                        output.push(format!("{key}={cur_path}"));
                        continue;
                    }
                }
            }
        }
        output.push(raw_line.to_string());
    }

    output.join("\r\n")
}

fn sync_theme_file(
    theme_path: &str,
    target: ThemeMode,
    update_apps: bool,
    update_system: bool,
    cursor_scheme_name: Option<&str>,
    cursors: Option<&HashMap<String, String>>,
) -> bool {
    let Ok(bytes) = fs::read(theme_path) else {
        return false;
    };
    let is_utf16 = bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE;
    let original = if is_utf16 {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        let raw = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
        String::from_utf8_lossy(raw).into_owned()
    };

    let updated = update_theme_ini_content(
        &original,
        target,
        update_apps,
        update_system,
        cursor_scheme_name,
        cursors,
    );
    if updated == original {
        return false;
    }

    let write_res = if is_utf16 {
        let mut out = Vec::with_capacity(2 + updated.len() * 2);
        out.extend_from_slice(&[0xFF, 0xFE]);
        for u in updated.encode_utf16() {
            out.extend_from_slice(&u.to_le_bytes());
        }
        fs::write(theme_path, out)
    } else {
        fs::write(theme_path, updated.as_bytes())
    };
    if let Err(e) = write_res {
        log_warn(&format!("Theme file sync skipped ({theme_path}): {e}"));
        return false;
    }
    true
}

// Run IThemeManager2 in a short-lived child process so COM/WinRT DLLs and RPC
// threadpool threads are unloaded immediately instead of staying pinned in the tray daemon.
fn apply_theme_manager2_isolated() {
    let exe = crate::get_current_exe_path();
    if exe.trim().is_empty() {
        return;
    }
    let cmd = format!("\"{}\" --sync-theme-com", exe.trim());
    if run_hidden_command(&cmd, 5000, false).is_none() {
        log_warn("Timed out or failed running isolated IThemeManager2 sync helper.");
    }
}

pub fn try_apply_via_theme_manager2() {
    let clsid = GUID::from_u128(0x9324da94_50ec_4a14_a770_e90ca03e7c8f);
    let iid = GUID::from_u128(0xc1e8c83e_845d_4d95_81db_e283fdffc000);
    const INIT_CURRENT_THEME_ONLY: u32 = 0x1;
    const APPLY_FLAGS: u32 = 0x1 | 0x2 | 0x4 | 0x8 | 0x10 | 0x20 | 0x100;

    unsafe {
        let hr_co = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        let should_uninit = hr_co == 0 || hr_co == 1;

        let mut raw_obj: *mut c_void = null_mut();
        let hr = CoCreateInstance(
            &clsid,
            null_mut(),
            CLSCTX_INPROC_SERVER,
            &iid,
            &mut raw_obj,
        );
        if hr == 0 && !raw_obj.is_null() {
            let obj = &*(raw_obj as *const IThemeManager2Obj);
            let hr_init = ((*obj.vtbl).init)(raw_obj, INIT_CURRENT_THEME_ONLY);
            if hr_init != 0 {
                log_warn(&format!("IThemeManager2.Init returned 0x{hr_init:08X}."));
            } else {
                let mut current_idx: i32 = -1;
                if ((*obj.vtbl).get_current_theme)(raw_obj, &mut current_idx) == 0
                    && current_idx >= 0
                {
                    let hr_set = ((*obj.vtbl).set_current_theme)(
                        raw_obj,
                        null_mut(),
                        current_idx,
                        1,
                        APPLY_FLAGS,
                        0,
                    );
                    if hr_set != 0 {
                        log_warn(&format!(
                            "IThemeManager2.SetCurrentTheme returned 0x{hr_set:08X}."
                        ));
                    }
                }
            }
            ((*obj.vtbl).release)(raw_obj);
        }

        if should_uninit {
            CoUninitialize();
        }
    }
}

fn broadcast_theme_change(section_name: &str) {
    let sec_w = to_wide(section_name);
    unsafe {
        let mut result: usize = 0;
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            sec_w.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            1000,
            &mut result,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ini_sync_preserves_wallpaper_and_colorization() {
        let sample = "[Control Panel\\Cursors]\r\nArrow=old.cur\r\nPin=oldpin.cur\r\nDefaultValue=Old\r\n[Control Panel\\Desktop]\r\nWallpaper=D:\\wall.png\r\n[VisualStyles]\r\nColorizationColor=0XC40078D4\r\nAppMode=Dark\r\nSystemMode=Dark\r\n";
        let mut cursors = HashMap::new();
        cursors.insert("arrow".to_string(), "new.cur".to_string());
        cursors.insert("pin".to_string(), "newpin.cur".to_string());
        let updated = update_theme_ini_content(
            sample,
            ThemeMode::Light,
            true,
            true,
            Some("LightScheme"),
            Some(&cursors),
        );
        assert!(updated.contains("AppMode=Light"));
        assert!(updated.contains("SystemMode=Light"));
        assert!(updated.contains("Arrow=new.cur"));
        assert!(updated.contains("Pin=newpin.cur"));
        assert!(updated.contains("DefaultValue=LightScheme"));
        assert!(updated.contains("Wallpaper=D:\\wall.png"));
        assert!(updated.contains("ColorizationColor=0XC40078D4"));
    }

    #[test]
    fn cursor_scheme_parsing_checks_17_entries() {
        assert!(parse_cursor_scheme_entries("a,b,c").is_none());
        let seventeen = (0..17)
            .map(|i| format!("C:\\c{i}.cur"))
            .collect::<Vec<_>>()
            .join(",");
        let parsed = parse_cursor_scheme_entries(&seventeen).unwrap();
        assert_eq!(parsed.len(), 17);
        assert_eq!(parsed.get("pin").unwrap(), "C:\\c15.cur");
        assert_eq!(parsed.get("person").unwrap(), "C:\\c16.cur");
    }

    #[test]
    fn cursor_sync_skips_disabled_empty_or_missing_schemes() {
        assert!(!should_check_cursor_sync(false, "SomeScheme", true));
        assert!(!should_check_cursor_sync(true, "", true));
        assert!(!should_check_cursor_sync(true, "   ", true));
        assert!(!should_check_cursor_sync(true, "MissingScheme", false));
        assert!(should_check_cursor_sync(true, "Windows Default", true));
    }

    #[test]
    fn cursor_scheme_list_dedupes_hkcu_first_and_keeps_17_or_18_entries() {
        let valid_17 = (0..17).map(|i| format!("c:\\{i}.cur")).collect::<Vec<_>>().join(",");
        let valid_18 = format!("{valid_17},@main.cpl,-1020");
        let list = build_cursor_scheme_list(
            vec![
                ("W11 Dark".to_string(), valid_17.clone()),
                ("Broken".to_string(), "a.cur,b.cur".to_string()),
                ("Windows Aero".to_string(), valid_17),
            ],
            vec![
                ("windows aero".to_string(), valid_18.clone()),
                ("Windows Black".to_string(), valid_18),
            ],
        );
        assert_eq!(list.custom, vec!["W11 Dark", "Windows Aero"]);
        assert_eq!(list.system, vec!["Windows Black"]);
    }
}
