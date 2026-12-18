use crate::config::ThemeMode;
use crate::time_util::{format_hh_mm_local, TzMode};
use crate::win32::{base64_encode, escape_xml, reg_set_string, run_hidden_powershell_encoded};

const APP_ID: &str = "SolarSwitch";
pub const PROTOCOL_SCHEME: &str = "solarswitch";
const LEGACY_PROTOCOL_SCHEME: &str = "adm-lite";
const TOAST_TAG: &str = "solarswitch-pre-switch";
const PAUSE_TOAST_TAG: &str = "solarswitch-manual-pause";
const LOCATION_TOAST_TAG: &str = "solarswitch-location";
const TOAST_GROUP: &str = "solarswitch";

/// Strips `solarswitch://` (or legacy `adm-lite://`) scheme prefix case-insensitively.
pub fn strip_protocol_prefix(cmd: &str) -> Option<&str> {
    for scheme in [PROTOCOL_SCHEME, LEGACY_PROTOCOL_SCHEME] {
        let prefix_len = scheme.len() + 3;
        if let Some(prefix) = cmd.get(..prefix_len) {
            if prefix
                .strip_suffix("://")
                .is_some_and(|s| s.eq_ignore_ascii_case(scheme))
            {
                return cmd.get(prefix_len..);
            }
        }
    }
    None
}

pub fn ensure_registration(exe_path: &str) {
    let aumid = format!(r"Software\Classes\AppUserModelId\{APP_ID}");
    reg_set_string(&aumid, "DisplayName", "SolarSwitch");
    reg_set_string(&aumid, "IconBackgroundColor", "FF202020");

    let proto = format!(r"Software\Classes\{PROTOCOL_SCHEME}");
    reg_set_string(&proto, "", "URL:SolarSwitch Protocol");
    reg_set_string(&proto, "URL Protocol", "");

    let cmd_key = format!(r"Software\Classes\{PROTOCOL_SCHEME}\shell\open\command");
    reg_set_string(&cmd_key, "", &format!("\"{exe_path}\" \"%1\""));
}

pub fn format_pre_switch_body(hhmm: &str, minutes_remaining: i32, with_cursors: bool) -> String {
    if with_cursors {
        format!("将在 {hhmm}（{minutes_remaining} 分钟后）自动切换主题与鼠标指针。")
    } else {
        format!("将在 {hhmm}（{minutes_remaining} 分钟后）自动切换系统主题。")
    }
}

pub fn show_pre_switch_toast(
    next_theme: ThemeMode,
    minutes_remaining: i32,
    scheduled_utc_ms: i64,
    with_cursors: bool,
) {
    let theme_label = if next_theme == ThemeMode::Dark {
        "深色模式"
    } else {
        "浅色模式"
    };
    let hhmm = format_hh_mm_local(scheduled_utc_ms, TzMode::Local);
    let title = escape_xml(&format!("即将切换为{theme_label}"));
    let body = escape_xml(&format_pre_switch_body(
        &hhmm,
        minutes_remaining,
        with_cursors,
    ));

    let xml = format!(
        "<toast scenario=\"reminder\">\
          <visual><binding template=\"ToastGeneric\">\
            <text>{title}</text>\
            <text>{body}</text>\
          </binding></visual>\
          <actions>\
            <action content=\"立即切换\" activationType=\"protocol\" arguments=\"{PROTOCOL_SCHEME}://switch-now\" />\
            <action content=\"推迟 1 小时\" activationType=\"protocol\" arguments=\"{PROTOCOL_SCHEME}://postpone?min=60\" />\
            <action content=\"跳过本次\" activationType=\"protocol\" arguments=\"{PROTOCOL_SCHEME}://skip\" />\
          </actions>\
        </toast>"
    );

    spawn_toast_xml(xml, TOAST_TAG, minutes_remaining.max(1));
}

pub fn show_manual_pause_toast(
    applied_theme: ThemeMode,
    scheduled_theme: ThemeMode,
    external_change: bool,
    new_cycle_note: bool,
) {
    let applied_label = if applied_theme == ThemeMode::Dark {
        "深色模式"
    } else {
        "浅色模式"
    };
    let resume_label = if scheduled_theme == ThemeMode::Dark {
        "深色模式"
    } else {
        "浅色模式"
    };
    let raw_title = if external_change {
        format!("检测到已切换为{applied_label}")
    } else {
        format!("已临时切换为{applied_label}")
    };
    let raw_body = if new_cycle_note {
        format!("自动切换仍处于暂停状态；切回{resume_label}后将默认恢复。")
    } else {
        format!("已关闭自动切换；切回{resume_label}后将默认恢复自动切换。")
    };

    let title = escape_xml(&raw_title);
    let body = escape_xml(&raw_body);
    let xml = format!(
        "<toast>\
          <visual><binding template=\"ToastGeneric\">\
            <text>{title}</text>\
            <text>{body}</text>\
          </binding></visual>\
          <actions>\
            <action content=\"恢复自动切换\" activationType=\"protocol\" arguments=\"{PROTOCOL_SCHEME}://restore-auto\" />\
            <action content=\"保持纯手动\" activationType=\"protocol\" arguments=\"{PROTOCOL_SCHEME}://stay-manual\" />\
          </actions>\
        </toast>"
    );

    spawn_toast_xml(xml, PAUSE_TOAST_TAG, 3);
}

