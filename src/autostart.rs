use crate::config::log_info;
use crate::win32::{reg_delete_value, reg_get_binary, reg_get_string, reg_set_binary, reg_set_string};

const RUN_SUBKEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
const APPROVED_SUBKEY: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const VALUE_NAME: &str = "SolarSwitch";
const LEGACY_VALUE_NAME: &str = "AutoDarkModeLite";
const APPROVED_ENABLED_BYTES: [u8; 12] = [0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

pub fn format_run_command(exe_path: &str) -> String {
    format!("\"{}\" --autostart", exe_path.trim())
}

pub fn extract_exe_from_command(cmd: &str) -> &str {
    let trimmed = cmd.trim();
    if let Some(rest) = trimmed.strip_prefix('"') {
        return rest.split('"').next().unwrap_or("").trim();
    }
    if let Some(idx) = trimmed.find(" --") {
        return trimmed[..idx].trim();
    }
    trimmed
}

pub fn is_approved_bytes_enabled(bytes: Option<&[u8]>) -> bool {
    match bytes {
        None | Some([]) => true,
        Some(b) => (b[0] & 0x01) == 0,
    }
}

pub fn is_autostart_enabled(current_exe: &str) -> bool {
    let Some(cmd) = reg_get_string(RUN_SUBKEY, VALUE_NAME) else {
        return false;
    };
    let registered_exe = extract_exe_from_command(&cmd);
    if registered_exe.is_empty() || !registered_exe.eq_ignore_ascii_case(current_exe.trim()) {
        return false;
    }
    let approved = reg_get_binary(APPROVED_SUBKEY, VALUE_NAME);
    is_approved_bytes_enabled(approved.as_deref())
}

pub fn ensure_autostart_command_current(current_exe: &str) {
    if current_exe.trim().is_empty() {
        return;
    }
    if let Some(cmd) = reg_get_string(RUN_SUBKEY, VALUE_NAME) {
        let registered_exe = extract_exe_from_command(&cmd);
        if registered_exe.eq_ignore_ascii_case(current_exe.trim()) {
            let expected = format_run_command(current_exe);
            if cmd.trim() != expected && reg_set_string(RUN_SUBKEY, VALUE_NAME, &expected) {
                log_info(&format!("Normalized autostart command to: {expected}"));
            }
        }
        return;
    }

    // Migrate legacy AutoDarkModeLite Run entry once when upgrading to SolarSwitch
    let Some(legacy_cmd) = reg_get_string(RUN_SUBKEY, LEGACY_VALUE_NAME) else {
        return;
    };
    let legacy_exe = extract_exe_from_command(&legacy_cmd);
    let matches_legacy = legacy_exe.eq_ignore_ascii_case(current_exe.trim())
        || legacy_exe
            .rsplit(['\\', '/'])
            .next()
            .is_some_and(|f| f.eq_ignore_ascii_case("AutoDarkModeLite.exe"));
    if !matches_legacy {
        return;
    }
    let expected = format_run_command(current_exe);
    if reg_set_string(RUN_SUBKEY, VALUE_NAME, &expected) {
        let approved = reg_get_binary(APPROVED_SUBKEY, LEGACY_VALUE_NAME);
        let bytes = approved.as_deref().unwrap_or(&APPROVED_ENABLED_BYTES);
        let _ = reg_set_binary(APPROVED_SUBKEY, VALUE_NAME, bytes);
        let _ = reg_delete_value(RUN_SUBKEY, LEGACY_VALUE_NAME);
        let _ = reg_delete_value(APPROVED_SUBKEY, LEGACY_VALUE_NAME);
        log_info(&format!("Migrated legacy autostart command to: {expected}"));
    }
}

pub fn set_autostart_enabled(current_exe: &str, enabled: bool) -> bool {
    if enabled {
        if current_exe.trim().is_empty() {
            return false;
        }
        let cmd = format_run_command(current_exe);
        let ok_run = reg_set_string(RUN_SUBKEY, VALUE_NAME, &cmd);
        let ok_app = reg_set_binary(APPROVED_SUBKEY, VALUE_NAME, &APPROVED_ENABLED_BYTES);
        let _ = reg_delete_value(RUN_SUBKEY, LEGACY_VALUE_NAME);
        let _ = reg_delete_value(APPROVED_SUBKEY, LEGACY_VALUE_NAME);
        if ok_run {
            log_info(&format!("Autostart enabled: {cmd}"));
        }
        ok_run && ok_app
    } else {
        let ok_run = reg_delete_value(RUN_SUBKEY, VALUE_NAME);
        let ok_app = reg_delete_value(APPROVED_SUBKEY, VALUE_NAME);
        let _ = reg_delete_value(RUN_SUBKEY, LEGACY_VALUE_NAME);
        let _ = reg_delete_value(APPROVED_SUBKEY, LEGACY_VALUE_NAME);
        log_info("Autostart disabled.");
        ok_run || ok_app
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_formatting_and_extraction() {
        let cmd = format_run_command(r"D:\Programs Files\SolarSwitch\SolarSwitch.exe");
        assert_eq!(
            cmd,
            r#""D:\Programs Files\SolarSwitch\SolarSwitch.exe" --autostart"#
        );
        assert_eq!(
            extract_exe_from_command(&cmd),
            r"D:\Programs Files\SolarSwitch\SolarSwitch.exe"
        );
        assert_eq!(
            extract_exe_from_command(r"C:\Apps\SolarSwitch.exe --autostart"),
            r"C:\Apps\SolarSwitch.exe"
        );
    }

    #[test]
    fn startup_approved_byte_semantics() {
        assert!(is_approved_bytes_enabled(None));
        assert!(is_approved_bytes_enabled(Some(&[])));
        assert!(is_approved_bytes_enabled(Some(&APPROVED_ENABLED_BYTES)));
        assert!(!is_approved_bytes_enabled(Some(&[
            0x03, 0, 0, 0, 0x48, 0x69, 0x42, 0x69, 0x74, 0x48, 0xD4, 0x01
        ])));
    }
}
