use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, HANDLE,
    STILL_ACTIVE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::ReadFile;
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegEnumValueW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE, REG_BINARY,
    REG_DWORD, REG_EXPAND_SZ, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, GetCurrentProcess, GetExitCodeProcess, SetProcessWorkingSetSize,
    TerminateProcess, WaitForSingleObject, CREATE_NO_WINDOW, PROCESS_INFORMATION,
    STARTF_USESHOWWINDOW, STARTUPINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

const STARTF_USESTDHANDLES: u32 = 0x0000_0100;

extern "system" {
    fn SetHandleInformation(hobject: HANDLE, dwmask: u32, dwflags: u32) -> i32;
}
const HANDLE_FLAG_INHERIT: u32 = 0x0000_0001;

pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn from_wide_ptr(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe {
        let mut len = 0usize;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }
}

pub fn trim_working_set() {
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

pub fn reg_get_dword(subkey: &str, name: &str) -> Option<u32> {
    let sub_w = to_wide(subkey);
    let name_w = to_wide(name);
    let mut hkey: HKEY = null_mut();
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub_w.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return None;
        }
        let mut val: u32 = 0;
        let mut size: u32 = std::mem::size_of::<u32>() as u32;
        let mut typ: u32 = 0;
        let rc = RegQueryValueExW(
            hkey,
            name_w.as_ptr(),
            null_mut(),
            &mut typ,
            &mut val as *mut u32 as *mut u8,
            &mut size,
        );
        RegCloseKey(hkey);
        if rc == 0 {
            Some(val)
        } else {
            None
        }
    }
}

pub fn reg_get_string(subkey: &str, name: &str) -> Option<String> {
    reg_get_string_hkey(HKEY_CURRENT_USER, subkey, name)
}

