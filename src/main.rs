#![windows_subsystem = "windows"]

mod autostart;
mod config;
mod coordinator;
mod geolocation;
mod gpu;
mod solar;
mod theme;
mod time_util;
mod toast;
mod tray;
mod win32;

use std::ptr::{null, null_mut};
use std::sync::{Arc, OnceLock};

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED,
    HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
    OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, WaitNamedPipeW, PIPE_READMODE_BYTE,
    PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{CreateMutexW, Sleep};
use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};

use crate::config::{load_or_create_config, load_state, log_warn, ThemeMode};
use crate::coordinator::Coordinator;
use crate::time_util::{format_hh_mm_local, now_utc_ms, TzMode};
use crate::tray::{
    run_tray_message_loop, TrayHostHandle, WM_APP_ARM_TIMER, WM_APP_UPDATE_TRAY,
};
use crate::win32::to_wide;

const MUTEX_NAME: &str = r"Local\SolarSwitch_SingleInstance_v1";
const PIPE_PATH: &str = r"\\.\pipe\SolarSwitch_Pipe_v1";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = normalize_command(&args);

    if command.as_deref() == Some("sync-theme-com") {
        theme::try_apply_via_theme_manager2();
        return;
    }

    let mutex_w = to_wide(MUTEX_NAME);
    let _mutex_handle = unsafe {
        let h = CreateMutexW(null(), 1, mutex_w.as_ptr());
        if !h.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(h);
            match command.as_deref() {
                None => {
                    AllowSetForegroundWindow(ASFW_ANY);
                    let ok = send_command_to_running_instance("show-menu");
                    std::process::exit(if ok { 0 } else { 1 });
                }
                Some("autostart") => {
                    std::process::exit(0);
                }
                Some(cmd) => {
                    let ok = send_command_to_running_instance(cmd);
                    std::process::exit(if ok { 0 } else { 1 });
                }
            }
        }
        h
    };

    if command.as_deref() == Some("exit") {
        return;
    }

    if command.as_deref() == Some("status") {
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
        let preview_cfg = load_or_create_config();
        let sched = solar::evaluate(
            now_utc_ms(),
            preview_cfg.latitude,
            preview_cfg.longitude,
            preview_cfg.sunrise_offset_min,
            preview_cfg.sunset_offset_min,
            TzMode::Local,
        );
        let cur = if theme::get_current_effective_theme() == ThemeMode::Dark {
            "深色"
        } else {
            "浅色"
        };
        let next = format_hh_mm_local(sched.next_transition_utc_ms, TzMode::Local);
        println!("未运行托盘 | 当前: {cur} | 下次: {next}");
        return;
    }

    let exe_path = get_current_exe_path();
    toast::ensure_registration(&exe_path);
    autostart::ensure_autostart_command_current(&exe_path);

    let cfg = load_or_create_config();
    let state = load_state();
    let coordinator = Coordinator::start(cfg, state, WM_APP_UPDATE_TRAY, WM_APP_ARM_TIMER);
    let tray_slot: Arc<OnceLock<TrayHostHandle>> = Arc::new(OnceLock::new());

    let coord_pipe = Arc::clone(&coordinator);
    let tray_pipe = Arc::clone(&tray_slot);
    std::thread::spawn(move || {
        run_pipe_server(coord_pipe, tray_pipe);
    });

    let tray_slot_ready = Arc::clone(&tray_slot);
    let cmd_clone = command.filter(|c| c != "autostart");
    let coord_cmd = Arc::clone(&coordinator);
    run_tray_message_loop(coordinator, move |host| {
        let _ = tray_slot_ready.set(host);
        if let Some(cmd) = cmd_clone {
            std::thread::spawn(move || {
                let _ = dispatch_pipe_command(&cmd, &coord_cmd, &tray_slot);
            });
        }
    });
}

pub fn normalize_command(args: &[String]) -> Option<String> {
    let first = args.first()?.trim();
    if toast::strip_protocol_prefix(first).is_some() {
        return Some(first.to_string());
    }
    match first.to_ascii_lowercase().as_str() {
        "--toggle" => Some("toggle".to_string()),
        "--light" => Some("light".to_string()),
        "--dark" => Some("dark".to_string()),
        "--auto" => Some("auto".to_string()),
        "--skip" => Some("skip".to_string()),
        "--postpone" => {
            let mins = args
                .get(1)
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(60);
            Some(format!("postpone:{mins}"))
        }
        "--exit" => Some("exit".to_string()),
        "--status" => Some("status".to_string()),
        "--update-location" => Some("update-location".to_string()),
        "--autostart" => Some("autostart".to_string()),
        "--sync-theme-com" => Some("sync-theme-com".to_string()),
        _ => None,
    }
}

pub fn get_current_exe_path() -> String {
    let mut buf = [0u16; 1024];
    unsafe {
        let len = GetModuleFileNameW(null_mut(), buf.as_mut_ptr(), buf.len() as u32) as usize;
        if len > 0 {
            return String::from_utf16_lossy(&buf[..len]);
        }
    }
    String::new()
}

