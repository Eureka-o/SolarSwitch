use std::ptr::{null, null_mut};
use std::sync::Arc;

use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::RemoteDesktop::{
    WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
};
use windows_sys::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconFromResourceEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyIcon, DestroyMenu, DestroyWindow, GetCursorPos, GetMessageW, GetSystemMetrics,
    GetWindowLongPtrW, KillTimer, PostMessageW, PostQuitMessage, RegisterClassExW,
    RegisterWindowMessageW, SetForegroundWindow, SetTimer, SetWindowLongPtrW, TrackPopupMenuEx,
    TranslateMessage, DispatchMessageW, GWLP_USERDATA, HICON, HMENU, MF_CHECKED, MF_GRAYED,
    MF_POPUP, MF_SEPARATOR, MF_STRING, MSG, PBT_APMRESUMEAUTOMATIC, PBT_APMSUSPEND, SM_CXSMICON,
    SW_SHOWNORMAL, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONDBLCLK,
    WM_NULL, WM_POWERBROADCAST, WM_SETTINGCHANGE, WM_TIMECHANGE, WM_TIMER, WM_USER,
    WM_WTSSESSION_CHANGE, WNDCLASSEXW, WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
};

use crate::autostart;
use crate::config::{app_data_dir, ThemeMode};
use crate::coordinator::Coordinator;
use crate::get_current_exe_path;
use crate::theme::{self, CursorSchemeList};
use crate::time_util::{format_hh_mm_local, TzMode};
use crate::win32::{from_wide_ptr, to_wide, trim_working_set};

pub const WM_APP_TRAY_ICON: u32 = WM_USER + 100;
pub const WM_APP_UPDATE_TRAY: u32 = WM_USER + 101;
pub const WM_APP_SHOW_MENU: u32 = WM_USER + 102;
pub const WM_APP_ARM_TIMER: u32 = WM_USER + 103;

const TIMER_SCHEDULE_ID: usize = 1;
const TIMER_EXT_CHECK_ID: usize = 2;
const TIMER_IDLE_TRIM_ID: usize = 3;
const IDLE_TRIM_DELAY_MS: u32 = 2500;

const ID_STATUS: usize = 1001;
const ID_SUNRISE: usize = 1011;
const ID_SUNSET: usize = 1012;
const ID_TOGGLE: usize = 1003;
const ID_TOGGLE_AUTO: usize = 1004;
const ID_TOGGLE_GPU: usize = 1007;
const ID_TOGGLE_TOAST: usize = 1008;
const ID_TOGGLE_AUTOSTART: usize = 1009;
const ID_OPEN_DATA_DIR: usize = 1010;
const ID_UPDATE_LOCATION: usize = 1013;
const ID_TOGGLE_CURSORS: usize = 1014;
const ID_CURSOR_LIGHT_BASE: usize = 2000;
const ID_CURSOR_DARK_BASE: usize = 2500;
const MAX_MENU_CURSOR_SCHEMES: usize = 450;
const ID_EXIT: usize = 1099;

static SUN_ICO: &[u8] = include_bytes!("../assets/sun.ico");
static MOON_ICO: &[u8] = include_bytes!("../assets/moon.ico");
static SUN_PAUSED_ICO: &[u8] = include_bytes!("../assets/sun_paused.ico");
static MOON_PAUSED_ICO: &[u8] = include_bytes!("../assets/moon_paused.ico");

struct TrayWindowState {
    coordinator: Arc<Coordinator>,
    hwnd: HWND,
    current_icon: HICON,
    taskbar_created_msg: u32,
    last_icon_key: Option<(ThemeMode, bool)>,
    last_tooltip: String,
}

pub fn create_theme_icon(mode: ThemeMode, paused: bool) -> HICON {
    let bytes = match (mode, paused) {
        (ThemeMode::Light, false) => SUN_ICO,
        (ThemeMode::Light, true) => SUN_PAUSED_ICO,
        (ThemeMode::Dark, true) => MOON_PAUSED_ICO,
        _ => MOON_ICO,
    };
    let desired = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64);
    create_hicon_from_ico(bytes, desired)
}