pub fn reg_get_string_hkey(root: HKEY, subkey: &str, name: &str) -> Option<String> {
    let sub_w = to_wide(subkey);
    let name_w = to_wide(name);
    let mut hkey: HKEY = null_mut();
    unsafe {
        if RegOpenKeyExW(root, sub_w.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return None;
        }
        let mut size: u32 = 0;
        let mut typ: u32 = 0;
        let rc = RegQueryValueExW(
            hkey,
            name_w.as_ptr(),
            null_mut(),
            &mut typ,
            null_mut(),
            &mut size,
        );
        if rc != 0 || size == 0 {
            RegCloseKey(hkey);
            return None;
        }
        let mut buf: Vec<u16> = vec![0; (size as usize / 2) + 1];
        let rc2 = RegQueryValueExW(
            hkey,
            name_w.as_ptr(),
            null_mut(),
            &mut typ,
            buf.as_mut_ptr() as *mut u8,
            &mut size,
        );
        RegCloseKey(hkey);
        if rc2 != 0 {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }
}

pub fn reg_get_hklm_string(subkey: &str, name: &str) -> Option<String> {
    reg_get_string_hkey(HKEY_LOCAL_MACHINE, subkey, name)
}

fn decode_utf16_bytes(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

pub fn reg_enum_string_values(root: HKEY, subkey: &str) -> Vec<(String, String)> {
    let sub_w = to_wide(subkey);
    let mut hkey: HKEY = null_mut();
    let mut out = Vec::new();
    unsafe {
        if RegOpenKeyExW(root, sub_w.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return out;
        }
        let mut index = 0u32;
        loop {
            let mut name_buf = vec![0u16; 512];
            let mut data_buf = vec![0u8; 8192];
            let mut name_len = name_buf.len() as u32;
            let mut data_len = data_buf.len() as u32;
            let mut typ = 0u32;
            let mut rc = RegEnumValueW(
                hkey,
                index,
                name_buf.as_mut_ptr(),
                &mut name_len,
                null_mut(),
                &mut typ,
                data_buf.as_mut_ptr(),
                &mut data_len,
            );
            if rc == ERROR_MORE_DATA {
                name_buf.resize((name_len as usize).max(1024) + 1, 0);
                data_buf.resize((data_len as usize).max(16384), 0);
                name_len = name_buf.len() as u32;
                data_len = data_buf.len() as u32;
                rc = RegEnumValueW(
                    hkey,
                    index,
                    name_buf.as_mut_ptr(),
                    &mut name_len,
                    null_mut(),
                    &mut typ,
                    data_buf.as_mut_ptr(),
                    &mut data_len,
                );
            }
            if rc == ERROR_NO_MORE_ITEMS {
                break;
            }
            index += 1;
            if rc != 0 || name_len == 0 || (typ != REG_SZ && typ != REG_EXPAND_SZ) {
                continue;
            }
            let name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            let val = decode_utf16_bytes(&data_buf[..data_len as usize]);
            out.push((name, val));
        }
        RegCloseKey(hkey);
    }
    out
}

pub fn reg_enum_hkcu_string_values(subkey: &str) -> Vec<(String, String)> {
    reg_enum_string_values(HKEY_CURRENT_USER, subkey)
}

pub fn reg_enum_hklm_string_values(subkey: &str) -> Vec<(String, String)> {
    reg_enum_string_values(HKEY_LOCAL_MACHINE, subkey)
}

pub fn reg_set_dword(subkey: &str, name: &str, val: u32) -> bool {
    let sub_w = to_wide(subkey);
    let name_w = to_wide(name);
    let mut hkey: HKEY = null_mut();
    unsafe {
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            sub_w.as_ptr(),
            0,
            null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            null(),
            &mut hkey,
            null_mut(),
        ) != 0
        {
            return false;
        }
        let rc = RegSetValueExW(
            hkey,
            name_w.as_ptr(),
            0,
            REG_DWORD,
            &val as *const u32 as *const u8,
            std::mem::size_of::<u32>() as u32,
        );
        RegCloseKey(hkey);
        rc == 0
    }
}

pub fn reg_set_string(subkey: &str, name: &str, val: &str) -> bool {
    let sub_w = to_wide(subkey);
    let name_w = to_wide(name);
    let val_w = to_wide(val);
    let mut hkey: HKEY = null_mut();
    unsafe {
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            sub_w.as_ptr(),
            0,
            null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            null(),
            &mut hkey,
            null_mut(),
        ) != 0
        {
            return false;
        }
        let rc = RegSetValueExW(
            hkey,
            name_w.as_ptr(),
            0,
            REG_SZ,
            val_w.as_ptr() as *const u8,
            (val_w.len() * 2) as u32,
        );
        RegCloseKey(hkey);
        rc == 0
    }
}

pub fn reg_get_binary(subkey: &str, name: &str) -> Option<Vec<u8>> {
    let sub_w = to_wide(subkey);
    let name_w = to_wide(name);
    let mut hkey: HKEY = null_mut();
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub_w.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return None;
        }
        let mut size: u32 = 0;
        let mut typ: u32 = 0;
        let rc = RegQueryValueExW(
            hkey,
            name_w.as_ptr(),
            null_mut(),
            &mut typ,
            null_mut(),
            &mut size,
        );
        if rc != 0 || size == 0 {
            RegCloseKey(hkey);
            return None;
        }
        let mut buf: Vec<u8> = vec![0; size as usize];
        let rc2 = RegQueryValueExW(
            hkey,
            name_w.as_ptr(),
            null_mut(),
            &mut typ,
            buf.as_mut_ptr(),
            &mut size,
        );
        RegCloseKey(hkey);
        if rc2 != 0 {
            return None;
        }
        buf.truncate(size as usize);
        Some(buf)
    }
}

pub fn reg_set_binary(subkey: &str, name: &str, data: &[u8]) -> bool {
    let sub_w = to_wide(subkey);
    let name_w = to_wide(name);
    let mut hkey: HKEY = null_mut();
    unsafe {
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            sub_w.as_ptr(),
            0,
            null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            null(),
            &mut hkey,
            null_mut(),
        ) != 0
        {
            return false;
        }
        let rc = RegSetValueExW(
            hkey,
            name_w.as_ptr(),
            0,
            REG_BINARY,
            data.as_ptr(),
            data.len() as u32,
        );
        RegCloseKey(hkey);
        rc == 0
    }
}