pub fn dismiss_pre_switch_toast() {
    spawn_dismiss_toast(TOAST_TAG);
}

pub fn dismiss_manual_pause_toast() {
    spawn_dismiss_toast(PAUSE_TOAST_TAG);
}

pub fn format_location_toast_text(
    lat: f64,
    lon: f64,
    sunrise_hhmm: &str,
    sunset_hhmm: &str,
    changed: bool,
) -> (String, String) {
    let title = if changed {
        "地理位置已更新".to_string()
    } else {
        "地理位置已是最新".to_string()
    };
    let body = format!("当前坐标 {lat:.2}°, {lon:.2}° · 日出 {sunrise_hhmm} / 日落 {sunset_hhmm}");
    (title, body)
}

pub fn show_location_toast(raw_title: &str, raw_body: &str) {
    let title = escape_xml(raw_title);
    let body = escape_xml(raw_body);
    let xml = format!(
        "<toast>\
          <visual><binding template=\"ToastGeneric\">\
            <text>{title}</text>\
            <text>{body}</text>\
          </binding></visual>\
        </toast>"
    );
    spawn_toast_xml(xml, LOCATION_TOAST_TAG, 1);
}

fn spawn_toast_xml(xml: String, tag: &'static str, expiration_minutes: i32) {
    std::thread::spawn(move || {
        let encoded_xml = base64_encode(xml.as_bytes());
        let exp = expiration_minutes.max(1);
        let script = format!(
            "$xmlText = [System.Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{encoded_xml}')); \
             $null = [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime]; \
             $null = [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom, ContentType = WindowsRuntime]; \
             $doc = New-Object Windows.Data.Xml.Dom.XmlDocument; $doc.LoadXml($xmlText); \
             $toast = New-Object Windows.UI.Notifications.ToastNotification $doc; \
             $toast.Tag = '{tag}'; $toast.Group = '{TOAST_GROUP}'; \
             $toast.ExpirationTime = [DateTimeOffset]::Now.AddMinutes({exp}); \
             [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('{APP_ID}').Show($toast);"
        );
        let _ = run_hidden_powershell_encoded(&script, 8000, false);
    });
}

fn spawn_dismiss_toast(tag: &'static str) {
    std::thread::spawn(move || {
        let script = format!(
            "$null = [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime]; \
             [Windows.UI.Notifications.ToastNotificationManager]::History.Remove('{tag}', '{TOAST_GROUP}', '{APP_ID}');"
        );
        let _ = run_hidden_powershell_encoded(&script, 8000, false);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pre_switch_toast_body_reflects_cursor_toggle() {
        let no_cur = format_pre_switch_body("17:15", 5, false);
        assert!(no_cur.contains("自动切换系统主题"));
        assert!(!no_cur.contains("鼠标指针"));

        let with_cur = format_pre_switch_body("17:15", 5, true);
        assert!(with_cur.contains("鼠标指针"));
    }

    #[test]
    fn location_toast_text_reflects_changed_flag() {
        let (t1, b1) = format_location_toast_text(30.538, 114.359, "07:13", "17:22", true);
        assert_eq!(t1, "地理位置已更新");
        assert!(b1.contains("30.54°") && b1.contains("114.36°") && b1.contains("07:13"));

        let (t2, _) = format_location_toast_text(30.538, 114.359, "07:13", "17:22", false);
        assert_eq!(t2, "地理位置已是最新");
    }

    #[test]
    fn protocol_prefix_supports_solarswitch_and_legacy_scheme() {
        assert_eq!(strip_protocol_prefix("SolarSwitch://skip"), Some("skip"));
        assert_eq!(strip_protocol_prefix("adm-lite://switch-now/"), Some("switch-now/"));
        assert_eq!(strip_protocol_prefix("中文://test"), None);
        assert_eq!(strip_protocol_prefix("中文中文aaaaaaa"), None);
    }
}
