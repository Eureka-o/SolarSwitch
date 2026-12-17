use serde::{Deserialize, Deserializer, Serializer};
use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::System::Time::{
    FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime,
    TzSpecificLocalTimeToSystemTime,
};

const FILETIME_UNIX_EPOCH_MS: i64 = 11_644_473_600_000;
const MS_PER_DAY: i64 = 86_400_000;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum TzMode {
    Local,
    FixedOffsetMinutes(i32),
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct LocalParts {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

pub fn now_utc_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn unix_ms_to_filetime(unix_ms: i64) -> FILETIME {
    let ticks = ((unix_ms + FILETIME_UNIX_EPOCH_MS).max(0) as u64) * 10_000;
    FILETIME {
        dwLowDateTime: (ticks & 0xFFFF_FFFF) as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    }
}

fn filetime_to_unix_ms(ft: FILETIME) -> i64 {
    let ticks = ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);
    (ticks / 10_000) as i64 - FILETIME_UNIX_EPOCH_MS
}

/// Howard Hinnant civil-from-days algorithm (days since 1970-01-01).
pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year as i32, m as u32, d as u32)
}

/// Howard Hinnant days-from-civil algorithm (days since 1970-01-01).
pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = y as i64 - if m <= 2 { 1 } else { 0 };
    let m = m as i64;
    let d = d as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn add_days_ymd(year: i32, month: u32, day: u32, delta_days: i64) -> (i32, u32, u32) {
    civil_from_days(days_from_civil(year, month, day) + delta_days)
}

pub fn utc_ms_to_local_parts(utc_ms: i64, tz: TzMode) -> LocalParts {
    match tz {
        TzMode::FixedOffsetMinutes(offset_min) => {
            let shifted = utc_ms + (offset_min as i64) * 60_000;
            let days = shifted.div_euclid(MS_PER_DAY);
            let rem = shifted.rem_euclid(MS_PER_DAY);
            let (year, month, day) = civil_from_days(days);
            let total_sec = rem / 1000;
            let hour = (total_sec / 3600) as u32;
            let minute = ((total_sec % 3600) / 60) as u32;
            let second = (total_sec % 60) as u32;
            LocalParts {
                year,
                month,
                day,
                hour,
                minute,
                second,
            }
        }
        TzMode::Local => unsafe {
            let ft = unix_ms_to_filetime(utc_ms);
            let mut utc_st: SYSTEMTIME = std::mem::zeroed();
            let mut local_st: SYSTEMTIME = std::mem::zeroed();
            if FileTimeToSystemTime(&ft, &mut utc_st) != 0
                && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc_st, &mut local_st) != 0
            {
                return LocalParts {
                    year: local_st.wYear as i32,
                    month: local_st.wMonth as u32,
                    day: local_st.wDay as u32,
                    hour: local_st.wHour as u32,
                    minute: local_st.wMinute as u32,
                    second: local_st.wSecond as u32,
                };
            }
            utc_ms_to_local_parts(utc_ms, TzMode::FixedOffsetMinutes(0))
        },
    }
}

pub fn local_ymd_hms_to_utc_ms(
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
    tz: TzMode,
) -> i64 {
    match tz {
        TzMode::FixedOffsetMinutes(offset_min) => {
            let days = days_from_civil(year, month, day);
            days * MS_PER_DAY
                + ((hour as i64) * 3600 + (minute as i64) * 60 + (second as i64)) * 1000
                - (offset_min as i64) * 60_000
        }
        TzMode::Local => unsafe {
            let local_st = SYSTEMTIME {
                wYear: year as u16,
                wMonth: month as u16,
                wDayOfWeek: 0,
                wDay: day as u16,
                wHour: hour as u16,
                wMinute: minute as u16,
                wSecond: second as u16,
                wMilliseconds: 0,
            };
            let mut utc_st: SYSTEMTIME = std::mem::zeroed();
            let mut ft = FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            };
            if TzSpecificLocalTimeToSystemTime(std::ptr::null(), &local_st, &mut utc_st) != 0
                && SystemTimeToFileTime(&utc_st, &mut ft) != 0
            {
                return filetime_to_unix_ms(ft);
            }
            local_ymd_hms_to_utc_ms(year, month, day, hour, minute, second, TzMode::FixedOffsetMinutes(0))
        },
    }
}

pub fn format_yyyy_mm_dd(year: i32, month: u32, day: u32) -> String {
    format!("{:04}-{:02}-{:02}", year, month, day)
}

pub fn format_hh_mm_local(utc_ms: i64, tz: TzMode) -> String {
    let p = utc_ms_to_local_parts(utc_ms, tz);
    format!("{:02}:{:02}", p.hour, p.minute)
}

