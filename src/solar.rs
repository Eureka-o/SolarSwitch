use crate::config::ThemeMode;
use crate::time_util::{
    add_days_ymd, format_yyyy_mm_dd, local_ymd_hms_to_utc_ms, utc_ms_to_local_parts, TzMode,
};

const ZENITH_DEG: f64 = 90.833;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct SunTimes {
    pub sunrise_utc_ms: i64,
    pub sunset_utc_ms: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SolarSchedule {
    pub scheduled_theme: ThemeMode,
    pub cycle_key: String,
    pub next_transition_utc_ms: i64,
    pub next_theme: ThemeMode,
    pub next_target_key: String,
    pub today_sunrise_utc_ms: i64,
    pub today_sunset_utc_ms: i64,
}

impl SolarSchedule {
    pub fn display_sun_times(&self) -> (i64, i64) {
        let sunrise = if self.next_theme == ThemeMode::Light {
            self.next_transition_utc_ms
        } else {
            self.today_sunrise_utc_ms
        };
        let sunset = if self.next_theme == ThemeMode::Dark {
            self.next_transition_utc_ms
        } else {
            self.today_sunset_utc_ms
        };
        (sunrise, sunset)
    }
}

pub fn calculate_sun_times(
    year: i32,
    month: u32,
    day: u32,
    latitude: f64,
    longitude: f64,
    tz: TzMode,
) -> SunTimes {
    let sunrise = compute_event(year, month, day, latitude, longitude, true);
    let sunset = compute_event(year, month, day, latitude, longitude, false);

    SunTimes {
        sunrise_utc_ms: sunrise
            .unwrap_or_else(|| local_ymd_hms_to_utc_ms(year, month, day, 7, 0, 0, tz)),
        sunset_utc_ms: sunset
            .unwrap_or_else(|| local_ymd_hms_to_utc_ms(year, month, day, 19, 0, 0, tz)),
    }
}

pub fn evaluate(
    now_utc_ms: i64,
    latitude: f64,
    longitude: f64,
    sunrise_offset_min: i32,
    sunset_offset_min: i32,
    tz: TzMode,
) -> SolarSchedule {
    let local_now = utc_ms_to_local_parts(now_utc_ms, tz);
    let (y, m, d) = (local_now.year, local_now.month, local_now.day);

    let today_raw = calculate_sun_times(y, m, d, latitude, longitude, tz);
    let today_sunrise = today_raw.sunrise_utc_ms + (sunrise_offset_min as i64) * 60_000;
    let today_sunset = today_raw.sunset_utc_ms + (sunset_offset_min as i64) * 60_000;

    let today_str = format_yyyy_mm_dd(y, m, d);

    if now_utc_ms < today_sunrise {
        let (py, pm, pd) = add_days_ymd(y, m, d, -1);
        return SolarSchedule {
            scheduled_theme: ThemeMode::Dark,
            cycle_key: format!("{}:Night", format_yyyy_mm_dd(py, pm, pd)),
            next_transition_utc_ms: today_sunrise,
            next_theme: ThemeMode::Light,
            next_target_key: format!("{today_str}:Day"),
            today_sunrise_utc_ms: today_sunrise,
            today_sunset_utc_ms: today_sunset,
        };
    }

    if now_utc_ms < today_sunset {
        return SolarSchedule {
            scheduled_theme: ThemeMode::Light,
            cycle_key: format!("{today_str}:Day"),
            next_transition_utc_ms: today_sunset,
            next_theme: ThemeMode::Dark,
            next_target_key: format!("{today_str}:Night"),
            today_sunrise_utc_ms: today_sunrise,
            today_sunset_utc_ms: today_sunset,
        };
    }

    let (ny, nm, nd) = add_days_ymd(y, m, d, 1);
    let tomorrow_raw = calculate_sun_times(ny, nm, nd, latitude, longitude, tz);
    let tomorrow_sunrise = tomorrow_raw.sunrise_utc_ms + (sunrise_offset_min as i64) * 60_000;
    let tomorrow_str = format_yyyy_mm_dd(ny, nm, nd);

    SolarSchedule {
        scheduled_theme: ThemeMode::Dark,
        cycle_key: format!("{today_str}:Night"),
        next_transition_utc_ms: tomorrow_sunrise,
        next_theme: ThemeMode::Light,
        next_target_key: format!("{tomorrow_str}:Day"),
        today_sunrise_utc_ms: today_sunrise,
        today_sunset_utc_ms: today_sunset,
    }
}

fn compute_event(year: i32, month: u32, day: u32, lat: f64, lon: f64, is_sunrise: bool) -> Option<i64> {
    let jd = to_julian_day(year, month, day) - lon / 360.0;
    let jc = (jd - 2_451_545.0) / 36_525.0;

    let geom_mean_long_sun = normalize_deg(280.46646 + jc * (36000.76983 + jc * 0.0003032));
    let geom_mean_anom_sun = 357.52911 + jc * (35999.05029 - 0.0001537 * jc);
    let eccent_earth_orbit = 0.016708634 - jc * (0.000042037 + 0.0000001267 * jc);

    let m_rad = geom_mean_anom_sun.to_radians();
    let sun_eq_of_ctr = m_rad.sin() * (1.914602 - jc * (0.004817 + 0.000014 * jc))
        + (2.0 * m_rad).sin() * (0.019993 - 0.000101 * jc)
        + (3.0 * m_rad).sin() * 0.000289;

    let sun_true_long = geom_mean_long_sun + sun_eq_of_ctr;
    let sun_app_long =
        sun_true_long - 0.00569 - 0.00478 * (125.04 - 1934.136 * jc).to_radians().sin();

    let mean_obliq_ecliptic =
        23.0 + (26.0 + (21.448 - jc * (46.815 + jc * (0.00059 - jc * 0.001813))) / 60.0) / 60.0;
    let obliq_corr =
        mean_obliq_ecliptic + 0.00256 * (125.04 - 1934.136 * jc).to_radians().cos();

    let sin_decl = obliq_corr.to_radians().sin() * sun_app_long.to_radians().sin();
    let decl_rad = sin_decl.asin();

    let var_y = (obliq_corr / 2.0).to_radians().tan().powi(2);
    let l0 = geom_mean_long_sun.to_radians();
    let eq_of_time_min = 4.0
        * (var_y * (2.0 * l0).sin()
            - 2.0 * eccent_earth_orbit * m_rad.sin()
            + 4.0 * eccent_earth_orbit * var_y * m_rad.sin() * (2.0 * l0).cos()
            - 0.5 * var_y * var_y * (4.0 * l0).sin()
            - 1.25 * eccent_earth_orbit * eccent_earth_orbit * (2.0 * m_rad).sin())
            .to_degrees();

    let lat_rad = lat.to_radians();
    let cos_ha = ZENITH_DEG.to_radians().cos() / (lat_rad.cos() * decl_rad.cos())
        - lat_rad.tan() * decl_rad.tan();
    if !(-1.0..=1.0).contains(&cos_ha) {
        return None;
    }

    let ha_deg = cos_ha.acos().to_degrees();
    let utc_minutes = if is_sunrise {
        720.0 - 4.0 * (lon + ha_deg) - eq_of_time_min
    } else {
        720.0 - 4.0 * (lon - ha_deg) - eq_of_time_min
    };

    let day_start_utc =
        local_ymd_hms_to_utc_ms(year, month, day, 0, 0, 0, TzMode::FixedOffsetMinutes(0));
    Some(day_start_utc + (utc_minutes * 60_000.0).round() as i64)
}

fn to_julian_day(mut year: i32, mut month: u32, day: u32) -> f64 {
    if month <= 2 {
        year -= 1;
        month += 12;
    }
    let a = year / 100;
    let b = 2 - a + a / 4;
    (365.25 * (year + 4716) as f64).floor()
        + (30.6001 * (month + 1) as f64).floor()
        + (day as f64)
        + (b as f64)
        - 1524.5
}

fn normalize_deg(mut deg: f64) -> f64 {
    deg %= 360.0;
    if deg < 0.0 {
        deg += 360.0;
    }
    deg
}

#[cfg(test)]
mod tests {
    use super::*;

    // Beijing reference coordinates for solar schedule unit tests
    const LAT: f64 = 39.9042;
    const LON: f64 = 116.4074;
    const CHINA_TZ: TzMode = TzMode::FixedOffsetMinutes(8 * 60);

    #[test]
    fn winter_and_summer_accuracy() {
        let winter = calculate_sun_times(2026, 12, 12, LAT, LON, CHINA_TZ);
        let winter_rise_ref = local_ymd_hms_to_utc_ms(2026, 12, 12, 7, 25, 59, CHINA_TZ);
        let winter_set_ref = local_ymd_hms_to_utc_ms(2026, 12, 12, 16, 49, 32, CHINA_TZ);
        assert!((winter.sunrise_utc_ms - winter_rise_ref).abs() <= 150_000);
        assert!((winter.sunset_utc_ms - winter_set_ref).abs() <= 150_000);

        let summer = calculate_sun_times(2026, 6, 30, LAT, LON, CHINA_TZ);
        let summer_rise_ref = local_ymd_hms_to_utc_ms(2026, 6, 30, 4, 48, 40, CHINA_TZ);
        let summer_set_ref = local_ymd_hms_to_utc_ms(2026, 6, 30, 19, 46, 55, CHINA_TZ);
        assert!((summer.sunrise_utc_ms - summer_rise_ref).abs() <= 150_000);
        assert!((summer.sunset_utc_ms - summer_set_ref).abs() <= 150_000);
    }

    #[test]
    fn midnight_cycle_key_stability() {
        let late_night = evaluate(
            local_ymd_hms_to_utc_ms(2026, 12, 12, 23, 50, 0, CHINA_TZ),
            LAT,
            LON,
            0,
            0,
            CHINA_TZ,
        );
        let early_morning = evaluate(
            local_ymd_hms_to_utc_ms(2026, 12, 13, 0, 10, 0, CHINA_TZ),
            LAT,
            LON,
            0,
            0,
            CHINA_TZ,
        );
        let midday = evaluate(
            local_ymd_hms_to_utc_ms(2026, 12, 13, 12, 0, 0, CHINA_TZ),
            LAT,
            LON,
            0,
            0,
            CHINA_TZ,
        );

        assert_eq!(late_night.scheduled_theme, ThemeMode::Dark);
        assert_eq!(early_morning.scheduled_theme, ThemeMode::Dark);
        assert_eq!(late_night.cycle_key, early_morning.cycle_key);
        assert_eq!(early_morning.cycle_key, "2026-12-12:Night");
        assert_eq!(midday.scheduled_theme, ThemeMode::Light);
        assert_eq!(midday.cycle_key, "2026-12-13:Day");
    }
}