fn send_command_to_running_instance(cmd: &str) -> bool {
    let pipe_w = to_wide(PIPE_PATH);
    unsafe {
        let mut h: HANDLE = INVALID_HANDLE_VALUE;
        for _ in 0..3 {
            h = CreateFileW(
                pipe_w.as_ptr(),
                FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                0,
                null(),
                OPEN_EXISTING,
                0,
                null_mut(),
            );
            if h != INVALID_HANDLE_VALUE {
                break;
            }
            if GetLastError() == ERROR_PIPE_BUSY {
                WaitNamedPipeW(pipe_w.as_ptr(), 1500);
            } else {
                Sleep(100);
            }
        }
        if h == INVALID_HANDLE_VALUE {
            return false;
        }

        let payload = format!("{cmd}\n");
        let mut written: u32 = 0;
        let write_ok = WriteFile(
            h,
            payload.as_ptr(),
            payload.len() as u32,
            &mut written,
            null_mut(),
        ) != 0;
        if !write_ok {
            CloseHandle(h);
            return false;
        }

        let mut reply_bytes = Vec::new();
        let mut buf = [0u8; 512];
        loop {
            let mut read_len: u32 = 0;
            if ReadFile(h, buf.as_mut_ptr(), buf.len() as u32, &mut read_len, null_mut()) == 0
                || read_len == 0
            {
                break;
            }
            reply_bytes.extend_from_slice(&buf[..read_len as usize]);
            if buf[..read_len as usize].contains(&b'\n') {
                break;
            }
        }
        CloseHandle(h);

        let reply = String::from_utf8_lossy(&reply_bytes).trim().to_string();
        if cmd == "status" && !reply.is_empty() {
            AttachConsole(ATTACH_PARENT_PROCESS);
            println!("{reply}");
        }
        true
    }
}

fn run_pipe_server(coordinator: Arc<Coordinator>, tray_slot: Arc<OnceLock<TrayHostHandle>>) {
    let pipe_w = to_wide(PIPE_PATH);
    loop {
        unsafe {
            let h = CreateNamedPipeW(
                pipe_w.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                2,
                4096,
                4096,
                0,
                null(),
            );
            if h == INVALID_HANDLE_VALUE {
                log_warn("Pipe creation failed; retrying.");
                Sleep(500);
                continue;
            }

            let connected = ConnectNamedPipe(h, null_mut()) != 0
                || GetLastError() == ERROR_PIPE_CONNECTED;
            if connected {
                let mut cmd_bytes = Vec::new();
                let mut buf = [0u8; 512];
                loop {
                    let mut read_len: u32 = 0;
                    if ReadFile(h, buf.as_mut_ptr(), buf.len() as u32, &mut read_len, null_mut())
                        == 0
                        || read_len == 0
                    {
                        break;
                    }
                    cmd_bytes.extend_from_slice(&buf[..read_len as usize]);
                    if buf[..read_len as usize].contains(&b'\n') {
                        break;
                    }
                }
                let cmd = String::from_utf8_lossy(&cmd_bytes).trim().to_string();
                if !cmd.is_empty() {
                    let reply = dispatch_pipe_command(&cmd, &coordinator, &tray_slot);
                    let out = format!("{reply}\n");
                    let mut written: u32 = 0;
                    WriteFile(h, out.as_ptr(), out.len() as u32, &mut written, null_mut());
                    FlushFileBuffers(h);
                }
                DisconnectNamedPipe(h);
            }
            CloseHandle(h);
            win32::trim_working_set();
        }
    }
}

fn dispatch_pipe_command(
    cmd: &str,
    coordinator: &Coordinator,
    tray_slot: &OnceLock<TrayHostHandle>,
) -> String {
    match cmd {
        "show-menu" => {
            if let Some(host) = tray_slot.get() {
                host.request_show_menu();
            }
            "OK:show-menu".to_string()
        }
        "exit" => {
            if let Some(host) = tray_slot.get() {
                host.request_exit();
            }
            "OK:exit".to_string()
        }
        "status" => coordinator.get_status_text_sync(),
        other => coordinator.execute_command_sync(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_command_normalization() {
        assert_eq!(
            normalize_command(&["--toggle".to_string()]),
            Some("toggle".to_string())
        );
        assert_eq!(
            normalize_command(&["solarswitch://switch-now/".to_string()]),
            Some("solarswitch://switch-now/".to_string())
        );
        assert_eq!(
            normalize_command(&["adm-lite://switch-now/".to_string()]),
            Some("adm-lite://switch-now/".to_string())
        );
        assert_eq!(normalize_command(&["中文测试参数".to_string()]), None);
        assert_eq!(
            normalize_command(&["--postpone".to_string(), "30".to_string()]),
            Some("postpone:30".to_string())
        );
        assert_eq!(
            normalize_command(&["--autostart".to_string()]),
            Some("autostart".to_string())
        );
        assert_eq!(
            normalize_command(&["--sync-theme-com".to_string()]),
            Some("sync-theme-com".to_string())
        );
        assert_eq!(
            normalize_command(&["--update-location".to_string()]),
            Some("update-location".to_string())
        );
    }
}
