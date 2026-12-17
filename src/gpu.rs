use std::collections::HashMap;
use std::ptr::null;
use std::time::Duration;

use windows_sys::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_MORE_DATA,
};

use crate::config::log_warn;
use crate::win32::{from_wide_ptr, to_wide};

pub fn sample_peak_gpu_usage_percent() -> f64 {
    unsafe {
        let mut query = std::mem::zeroed();
        if PdhOpenQueryW(null(), 0, &mut query) != 0 {
            return 0.0;
        }

        let result = (|| -> f64 {
            let path_w = to_wide(r"\GPU Engine(*)\Utilization Percentage");
            let mut counter = std::mem::zeroed();
            if PdhAddEnglishCounterW(query, path_w.as_ptr(), 0, &mut counter) != 0 {
                return 0.0;
            }
            if PdhCollectQueryData(query) != 0 {
                return 0.0;
            }
            std::thread::sleep(Duration::from_millis(750));
            if PdhCollectQueryData(query) != 0 {
                return 0.0;
            }

            let mut buffer_size: u32 = 0;
            let mut item_count: u32 = 0;
            let status = PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_DOUBLE,
                &mut buffer_size,
                &mut item_count,
                std::ptr::null_mut(),
            ) as u32;
            if status != PDH_MORE_DATA || buffer_size == 0 {
                return 0.0;
            }

            let mut buf: Vec<u8> = vec![0u8; buffer_size as usize];
            let rc = PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_DOUBLE,
                &mut buffer_size,
                &mut item_count,
                buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W,
            );
            if rc != 0 {
                log_warn(&format!("GPU counter sampling failed: 0x{rc:08X}"));
                return 0.0;
            }

            let items = std::slice::from_raw_parts(
                buf.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W,
                item_count as usize,
            );
            let mut samples = Vec::with_capacity(items.len());
            for item in items {
                let val = item.FmtValue.Anonymous.doubleValue;
                if item.FmtValue.CStatus == 0 && !item.szName.is_null() && val > 0.0 {
                    samples.push((from_wide_ptr(item.szName), val));
                }
            }
            aggregate_peak_usage_percent(&samples)
        })();

        PdhCloseQuery(query);
        result
    }
}

pub fn aggregate_peak_usage_percent(samples: &[(String, f64)]) -> f64 {
    let mut totals: HashMap<String, f64> = HashMap::new();
    for (name, val) in samples {
        if *val <= 0.0 || val.is_nan() {
            continue;
        }
        let key = extract_adapter_engine_key(name).to_ascii_lowercase();
        *totals.entry(key).or_insert(0.0) += *val;
    }

    let mut max = 0.0_f64;
    for total in totals.values() {
        if *total > max {
            max = *total;
        }
    }
    ((max * 10.0).round() / 10.0).clamp(0.0, 100.0)
}

fn extract_adapter_engine_key(instance_name: &str) -> String {
    let lower = instance_name.to_ascii_lowercase();
    let adapter = if let Some(luid_idx) = lower.find("luid_") {
        if let Some(rel_phys) = lower[luid_idx..].find("_phys_") {
            &instance_name[luid_idx..luid_idx + rel_phys]
        } else {
            &instance_name[luid_idx..]
        }
    } else {
        "gpu"
    };
    let eng_type = if let Some(eng_idx) = lower.find("_engtype_") {
        &instance_name[eng_idx + 9..]
    } else {
        "other"
    };
    format!("{adapter}|{eng_type}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_gpu_separate_luids_take_max_not_sum() {
        let samples = vec![
            (
                "pid_1_luid_0x0_0x10_phys_0_eng_0_engtype_3d".to_string(),
                20.0,
            ),
            (
                "pid_2_luid_0x0_0x20_phys_1_eng_0_engtype_3d".to_string(),
                22.0,
            ),
            (
                "pid_3_luid_0x0_0x10_phys_0_eng_1_engtype_videodecode".to_string(),
                15.0,
            ),
        ];
        assert!((aggregate_peak_usage_percent(&samples) - 22.0).abs() < 0.01);
    }

    #[test]
    fn same_luid_engine_sums_across_pids() {
        let samples = vec![
            (
                "pid_1_luid_0x0_0x10_phys_0_eng_0_engtype_3d".to_string(),
                18.4,
            ),
            (
                "pid_2_luid_0x0_0x10_phys_0_eng_0_engtype_3d".to_string(),
                14.9,
            ),
        ];
        let val = aggregate_peak_usage_percent(&samples);
        assert!((33.0..=33.5).contains(&val));
    }
}