fn create_hicon_from_ico(ico_bytes: &[u8], desired_size: i32) -> HICON {
    if ico_bytes.len() < 22 {
        return null_mut();
    }
    let count = u16::from_le_bytes([ico_bytes[4], ico_bytes[5]]) as usize;
    if count == 0 || ico_bytes.len() < 6 + count * 16 {
        return null_mut();
    }

    let mut best_offset = 0usize;
    let mut best_size = 0usize;
    let mut best_dim = i32::MAX;

    for i in 0..count {
        let entry = 6 + i * 16;
        let w = if ico_bytes[entry] == 0 {
            256
        } else {
            ico_bytes[entry] as i32
        };
        let bytes_in_res = u32::from_le_bytes([
            ico_bytes[entry + 8],
            ico_bytes[entry + 9],
            ico_bytes[entry + 10],
            ico_bytes[entry + 11],
        ]) as usize;
        let img_offset = u32::from_le_bytes([
            ico_bytes[entry + 12],
            ico_bytes[entry + 13],
            ico_bytes[entry + 14],
            ico_bytes[entry + 15],
        ]) as usize;
        if bytes_in_res == 0 || img_offset + bytes_in_res > ico_bytes.len() {
            continue;
        }
        let diff = if w >= desired_size {
            w - desired_size
        } else {
            (desired_size - w) + 1000
        };
        if diff < best_dim {
            best_dim = diff;
            best_offset = img_offset;
            best_size = bytes_in_res;
        }
    }

    if best_size == 0 {
        return null_mut();
    }
    unsafe {
        CreateIconFromResourceEx(
            ico_bytes[best_offset..].as_ptr(),
            best_size as u32,
            1,
            0x0003_0000,
            desired_size,
            desired_size,
            0,
        )
    }
}

pub struct TrayHostHandle {
    hwnd_raw: isize,
}

unsafe impl Send for TrayHostHandle {}
unsafe impl Sync for TrayHostHandle {}

impl TrayHostHandle {
    pub fn request_show_menu(&self) {
        if self.hwnd_raw != 0 {
            unsafe {
                PostMessageW(self.hwnd_raw as HWND, WM_APP_SHOW_MENU, 0, 0);
            }
        }
    }

    pub fn request_exit(&self) {
        if self.hwnd_raw != 0 {
            unsafe {
                PostMessageW(self.hwnd_raw as HWND, WM_DESTROY, 0, 0);
            }
        }
    }
}