pub fn format_hh_mm_ss_local(utc_ms: i64, tz: TzMode) -> String {
    let p = utc_ms_to_local_parts(utc_ms, tz);
    format!("{:02}:{:02}:{:02}", p.hour, p.minute, p.second)
}

pub fn format_log_timestamp_local() -> String {
    let p = utc_ms_to_local_parts(now_utc_ms(), TzMode::Local);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        p.year, p.month, p.day, p.hour, p.minute, p.second
    )
}

pub fn local_utc_offset_minutes() -> i32 {
    let now = now_utc_ms();
    let p = utc_ms_to_local_parts(now, TzMode::Local);
    let as_utc = local_ymd_hms_to_utc_ms(
        p.year,
        p.month,
        p.day,
        p.hour,
        p.minute,
        p.second,
        TzMode::FixedOffsetMinutes(0),
    );
    let now_sec_ms = (now / 1000) * 1000;
    ((as_utc - now_sec_ms) as f64 / 60_000.0).round() as i32
}

pub fn fallback_coordinates_for_offset(offset_minutes: i32) -> (f64, f64) {
    let lon = ((offset_minutes as f64 / 60.0) * 15.0).clamp(-180.0, 180.0);
    (35.0, lon)
}

pub fn default_fallback_coordinates() -> (f64, f64) {
    fallback_coordinates_for_offset(local_utc_offset_minutes())
}

pub mod serde_opt_iso8601 {
    use super::*;

    pub fn serialize<S: Serializer>(val: &Option<i64>, s: S) -> Result<S::Ok, S::Error> {
        match val {
            None => s.serialize_none(),
            Some(utc_ms) => {
                let p = utc_ms_to_local_parts(*utc_ms, TzMode::FixedOffsetMinutes(0));
                let formatted = format!(
                    "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
                    p.year, p.month, p.day, p.hour, p.minute, p.second
                );
                s.serialize_str(&formatted)
            }
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
        let opt = Option::<String>::deserialize(d)?;
        match opt {
            None => Ok(None),
            Some(raw) => Ok(parse_iso8601_utc_ms(&raw)),
        }
    }
}

pub fn parse_iso8601_utc_ms(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.len() < 19 {
        return None;
    }
    let y: i32 = s.get(0..4)?.parse().ok()?;
    if s.as_bytes().get(4).copied()? != b'-' {
        return None;
    }
    let m: u32 = s.get(5..7)?.parse().ok()?;
    if s.as_bytes().get(7).copied()? != b'-' {
        return None;
    }
    let d: u32 = s.get(8..10)?.parse().ok()?;
    let sep = s.as_bytes().get(10).copied()?;
    if sep != b'T' && sep != b't' && sep != b' ' {
        return None;
    }
    let hh: u32 = s.get(11..13)?.parse().ok()?;
    let mm: u32 = s.get(14..16)?.parse().ok()?;
    let ss: u32 = s.get(17..19)?.parse().ok()?;

    let mut rest = &s[19..];
    let mut frac_ms: i64 = 0;
    if let Some(after_dot) = rest.strip_prefix('.') {
        let digits_len = after_dot
            .bytes()
            .take_while(|b| b.is_ascii_digit())
            .count();
        let digits = &after_dot[..digits_len];
        if !digits.is_empty() {
            let mut val: i64 = 0;
            for idx in 0..3 {
                let ch = digits.as_bytes().get(idx).copied().unwrap_or(b'0');
                val = val * 10 + (ch - b'0') as i64;
            }
            frac_ms = val;
        }
        rest = &after_dot[digits_len..];
    }

    let offset_min: i32 = if rest.is_empty() || rest.eq_ignore_ascii_case("Z") {
        0
    } else if rest.starts_with('+') || rest.starts_with('-') {
        let sign = if rest.starts_with('-') { -1 } else { 1 };
        let t = &rest[1..];
        let (oh, om) = if let Some((a, b)) = t.split_once(':') {
            (a.parse::<i32>().ok()?, b.parse::<i32>().ok()?)
        } else if t.len() >= 4 {
            (t[..2].parse::<i32>().ok()?, t[2..4].parse::<i32>().ok()?)
        } else {
            return None;
        };
        sign * (oh * 60 + om)
    } else {
        return None;
    };

    Some(
        local_ymd_hms_to_utc_ms(y, m, d, hh, mm, ss, TzMode::FixedOffsetMinutes(offset_min))
            + frac_ms,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_coordinates_follow_timezone_meridian() {
        assert_eq!(fallback_coordinates_for_offset(8 * 60), (35.0, 120.0));
        assert_eq!(fallback_coordinates_for_offset(-5 * 60), (35.0, -75.0));
        assert_eq!(fallback_coordinates_for_offset(0), (35.0, 0.0));
    }
}