pub fn reg_delete_value(subkey: &str, name: &str) -> bool {
    let sub_w = to_wide(subkey);
    let name_w = to_wide(name);
    let mut hkey: HKEY = null_mut();
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub_w.as_ptr(), 0, KEY_WRITE, &mut hkey) != 0 {
            return false;
        }
        let rc = RegDeleteValueW(hkey, name_w.as_ptr());
        RegCloseKey(hkey);
        rc == 0 || rc == ERROR_FILE_NOT_FOUND
    }
}

pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(((input.len() + 2) / 3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

pub fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn run_hidden_powershell_encoded(
    script: &str,
    timeout_ms: u32,
    capture_stdout: bool,
) -> Option<String> {
    let mut utf16_bytes = Vec::with_capacity(script.len() * 2);
    for u in script.encode_utf16() {
        utf16_bytes.extend_from_slice(&u.to_le_bytes());
    }
    let encoded = base64_encode(&utf16_bytes);
    let args = format!(
        "-NoProfile -NonInteractive -OutputFormat Text -ExecutionPolicy Bypass -EncodedCommand {encoded}"
    );
    run_hidden_powershell(&args, timeout_ms, capture_stdout)
}

pub fn run_hidden_powershell(
    args_str: &str,
    timeout_ms: u32,
    capture_stdout: bool,
) -> Option<String> {
    let cmd_line = format!("powershell.exe {args_str}");
    run_hidden_command(&cmd_line, timeout_ms, capture_stdout)
}

pub fn run_hidden_command(
    cmd_line: &str,
    timeout_ms: u32,
    capture_stdout: bool,
) -> Option<String> {
    let mut cmd_w = to_wide(cmd_line);

    unsafe {
        let mut read_pipe: HANDLE = null_mut();
        let mut write_pipe: HANDLE = null_mut();
        if capture_stdout {
            let sa = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: null_mut(),
                bInheritHandle: 1,
            };
            if CreatePipe(&mut read_pipe, &mut write_pipe, &sa, 0) == 0 {
                return None;
            }
            SetHandleInformation(read_pipe, HANDLE_FLAG_INHERIT, 0);
        }

        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        si.dwFlags = STARTF_USESHOWWINDOW;
        si.wShowWindow = SW_HIDE as u16;
        if capture_stdout {
            si.dwFlags |= STARTF_USESTDHANDLES;
            si.hStdOutput = write_pipe;
            si.hStdError = write_pipe;
        }

        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let ok = CreateProcessW(
            null(),
            cmd_w.as_mut_ptr(),
            null(),
            null(),
            if capture_stdout { 1 } else { 0 },
            CREATE_NO_WINDOW,
            null(),
            null(),
            &si,
            &mut pi,
        );

        if capture_stdout && !write_pipe.is_null() {
            CloseHandle(write_pipe);
        }

        if ok == 0 {
            if !read_pipe.is_null() {
                CloseHandle(read_pipe);
            }
            return None;
        }

        let mut output = String::new();
        if capture_stdout && !read_pipe.is_null() {
            let mut bytes = Vec::new();
            let mut buf = [0u8; 512];
            loop {
                let mut read_len: u32 = 0;
                if ReadFile(
                    read_pipe,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    &mut read_len,
                    null_mut(),
                ) == 0
                    || read_len == 0
                {
                    break;
                }
                bytes.extend_from_slice(&buf[..read_len as usize]);
            }
            CloseHandle(read_pipe);
            output = String::from_utf8_lossy(&bytes).into_owned();
        }

        let wait_rc = WaitForSingleObject(pi.hProcess, timeout_ms);
        if wait_rc != WAIT_OBJECT_0 {
            let mut exit_code: u32 = 0;
            if GetExitCodeProcess(pi.hProcess, &mut exit_code) != 0 && exit_code == STILL_ACTIVE as u32 {
                TerminateProcess(pi.hProcess, 1);
            }
            CloseHandle(pi.hThread);
            CloseHandle(pi.hProcess);
            return None;
        }

        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
        Some(output)
    }
}