pub fn run_tray_message_loop<F>(coordinator: Arc<Coordinator>, on_ready: F)
where
    F: FnOnce(TrayHostHandle),
{
    unsafe {
        let h_inst = GetModuleHandleW(null());
        let pid = std::process::id();
        let class_name = to_wide(&format!("SolarSwitch_Wnd_{pid}"));
        let win_name = to_wide("SolarSwitch");
        let taskbar_msg_w = to_wide("TaskbarCreated");
        let taskbar_created_msg = RegisterWindowMessageW(taskbar_msg_w.as_ptr());

        let mut wc: WNDCLASSEXW = std::mem::zeroed();
        wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = Some(wnd_proc);
        wc.hInstance = h_inst;
        wc.lpszClassName = class_name.as_ptr();
        RegisterClassExW(&wc);

        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            win_name.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            h_inst,
            null(),
        );
        if hwnd.is_null() {
            return;
        }

        let state = Box::new(TrayWindowState {
            coordinator: Arc::clone(&coordinator),
            hwnd,
            current_icon: null_mut(),
            taskbar_created_msg,
            last_icon_key: None,
            last_tooltip: String::new(),
        });
        let state_ptr = Box::into_raw(state);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);

        coordinator.set_hwnd(hwnd as isize);
        WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
        add_or_update_tray_icon(&mut *state_ptr, true);

        on_ready(TrayHostHandle {
            hwnd_raw: hwnd as isize,
        });
        coordinator.initialize();

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let boxed = Box::from_raw(state_ptr);
        drop(boxed);
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TrayWindowState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let st = &mut *ptr;

    if st.taskbar_created_msg != 0 && msg == st.taskbar_created_msg {
        add_or_update_tray_icon(st, true);
        st.coordinator.on_shell_ready();
        schedule_idle_trim(hwnd);
        return 0;
    }

    match msg {
        WM_APP_UPDATE_TRAY => {
            add_or_update_tray_icon(st, false);
            schedule_idle_trim(hwnd);
            trim_working_set();
            0
        }
        WM_APP_SHOW_MENU => {
            show_context_menu(st);
            0
        }
        WM_APP_ARM_TIMER => {
            KillTimer(hwnd, TIMER_SCHEDULE_ID);
            if wparam != 0 && lparam > 0 {
                SetTimer(hwnd, TIMER_SCHEDULE_ID, lparam as u32, None);
            }
            0
        }
        WM_TIMER => {
            if wparam == TIMER_SCHEDULE_ID {
                KillTimer(hwnd, TIMER_SCHEDULE_ID);
                st.coordinator.on_schedule_timer_fired();
                schedule_idle_trim(hwnd);
            } else if wparam == TIMER_EXT_CHECK_ID {
                KillTimer(hwnd, TIMER_EXT_CHECK_ID);
                st.coordinator.on_external_timer_fired();
                schedule_idle_trim(hwnd);
            } else if wparam == TIMER_IDLE_TRIM_ID {
                KillTimer(hwnd, TIMER_IDLE_TRIM_ID);
                trim_working_set();
            }
            0
        }
        WM_SETTINGCHANGE => {
            let lptr = lparam as *const u16;
            let is_color_set = lptr.is_null()
                || from_wide_ptr(lptr).eq_ignore_ascii_case("ImmersiveColorSet");
            if is_color_set && st.coordinator.should_handle_external_setting() {
                SetTimer(hwnd, TIMER_EXT_CHECK_ID, 600, None);
            }
            schedule_idle_trim(hwnd);
            0
        }
        WM_APP_TRAY_ICON => {
            let evt = (lparam as u32) & 0xFFFF;
            if evt == WM_CONTEXTMENU {
                show_context_menu(st);
            } else if evt == WM_LBUTTONDBLCLK {
                st.coordinator.switch_manual(None);
                schedule_idle_trim(hwnd);
            }
            0
        }
        WM_POWERBROADCAST => {
            let pbt = wparam as u32;
            if pbt == PBT_APMSUSPEND || pbt == PBT_APMRESUMEAUTOMATIC {
                st.coordinator.on_power_resume();
                schedule_idle_trim(hwnd);
            }
            1
        }
        WM_WTSSESSION_CHANGE => {
            let wts = wparam as u32;
            if wts == WTS_SESSION_LOCK {
                st.coordinator.on_session_lock_changed(true);
            } else if wts == WTS_SESSION_UNLOCK {
                st.coordinator.on_session_lock_changed(false);
            }
            schedule_idle_trim(hwnd);
            0
        }
        WM_TIMECHANGE => {
            st.coordinator.on_time_changed();
            schedule_idle_trim(hwnd);
            0
        }
        WM_DESTROY => {
            KillTimer(hwnd, TIMER_SCHEDULE_ID);
            KillTimer(hwnd, TIMER_EXT_CHECK_ID);
            KillTimer(hwnd, TIMER_IDLE_TRIM_ID);
            remove_tray_icon(st);
            WTSUnRegisterSessionNotification(hwnd);
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn schedule_idle_trim(hwnd: HWND) {
    SetTimer(hwnd, TIMER_IDLE_TRIM_ID, IDLE_TRIM_DELAY_MS, None);
}

unsafe fn add_or_update_tray_icon(st: &mut TrayWindowState, add: bool) {
    let snap = st.coordinator.get_snapshot();
    let icon_key = (snap.current_theme, snap.is_paused_or_overridden);
    let icon_changed = add || st.current_icon.is_null() || st.last_icon_key != Some(icon_key);
    let tip_changed = add || st.last_tooltip != snap.tooltip_text;

    if !icon_changed && !tip_changed {
        return;
    }

    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = st.hwnd;
    nid.uID = 1;
    nid.uFlags = NIF_TIP | NIF_SHOWTIP;

    let mut new_icon = null_mut();
    if icon_changed {
        new_icon = create_theme_icon(snap.current_theme, snap.is_paused_or_overridden);
        nid.uFlags |= NIF_MESSAGE | NIF_ICON;
        nid.uCallbackMessage = WM_APP_TRAY_ICON;
        nid.hIcon = new_icon;
    }

    let tip_w: Vec<u16> = snap.tooltip_text.encode_utf16().take(127).collect();
    let copy_len = tip_w.len().min(127);
    nid.szTip[..copy_len].copy_from_slice(&tip_w[..copy_len]);

    if add {
        Shell_NotifyIconW(NIM_ADD, &nid);
        nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        Shell_NotifyIconW(NIM_SETVERSION, &nid);
    } else if Shell_NotifyIconW(NIM_MODIFY, &nid) == 0 {
        if new_icon.is_null() {
            new_icon = create_theme_icon(snap.current_theme, snap.is_paused_or_overridden);
            nid.hIcon = new_icon;
            nid.uFlags |= NIF_MESSAGE | NIF_ICON;
            nid.uCallbackMessage = WM_APP_TRAY_ICON;
        }
        Shell_NotifyIconW(NIM_ADD, &nid);
        nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        Shell_NotifyIconW(NIM_SETVERSION, &nid);
    }

    if !new_icon.is_null() {
        if !st.current_icon.is_null() {
            DestroyIcon(st.current_icon);
        }
        st.current_icon = new_icon;
    }
    st.last_icon_key = Some(icon_key);
    st.last_tooltip = snap.tooltip_text;
}

unsafe fn remove_tray_icon(st: &mut TrayWindowState) {
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = st.hwnd;
    nid.uID = 1;
    Shell_NotifyIconW(NIM_DELETE, &nid);
    if !st.current_icon.is_null() {
        DestroyIcon(st.current_icon);
        st.current_icon = null_mut();
    }
}

unsafe fn append_menu_text(menu: HMENU, flags: u32, id: usize, text: &str) {
    let w = to_wide(text);
    AppendMenuW(menu, flags, id, w.as_ptr());
}

fn format_cursor_slot_label(prefix: &str, scheme: &str) -> String {
    let trimmed = scheme.trim();
    if trimmed.is_empty() {
        return format!("{prefix}（未设置）");
    }
    const MAX_CHARS: usize = 22;
    let count = trimmed.chars().count();
    if count <= MAX_CHARS {
        format!("{prefix}（{trimmed}）")
    } else {
        let short: String = trimmed.chars().take(MAX_CHARS - 1).collect();
        format!("{prefix}（{short}…）")
    }
}

unsafe fn append_cursor_group(
    sub_menu: HMENU,
    names: &[String],
    selected_trimmed: &str,
    id_base: usize,
    items: &mut Vec<String>,
) {
    for name in names {
        if items.len() >= MAX_MENU_CURSOR_SCHEMES {
            break;
        }
        let id = id_base + items.len();
        let checked = if !selected_trimmed.is_empty()
            && name.eq_ignore_ascii_case(selected_trimmed)
        {
            MF_CHECKED
        } else {
            0
        };
        append_menu_text(sub_menu, MF_STRING | checked, id, name);
        items.push(name.clone());
    }
}

unsafe fn populate_cursor_scheme_submenu(
    sub_menu: HMENU,
    schemes: &CursorSchemeList,
    selected: &str,
    id_base: usize,
) -> Vec<String> {
    let mut items = Vec::new();
    let selected_trimmed = selected.trim();

    append_cursor_group(
        sub_menu,
        &schemes.custom,
        selected_trimmed,
        id_base,
        &mut items,
    );
    if !schemes.custom.is_empty()
        && !schemes.system.is_empty()
        && items.len() < MAX_MENU_CURSOR_SCHEMES
    {
        AppendMenuW(sub_menu, MF_SEPARATOR, 0, null());
    }
    append_cursor_group(
        sub_menu,
        &schemes.system,
        selected_trimmed,
        id_base,
        &mut items,
    );

    if items.is_empty() {
        append_menu_text(sub_menu, MF_STRING | MF_GRAYED, 0, "未检测到系统光标方案");
    }
    items
}

unsafe fn show_context_menu(st: &TrayWindowState) {
    let snap = st.coordinator.get_snapshot();
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }

    let (display_sunrise, display_sunset) = snap.schedule.display_sun_times();
    let sunrise_str = format_hh_mm_local(display_sunrise, TzMode::Local);
    let sunset_str = format_hh_mm_local(display_sunset, TzMode::Local);

    append_menu_text(menu, MF_STRING | MF_GRAYED, ID_STATUS, &snap.menu_status_text);
    append_menu_text(
        menu,
        MF_STRING | MF_GRAYED,
        ID_SUNRISE,
        &format!("日出 {sunrise_str}（浅色）"),
    );
    append_menu_text(
        menu,
        MF_STRING | MF_GRAYED,
        ID_SUNSET,
        &format!("日落 {sunset_str}（深色）"),
    );
    AppendMenuW(menu, MF_SEPARATOR, 0, null());

    let toggle_text = if snap.current_theme == ThemeMode::Dark {
        "切换为浅色"
    } else {
        "切换为深色"
    };
    append_menu_text(menu, MF_STRING, ID_TOGGLE, toggle_text);
    append_menu_text(
        menu,
        MF_STRING | if snap.is_auto_enabled { MF_CHECKED } else { 0 },
        ID_TOGGLE_AUTO,
        "自动切换",
    );
    AppendMenuW(menu, MF_SEPARATOR, 0, null());

    append_menu_text(
        menu,
        MF_STRING
            | if snap.gpu_monitoring_enabled {
                MF_CHECKED
            } else {
                0
            },
        ID_TOGGLE_GPU,
        &format!("GPU ≥{}% 自动顺延", snap.gpu_threshold_percent),
    );
    let exe_path = get_current_exe_path();
    let autostart_enabled = autostart::is_autostart_enabled(&exe_path);

    append_menu_text(
        menu,
        MF_STRING
            | if snap.pre_switch_notify_enabled {
                MF_CHECKED
            } else {
                0
            },
        ID_TOGGLE_TOAST,
        &format!("切换前 {} 分钟提醒", snap.notify_minutes_before),
    );
    append_menu_text(
        menu,
        MF_STRING | if autostart_enabled { MF_CHECKED } else { 0 },
        ID_TOGGLE_AUTOSTART,
        "开机自启",
    );

    let schemes = theme::list_cursor_schemes();
    let cursor_menu = CreatePopupMenu();
    let light_menu = CreatePopupMenu();
    let dark_menu = CreatePopupMenu();
    let mut light_items = Vec::new();
    let mut dark_items = Vec::new();
    if !cursor_menu.is_null() && !light_menu.is_null() && !dark_menu.is_null() {
        append_menu_text(
            cursor_menu,
            MF_STRING | if snap.switch_cursors { MF_CHECKED } else { 0 },
            ID_TOGGLE_CURSORS,
            "启用随主题切换光标",
        );
        AppendMenuW(cursor_menu, MF_SEPARATOR, 0, null());
        light_items = populate_cursor_scheme_submenu(
            light_menu,
            &schemes,
            &snap.light_cursor_scheme,
            ID_CURSOR_LIGHT_BASE,
        );
        dark_items = populate_cursor_scheme_submenu(
            dark_menu,
            &schemes,
            &snap.dark_cursor_scheme,
            ID_CURSOR_DARK_BASE,
        );
        append_menu_text(
            cursor_menu,
            MF_STRING | MF_POPUP,
            light_menu as usize,
            &format_cursor_slot_label("浅色方案", &snap.light_cursor_scheme),
        );
        append_menu_text(
            cursor_menu,
            MF_STRING | MF_POPUP,
            dark_menu as usize,
            &format_cursor_slot_label("深色方案", &snap.dark_cursor_scheme),
        );
        append_menu_text(
            menu,
            MF_STRING | MF_POPUP | if snap.switch_cursors { MF_CHECKED } else { 0 },
            cursor_menu as usize,
            "光标切换",
        );
    } else {
        if !light_menu.is_null() {
            DestroyMenu(light_menu);
        }
        if !dark_menu.is_null() {
            DestroyMenu(dark_menu);
        }
        if !cursor_menu.is_null() {
            DestroyMenu(cursor_menu);
        }
    }

    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    append_menu_text(menu, MF_STRING, ID_UPDATE_LOCATION, "更新地理位置");
    append_menu_text(menu, MF_STRING, ID_OPEN_DATA_DIR, "打开配置目录");
    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    append_menu_text(menu, MF_STRING, ID_EXIT, "退出");

    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    SetForegroundWindow(st.hwnd);
    let cmd = TrackPopupMenuEx(
        menu,
        TPM_RETURNCMD | TPM_RIGHTBUTTON,
        pt.x,
        pt.y,
        st.hwnd,
        null(),
    );
    PostMessageW(st.hwnd, WM_NULL, 0, 0);
    DestroyMenu(menu);

    match cmd as usize {
        ID_TOGGLE => st.coordinator.switch_manual(None),
        ID_TOGGLE_AUTO => st.coordinator.toggle_auto_switch(),
        ID_TOGGLE_GPU => st.coordinator.toggle_gpu(),
        ID_TOGGLE_TOAST => st.coordinator.toggle_toast(),
        ID_TOGGLE_AUTOSTART => {
            autostart::set_autostart_enabled(&exe_path, !autostart_enabled);
        }
        ID_TOGGLE_CURSORS => st.coordinator.toggle_cursors(),
        ID_UPDATE_LOCATION => st.coordinator.refresh_location(),
        ID_OPEN_DATA_DIR => {
            let dir = app_data_dir();
            let _ = std::fs::create_dir_all(&dir);
            let op_w = to_wide("open");
            let exp_w = to_wide("explorer.exe");
            let dir_w = to_wide(&dir.to_string_lossy());
            ShellExecuteW(
                null_mut(),
                op_w.as_ptr(),
                exp_w.as_ptr(),
                dir_w.as_ptr(),
                null(),
                SW_SHOWNORMAL as i32,
            );
        }
        ID_EXIT => {
            DestroyWindow(st.hwnd);
        }
        id if (ID_CURSOR_LIGHT_BASE..ID_CURSOR_LIGHT_BASE + light_items.len()).contains(&id) => {
            let name = light_items[id - ID_CURSOR_LIGHT_BASE].clone();
            st.coordinator.set_cursor_scheme(ThemeMode::Light, name);
        }
        id if (ID_CURSOR_DARK_BASE..ID_CURSOR_DARK_BASE + dark_items.len()).contains(&id) => {
            let name = dark_items[id - ID_CURSOR_DARK_BASE].clone();
            st.coordinator.set_cursor_scheme(ThemeMode::Dark, name);
        }
        _ => {}
    }

    schedule_idle_trim(st.hwnd);
    trim_working_set();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_ico_frames_parse_valid_dims() {
        for bytes in [SUN_ICO, MOON_ICO, SUN_PAUSED_ICO, MOON_PAUSED_ICO] {
            assert!(bytes.len() >= 22);
            let count = u16::from_le_bytes([bytes[4], bytes[5]]);
            assert!(count >= 1);
            let h = create_hicon_from_ico(bytes, 16);
            assert!(!h.is_null());
            unsafe { DestroyIcon(h) };
        }
    }

    #[test]
    fn cursor_slot_label_formats_and_truncates() {
        assert_eq!(format_cursor_slot_label("浅色方案", ""), "浅色方案（未设置）");
        assert_eq!(
            format_cursor_slot_label("深色方案", "Windows Aero"),
            "深色方案（Windows Aero）"
        );
        let long = format_cursor_slot_label(
            "浅色方案",
            "W11 Cursors Light HDPI default (small) by Jepri Creations",
        );
        assert!(long.ends_with("…）"));
    }
}
