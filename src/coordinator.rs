use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{mpsc, Arc, Mutex};

use crate::config::{log_info, log_warn, save_config, save_state, AppConfig, AppState, ThemeMode};
use crate::geolocation;
use crate::gpu;
use crate::solar::{self, SolarSchedule};
use crate::theme;
use crate::time_util::{format_hh_mm_local, now_utc_ms, TzMode};
use crate::toast;
use crate::win32;

#[derive(Clone, Debug)]
pub struct StatusSnapshot {
    pub current_theme: ThemeMode,
    pub schedule: SolarSchedule,
    pub status_text: String,
    pub menu_status_text: String,
    pub tooltip_text: String,
    pub is_paused_or_overridden: bool,
    pub is_auto_enabled: bool,
    pub gpu_monitoring_enabled: bool,
    pub gpu_threshold_percent: i32,
    pub pre_switch_notify_enabled: bool,
    pub notify_minutes_before: i32,
    pub switch_cursors: bool,
    pub light_cursor_scheme: String,
    pub dark_cursor_scheme: String,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ManualTransitionOutcome {
    None,
    PausedByManualSwitch,
    ResumedAutoSwitch,
    RemainedPausedNewCycle,
}

enum WorkCmd {
    Initialize,
    Evaluate(&'static str),
    SwitchManual(Option<ThemeMode>),
    SwitchNextScheduledEarly,
    ToggleAutoSwitch,
    ResumeAuto,
    StayManual,
    Postpone(i32),
    SkipNextOrCurrent,
    ToggleGpu,
    ToggleToast,
    ToggleCursors,
    SetCursorScheme(ThemeMode, String),
    RefreshLocation,
    SessionLockChanged(bool),
    ExternalThemeChanged,
    LocationRefreshCompleted {
        result: Result<(f64, f64), String>,
        notify_user: bool,
    },
    GetStatusText(mpsc::Sender<String>),
    ReplyCmd(String, mpsc::Sender<String>),
}

pub struct Coordinator {
    tx: mpsc::Sender<WorkCmd>,
    snapshot: Arc<Mutex<StatusSnapshot>>,
    initialized: Arc<AtomicBool>,
    self_apply_guard_until_utc_ms: Arc<AtomicI64>,
    hwnd_raw: Arc<AtomicI64>,
    notify_msg: u32,
    arm_timer_msg: u32,
}

struct WorkerState {
    config: AppConfig,
    state: AppState,
    session_locked: bool,
    next_gpu_retry_utc_ms: Option<i64>,
    last_gpu_percent: Option<f64>,
    last_observed_pair: (i32, i32),
    last_tray_signature: Option<(ThemeMode, bool, String)>,
    pre_switch_toast_active: bool,
    manual_pause_toast_active: bool,
    snapshot: Arc<Mutex<StatusSnapshot>>,
    initialized: Arc<AtomicBool>,
    location_refresh_in_flight: Arc<AtomicBool>,
    self_apply_guard_until_utc_ms: Arc<AtomicI64>,
    hwnd_raw: Arc<AtomicI64>,
    notify_msg: u32,
    arm_timer_msg: u32,
    self_tx: mpsc::Sender<WorkCmd>,
}

impl Coordinator {
    pub fn start(
        config: AppConfig,
        state: AppState,
        notify_msg: u32,
        arm_timer_msg: u32,
    ) -> Arc<Self> {
        let now = now_utc_ms();
        let sched = solar::evaluate(
            now,
            config.latitude,
            config.longitude,
            config.sunrise_offset_min,
            config.sunset_offset_min,
            TzMode::Local,
        );
        let current = theme::get_current_effective_theme();
        let initial_snap = build_snapshot(now, current, sched, &config, &state, None, None, TzMode::Local);

        let snapshot = Arc::new(Mutex::new(initial_snap));
        let initialized = Arc::new(AtomicBool::new(false));
        let location_refresh_in_flight = Arc::new(AtomicBool::new(false));
        let guard_until = Arc::new(AtomicI64::new(0));
        let hwnd_raw = Arc::new(AtomicI64::new(0));
        let (tx, rx) = mpsc::channel::<WorkCmd>();

        let mut worker = WorkerState {
            config,
            state,
            session_locked: false,
            next_gpu_retry_utc_ms: None,
            last_gpu_percent: None,
            last_observed_pair: theme::get_personalize_pair(),
            last_tray_signature: None,
            pre_switch_toast_active: false,
            manual_pause_toast_active: false,
            snapshot: Arc::clone(&snapshot),
            initialized: Arc::clone(&initialized),
            location_refresh_in_flight,
            self_apply_guard_until_utc_ms: Arc::clone(&guard_until),
            hwnd_raw: Arc::clone(&hwnd_raw),
            notify_msg,
            arm_timer_msg,
            self_tx: tx.clone(),
        };

        std::thread::spawn(move || {
            while let Ok(cmd) = rx.recv() {
                worker.handle(cmd);
                win32::trim_working_set();
            }
        });

        Arc::new(Self {
            tx,
            snapshot,
            initialized,
            self_apply_guard_until_utc_ms: guard_until,
            hwnd_raw,
            notify_msg,
            arm_timer_msg,
        })
    }

    pub fn set_hwnd(&self, hwnd: isize) {
        self.hwnd_raw.store(hwnd as i64, Ordering::SeqCst);
    }

    pub fn initialize(&self) {
        let _ = self.tx.send(WorkCmd::Initialize);
    }

    pub fn get_snapshot(&self) -> StatusSnapshot {
        self.snapshot.lock().unwrap().clone()
    }

    pub fn should_handle_external_setting(&self) -> bool {
        if !self.initialized.load(Ordering::Acquire) {
            return false;
        }
        let guard = self.self_apply_guard_until_utc_ms.load(Ordering::Acquire);
        now_utc_ms() >= guard
    }

    pub fn on_external_timer_fired(&self) {
        let _ = self.tx.send(WorkCmd::ExternalThemeChanged);
    }

    pub fn on_schedule_timer_fired(&self) {
        let _ = self.tx.send(WorkCmd::Evaluate("timer"));
    }

    pub fn on_session_lock_changed(&self, locked: bool) {
        let _ = self.tx.send(WorkCmd::SessionLockChanged(locked));
    }

    pub fn on_power_resume(&self) {
        let _ = self.tx.send(WorkCmd::Evaluate("power-resume"));
    }

    pub fn on_time_changed(&self) {
        let _ = self.tx.send(WorkCmd::Evaluate("time-change"));
    }

    pub fn on_shell_ready(&self) {
        let _ = self.tx.send(WorkCmd::Evaluate("shell-ready"));
    }

    pub fn switch_manual(&self, explicit: Option<ThemeMode>) {
        let _ = self.tx.send(WorkCmd::SwitchManual(explicit));
    }

    pub fn toggle_auto_switch(&self) {
        let _ = self.tx.send(WorkCmd::ToggleAutoSwitch);
    }

    pub fn toggle_gpu(&self) {
        let _ = self.tx.send(WorkCmd::ToggleGpu);
    }

    pub fn toggle_toast(&self) {
        let _ = self.tx.send(WorkCmd::ToggleToast);
    }

    pub fn refresh_location(&self) {
        let _ = self.tx.send(WorkCmd::RefreshLocation);
    }

    pub fn toggle_cursors(&self) {
        let _ = self.tx.send(WorkCmd::ToggleCursors);
    }

    pub fn set_cursor_scheme(&self, target: ThemeMode, scheme: String) {
        let _ = self.tx.send(WorkCmd::SetCursorScheme(target, scheme));
    }

    pub fn get_status_text_sync(&self) -> String {
        let (rtx, rrx) = mpsc::channel();
        if self.tx.send(WorkCmd::GetStatusText(rtx)).is_err() {
            return self.get_snapshot().status_text;
        }
        rrx.recv().unwrap_or_else(|_| self.get_snapshot().status_text)
    }

    pub fn execute_command_sync(&self, cmd: &str) -> String {
        let (rtx, rrx) = mpsc::channel();
        if self
            .tx
            .send(WorkCmd::ReplyCmd(cmd.to_string(), rtx))
            .is_err()
        {
            return "ERR".to_string();
        }
        rrx.recv().unwrap_or_else(|_| "ERR".to_string())
    }
}

impl WorkerState {
    fn post_to_window(&self, msg: u32, wparam: usize, lparam: isize) {
        let raw = self.hwnd_raw.load(Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                    raw as windows_sys::Win32::Foundation::HWND,
                    msg,
                    wparam,
                    lparam,
                );
            }
        }
    }

    fn handle(&mut self, cmd: WorkCmd) {
        match cmd {
            WorkCmd::Initialize => {
                log_info("Started SolarSwitch tray service.");
                self.self_apply_guard_until_utc_ms
                    .store(now_utc_ms() + 15_000, Ordering::Release);
                self.evaluate("startup");
                self.last_observed_pair = theme::get_personalize_pair();
                self.self_apply_guard_until_utc_ms
                    .store(now_utc_ms() + 2_000, Ordering::Release);
                self.initialized.store(true, Ordering::Release);
                if self.config.refresh_location_on_startup {
                    self.spawn_location_refresh(false);
                }
            }
            WorkCmd::Evaluate(reason) => self.evaluate(reason),
            WorkCmd::SwitchManual(target) => self.switch_manual(target),
            WorkCmd::SwitchNextScheduledEarly => self.switch_next_scheduled_early(),
            WorkCmd::ToggleAutoSwitch => self.toggle_auto_switch(),
            WorkCmd::ResumeAuto => self.resume_auto(),
            WorkCmd::StayManual => self.stay_manual(),
            WorkCmd::Postpone(mins) => self.postpone(mins),
            WorkCmd::SkipNextOrCurrent => self.skip_next_or_current(),
            WorkCmd::ToggleGpu => {
                self.config.gpu_monitoring_enabled = !self.config.gpu_monitoring_enabled;
                self.after_setting_toggle();
            }
            WorkCmd::ToggleToast => {
                self.config.pre_switch_notify_enabled = !self.config.pre_switch_notify_enabled;
                self.after_setting_toggle();
            }
            WorkCmd::ToggleCursors => {
                self.config.switch_cursors = !self.config.switch_cursors;
                if self.config.switch_cursors {
                    let cur = theme::get_current_effective_theme();
                    if !theme::target_cursor_scheme(cur, &self.config).trim().is_empty() {
                        theme::apply_cursor_scheme_only(cur, &self.config);
                    }
                }
                self.after_setting_toggle();
            }
            WorkCmd::SetCursorScheme(target, scheme) => {
                let trimmed = scheme.trim().to_string();
                match target {
                    ThemeMode::Light => self.config.light_cursor_scheme = trimmed.clone(),
                    ThemeMode::Dark => self.config.dark_cursor_scheme = trimmed.clone(),
                }
                self.config.switch_cursors = !trimmed.is_empty();
                let cur = theme::get_current_effective_theme();
                if self.config.switch_cursors && cur == target {
                    theme::apply_cursor_scheme_only(cur, &self.config);
                }
                log_info(&format!("Updated {:?} cursor scheme to: {trimmed}.", target));
                self.after_setting_toggle();
            }
            WorkCmd::RefreshLocation => self.spawn_location_refresh(true),
            WorkCmd::SessionLockChanged(locked) => {
                self.session_locked = locked;
                if !locked {
                    self.evaluate("unlock");
                }
            }
            WorkCmd::ExternalThemeChanged => self.on_external_theme_changed(),
            WorkCmd::LocationRefreshCompleted { result, notify_user } => {
                match result {
                    Ok((lat, lon)) => {
                        let changed = (self.config.latitude - lat).abs() > 0.001
                            || (self.config.longitude - lon).abs() > 0.001;
                        if changed {
                            self.config.latitude = lat;
                            self.config.longitude = lon;
                            save_config(&self.config);
                            log_info("Updated geographic coordinates from Windows Geolocator.");
                        }
                        if changed || notify_user {
                            self.evaluate("location-updated");
                        }
                        if notify_user {
                            let now = now_utc_ms();
                            let sched = self.eval_schedule(now);
                            let (sunrise_ms, sunset_ms) = sched.display_sun_times();
                            let sunrise_hhmm = format_hh_mm_local(sunrise_ms, TzMode::Local);
                            let sunset_hhmm = format_hh_mm_local(sunset_ms, TzMode::Local);
                            let (title, body) = toast::format_location_toast_text(
                                lat,
                                lon,
                                &sunrise_hhmm,
                                &sunset_hhmm,
                                changed,
                            );
                            toast::show_location_toast(&title, &body);
                        }
                    }
                    Err(err) => {
                        log_warn(&format!("Failed to query Windows Geolocator: {err}"));
                        if notify_user {
                            toast::show_location_toast(
                                "更新地理位置失败",
                                "无法获取系统定位，请确认已在 Windows 设置中开启「位置」权限。",
                            );
                        }
                    }
                }
                win32::trim_working_set();
            }
            WorkCmd::GetStatusText(reply) => {
                let now = now_utc_ms();
                let sched = self.eval_schedule(now);
                let current = theme::get_current_effective_theme();
                let snap = build_snapshot(
                    now,
                    current,
                    sched,
                    &self.config,
                    &self.state,
                    self.last_gpu_percent,
                    self.next_gpu_retry_utc_ms,
                    TzMode::Local,
                );
                let _ = reply.send(snap.status_text);
            }
            WorkCmd::ReplyCmd(cmd, reply) => {
                let res = self.dispatch_text_cmd(&cmd);
                let _ = reply.send(res);
            }
        }
    }

    fn dispatch_text_cmd(&mut self, cmd: &str) -> String {
        if let Some(rest_raw) = crate::toast::strip_protocol_prefix(cmd) {
            let rest = rest_raw.trim_matches('/');
            if rest.eq_ignore_ascii_case("switch-now") {
                self.switch_next_scheduled_early();
                return "OK:switch-now".to_string();
            }
            if rest.len() >= 8 && rest[..8].eq_ignore_ascii_case("postpone") {
                let mins = parse_postpone_minutes(rest);
                self.postpone(mins);
                return format!("OK:postpone:{mins}");
            }
            if rest.eq_ignore_ascii_case("skip") {
                self.skip_next_or_current();
                return "OK:skip".to_string();
            }
            if rest.eq_ignore_ascii_case("restore-auto") {
                self.resume_auto();
                return "OK:restore-auto".to_string();
            }
            if rest.eq_ignore_ascii_case("stay-manual") {
                self.stay_manual();
                return "OK:stay-manual".to_string();
            }
            return "UNKNOWN_URI".to_string();
        }

        if let Some(rest) = cmd.strip_prefix("postpone:") {
            if let Ok(mins) = rest.parse::<i32>() {
                self.postpone(mins);
                return format!("OK:postpone:{mins}");
            }
        }

        match cmd {
            "toggle" => {
                self.switch_manual(None);
                "OK:toggle".to_string()
            }
            "light" => {
                self.switch_manual(Some(ThemeMode::Light));
                "OK:light".to_string()
            }
            "dark" => {
                self.switch_manual(Some(ThemeMode::Dark));
                "OK:dark".to_string()
            }
            "auto" => {
                self.resume_auto();
                "OK:auto".to_string()
            }
            "skip" => {
                self.skip_next_or_current();
                "OK:skip".to_string()
            }
            "update-location" => {
                self.spawn_location_refresh(true);
                "OK:update-location".to_string()
            }
            "status" => {
                let now = now_utc_ms();
                let sched = self.eval_schedule(now);
                let current = theme::get_current_effective_theme();
                build_snapshot(
                    now,
                    current,
                    sched,
                    &self.config,
                    &self.state,
                    self.last_gpu_percent,
                    self.next_gpu_retry_utc_ms,
                    TzMode::Local,
                )
                .status_text
            }
            _ => "UNKNOWN".to_string(),
        }
    }

    fn spawn_location_refresh(&self, notify_user: bool) {
        if self
            .location_refresh_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            log_info("Location refresh is already in progress.");
            return;
        }
        let tx_loc = self.self_tx.clone();
        let in_flight = Arc::clone(&self.location_refresh_in_flight);
        std::thread::spawn(move || {
            let result = geolocation::query_system_location();
            in_flight.store(false, Ordering::Release);
            let _ = tx_loc.send(WorkCmd::LocationRefreshCompleted {
                result,
                notify_user,
            });
        });
    }

    fn eval_schedule(&self, now_utc_ms: i64) -> SolarSchedule {
        solar::evaluate(
            now_utc_ms,
            self.config.latitude,
            self.config.longitude,
            self.config.sunrise_offset_min,
            self.config.sunset_offset_min,
            TzMode::Local,
        )
    }

    fn evaluate(&mut self, reason: &str) {
        let now = now_utc_ms();
        let sched = self.eval_schedule(now);
        self.cleanup_and_save_if_changed(now, &sched);

        if self.config.auto_switch_enabled {
            self.maybe_send_pre_switch_toast(now, &sched);
        } else {
            self.next_gpu_retry_utc_ms = None;
            self.last_gpu_percent = None;
        }

        let mut suppressed = !self.config.auto_switch_enabled;
        if !suppressed && self.state.skipped_cycle_key.as_deref() == Some(sched.cycle_key.as_str())
        {
            suppressed = true;
        } else if self
            .state
            .postponed_until_utc
            .is_some_and(|p| now < p)
        {
            suppressed = true;
        } else if self.state.override_cycle_key.as_deref() == Some(sched.cycle_key.as_str())
            && self.state.override_theme.is_some()
        {
            suppressed = true;
        }

        if !suppressed {
            let needs_apply = !theme::is_theme_fully_synced(sched.scheduled_theme, &self.config);
            if !needs_apply {
                if self.state.last_auto_cycle_key.as_deref() != Some(sched.cycle_key.as_str()) {
                    self.state.last_auto_cycle_key = Some(sched.cycle_key.clone());
                    save_state(&self.state);
                }
                self.next_gpu_retry_utc_ms = None;
                self.last_gpu_percent = None;
            } else if self.config.skip_on_lockscreen
                && (self.session_locked || theme::is_lockscreen_active())
            {
                log_info(&format!(
                    "Skipped switch ({reason}) while workstation is locked; will resume on unlock."
                ));
            } else {
                if reason == "startup" || reason == "shell-ready" {
                    theme::wait_for_desktop_shell_ready();
                }

                let mut gpu_blocked = false;
                if self.config.gpu_monitoring_enabled {
                    let gpu = gpu::sample_peak_gpu_usage_percent();
                    self.last_gpu_percent = Some(gpu);
                    if gpu >= self.config.gpu_threshold_percent as f64 {
                        gpu_blocked = true;
                        let retry_sec = self.config.gpu_retry_seconds.max(15) as i64;
                        self.next_gpu_retry_utc_ms = Some(now + retry_sec * 1000);
                        log_info(&format!(
                            "GPU usage {gpu:.1}% >= {}%; deferring {:?} switch by {}s.",
                            self.config.gpu_threshold_percent,
                            sched.scheduled_theme,
                            self.config.gpu_retry_seconds
                        ));
                    }
                }

                if !gpu_blocked {
                    self.next_gpu_retry_utc_ms = None;
                    self.last_gpu_percent = None;
                    self.apply_theme_guarded(sched.scheduled_theme);
                    self.state.last_auto_cycle_key = Some(sched.cycle_key.clone());
                    save_state(&self.state);
                    self.clear_pre_switch_toast();
                }
            }
        }

        self.arm_next_timer(now, &sched);
        self.notify_status(now, sched);
    }

    fn clear_pre_switch_toast(&mut self) {
        if self.pre_switch_toast_active {
            self.pre_switch_toast_active = false;
            toast::dismiss_pre_switch_toast();
        }
    }

    fn clear_manual_pause_toast(&mut self) {
        if self.manual_pause_toast_active {
            self.manual_pause_toast_active = false;
            toast::dismiss_manual_pause_toast();
        }
    }

    fn switch_manual(&mut self, explicit_target: Option<ThemeMode>) {
        let now = now_utc_ms();
        let sched = self.eval_schedule(now);
        let current = theme::get_current_effective_theme();
        let target = explicit_target.unwrap_or(if current == ThemeMode::Dark {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        });

        self.next_gpu_retry_utc_ms = None;
        self.last_gpu_percent = None;

        self.apply_theme_guarded(target);
        self.clear_pre_switch_toast();

        let (outcome, cfg_changed) =
            apply_manual_state_transition(&mut self.config, &mut self.state, &sched, target);
        if cfg_changed {
            save_config(&self.config);
        }
        save_state(&self.state);

        match outcome {
            ManualTransitionOutcome::PausedByManualSwitch => {
                log_info(&format!(
                    "Temporarily switched to {:?}; auto switching paused until switched back to {:?} or resumed.",
                    target, sched.scheduled_theme
                ));
                if self.config.notify_on_manual_pause {
                    self.manual_pause_toast_active = true;
                    toast::show_manual_pause_toast(target, sched.scheduled_theme, false, false);
                }
            }
            ManualTransitionOutcome::RemainedPausedNewCycle => {
                log_info(&format!(
                    "Switched to {:?} in new cycle; auto switching remains paused.",
                    target
                ));
                if self.config.notify_on_manual_pause {
                    self.manual_pause_toast_active = true;
                    toast::show_manual_pause_toast(target, sched.scheduled_theme, false, true);
                }
            }
            ManualTransitionOutcome::ResumedAutoSwitch => {
                self.clear_manual_pause_toast();
                log_info(&format!(
                    "Switched back to scheduled {:?}; auto switching restored.",
                    target
                ));
            }
            ManualTransitionOutcome::None => {
                if target == sched.scheduled_theme {
                    self.clear_manual_pause_toast();
                }
            }
        }

        self.arm_next_timer(now, &sched);
        self.notify_status(now, sched);
    }

    fn switch_next_scheduled_early(&mut self) {
        let now = now_utc_ms();
        let sched = self.eval_schedule(now);
        let notify_ms = (self.config.notify_minutes_before.max(1) as i64) * 60_000;
        let in_pre_window = now >= (sched.next_transition_utc_ms - notify_ms)
            && now < sched.next_transition_utc_ms;
        let target = if in_pre_window {
            sched.next_theme
        } else {
            sched.scheduled_theme
        };

        self.next_gpu_retry_utc_ms = None;
        self.last_gpu_percent = None;
        self.state.postponed_until_utc = None;
        self.state.skipped_cycle_key = None;

        self.apply_theme_guarded(target);
        self.clear_pre_switch_toast();
        self.clear_manual_pause_toast();

        if target != sched.scheduled_theme {
            self.state.override_cycle_key = Some(sched.cycle_key.clone());
            self.state.override_theme = Some(target);
        } else {
            self.state.override_cycle_key = None;
            self.state.override_theme = None;
            self.state.last_auto_cycle_key = Some(sched.cycle_key.clone());
        }

        save_state(&self.state);
        self.arm_next_timer(now, &sched);
        self.notify_status(now, sched);
    }

    fn toggle_auto_switch(&mut self) {
        let now = now_utc_ms();
        let sched = self.eval_schedule(now);
        if !self.config.auto_switch_enabled {
            self.config.auto_switch_enabled = true;
            clear_manual_pause_and_overrides(&mut self.state);
            self.next_gpu_retry_utc_ms = None;
            save_config(&self.config);
            save_state(&self.state);
            self.clear_manual_pause_toast();
            log_info("Auto switching enabled.");
            self.evaluate("toggle-auto-on");
        } else {
            self.config.auto_switch_enabled = false;
            clear_manual_pause_and_overrides(&mut self.state);
            self.next_gpu_retry_utc_ms = None;
            self.last_gpu_percent = None;
            save_config(&self.config);
            save_state(&self.state);
            self.clear_pre_switch_toast();
            self.clear_manual_pause_toast();
            self.post_to_window(self.arm_timer_msg, 0, 0);
            self.notify_status(now, sched);
            log_info("Auto switching disabled explicitly by user.");
        }
    }

    fn resume_auto(&mut self) {
        self.config.auto_switch_enabled = true;
        save_config(&self.config);
        clear_manual_pause_and_overrides(&mut self.state);
        self.next_gpu_retry_utc_ms = None;
        save_state(&self.state);
        self.clear_manual_pause_toast();
        self.evaluate("resume-auto");
    }

    fn stay_manual(&mut self) {
        self.config.auto_switch_enabled = false;
        clear_manual_pause_and_overrides(&mut self.state);
        self.next_gpu_retry_utc_ms = None;
        self.last_gpu_percent = None;
        save_config(&self.config);
        save_state(&self.state);
        self.clear_manual_pause_toast();
        self.post_to_window(self.arm_timer_msg, 0, 0);
        let now = now_utc_ms();
        let sched = self.eval_schedule(now);
        self.notify_status(now, sched);
        log_info("User chose pure manual mode from notification.");
    }

    fn postpone(&mut self, minutes: i32) {
        let now = now_utc_ms();
        let sched = self.eval_schedule(now);
        let until = now + (minutes.max(1) as i64) * 60_000;
        self.state.postponed_until_utc = Some(until);
        self.next_gpu_retry_utc_ms = None;
        save_state(&self.state);
        self.clear_pre_switch_toast();
        log_info(&format!(
            "Postponed auto switch for {minutes} minutes until {}.",
            format_hh_mm_local(until, TzMode::Local)
        ));
        self.arm_next_timer(now, &sched);
        self.notify_status(now, sched);
    }

    fn skip_next_or_current(&mut self) {
        let now = now_utc_ms();
        let sched = self.eval_schedule(now);
        let win_ms = (self.config.notify_minutes_before.max(5) as i64) * 60_000;
        let before_upcoming =
            now >= (sched.next_transition_utc_ms - win_ms) && now < sched.next_transition_utc_ms;
        self.state.skipped_cycle_key = Some(if before_upcoming {
            sched.next_target_key.clone()
        } else {
            sched.cycle_key.clone()
        });
        self.state.postponed_until_utc = None;
        self.next_gpu_retry_utc_ms = None;
        save_state(&self.state);
        self.clear_pre_switch_toast();
        log_info(&format!(
            "Skipped cycle {}.",
            self.state.skipped_cycle_key.as_deref().unwrap_or("")
        ));
        self.arm_next_timer(now, &sched);
        self.notify_status(now, sched);
    }

    fn after_setting_toggle(&mut self) {
        save_config(&self.config);
        let now = now_utc_ms();
        let sched = self.eval_schedule(now);
        self.arm_next_timer(now, &sched);
        self.notify_status(now, sched);
    }

    fn apply_theme_guarded(&mut self, target: ThemeMode) {
        self.self_apply_guard_until_utc_ms
            .store(now_utc_ms() + 15_000, Ordering::Release);
        theme::apply_theme(target, &self.config);
        self.last_observed_pair = theme::get_personalize_pair();
        self.self_apply_guard_until_utc_ms
            .store(now_utc_ms() + 4_000, Ordering::Release);
    }

    fn on_external_theme_changed(&mut self) {
        if !self.initialized.load(Ordering::Acquire) {
            return;
        }
        if now_utc_ms() < self.self_apply_guard_until_utc_ms.load(Ordering::Acquire) {
            self.last_observed_pair = theme::get_personalize_pair();
            return;
        }

        let (apps, sys) = theme::get_personalize_pair();
        if (apps, sys) == self.last_observed_pair {
            return;
        }

        self.last_observed_pair = (apps, sys);
        let now = now_utc_ms();
        let sched = self.eval_schedule(now);
        let expected = if sched.scheduled_theme == ThemeMode::Light {
            1
        } else {
            0
        };
        let effective = if apps == 1 || sys == 1 {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };

        let matches_early_override = self.state.override_cycle_key.as_deref()
            == Some(sched.cycle_key.as_str())
            && self.state.override_theme.is_some_and(|ov| {
                let ov_val = if ov == ThemeMode::Light { 1 } else { 0 };
                apps == ov_val && sys == ov_val
            });

        if self.config.auto_switch_enabled
            && (apps != expected || sys != expected)
            && !matches_early_override
            && self.state.skipped_cycle_key.as_deref() != Some(sched.cycle_key.as_str())
        {
            self.config.auto_switch_enabled = false;
            clear_manual_pause_and_overrides(&mut self.state);
            self.state.paused_by_manual_switch = true;
            self.state.manual_pause_theme = Some(effective);
            self.state.manual_pause_cycle_key = Some(sched.cycle_key.clone());
            self.next_gpu_retry_utc_ms = None;
            self.last_gpu_percent = None;
            save_config(&self.config);
            save_state(&self.state);
            self.post_to_window(self.arm_timer_msg, 0, 0);
            self.clear_pre_switch_toast();
            log_info(&format!(
                "Detected external theme change (apps={apps}, sys={sys}); paused auto switching."
            ));
            if self.config.notify_on_manual_pause {
                self.manual_pause_toast_active = true;
                toast::show_manual_pause_toast(effective, sched.scheduled_theme, true, false);
            }
        } else if !self.config.auto_switch_enabled
            && self.state.paused_by_manual_switch
            && self.config.resume_auto_on_switch_back
            && apps == expected
            && sys == expected
        {
            self.config.auto_switch_enabled = true;
            clear_manual_pause_and_overrides(&mut self.state);
            self.state.last_auto_cycle_key = Some(sched.cycle_key.clone());
            self.next_gpu_retry_utc_ms = None;
            save_config(&self.config);
            save_state(&self.state);
            self.clear_manual_pause_toast();
            self.clear_pre_switch_toast();
            if !theme::is_theme_fully_synced(sched.scheduled_theme, &self.config) {
                self.apply_theme_guarded(sched.scheduled_theme);
            }
            log_info(&format!(
                "Detected external theme switch back to {:?}; auto switching restored.",
                sched.scheduled_theme
            ));
            self.arm_next_timer(now, &sched);
        }

        self.notify_status(now, sched);
    }

    fn cleanup_and_save_if_changed(&mut self, now: i64, sched: &SolarSchedule) {
        let changed = cleanup_expired_state(&mut self.state, now, sched);
        if changed {
            save_state(&self.state);
        }
    }

    fn maybe_send_pre_switch_toast(&mut self, now: i64, sched: &SolarSchedule) {
        if !self.config.pre_switch_notify_enabled || self.config.notify_minutes_before <= 0 {
            return;
        }
        let win_start =
            sched.next_transition_utc_ms - (self.config.notify_minutes_before as i64) * 60_000;
        if now < win_start || now >= sched.next_transition_utc_ms {
            return;
        }
        if self.state.notified_target_key.as_deref() == Some(sched.next_target_key.as_str())
            || self.state.skipped_cycle_key.as_deref() == Some(sched.next_target_key.as_str())
        {
            return;
        }
        if self
            .state
            .postponed_until_utc
            .is_some_and(|p| p > sched.next_transition_utc_ms)
        {
            return;
        }
        if theme::get_current_effective_theme() == sched.next_theme {
            return;
        }

        self.state.notified_target_key = Some(sched.next_target_key.clone());
        save_state(&self.state);

        let mins_left = (((sched.next_transition_utc_ms - now) as f64) / 60_000.0)
            .ceil()
            .max(1.0) as i32;
        log_info(&format!(
            "Showing {mins_left}m pre-switch toast for {:?} at {}.",
            sched.next_theme,
            format_hh_mm_local(sched.next_transition_utc_ms, TzMode::Local)
        ));
        let cursor_scheme = theme::target_cursor_scheme(sched.next_theme, &self.config);
        let with_cursors = self.config.switch_cursors && !cursor_scheme.trim().is_empty();
        self.pre_switch_toast_active = true;
        toast::show_pre_switch_toast(
            sched.next_theme,
            mins_left,
            sched.next_transition_utc_ms,
            with_cursors,
        );
    }

    fn arm_next_timer(&self, now: i64, sched: &SolarSchedule) {
        if !self.config.auto_switch_enabled {
            if self.state.paused_by_manual_switch {
                let delay_ms = (sched.next_transition_utc_ms + 1_000 - now)
                    .clamp(1_000, 24 * 3600 * 1000) as isize;
                self.post_to_window(self.arm_timer_msg, 1, delay_ms);
            } else {
                self.post_to_window(self.arm_timer_msg, 0, 0);
            }
            return;
        }

        let mut candidates = vec![sched.next_transition_utc_ms + 1_000, now + 5 * 60_000];
        if self.config.pre_switch_notify_enabled && self.config.notify_minutes_before > 0 {
            let notify_at = sched.next_transition_utc_ms
                - (self.config.notify_minutes_before as i64) * 60_000
                + 1_000;
            if notify_at > now
                && self.state.notified_target_key.as_deref() != Some(sched.next_target_key.as_str())
            {
                candidates.push(notify_at);
            }
        }
        if let Some(p) = self.state.postponed_until_utc.filter(|&p| p > now) {
            candidates.push(p + 1_000);
        }
        if let Some(gpu_retry) = self.next_gpu_retry_utc_ms.filter(|&g| g > now) {
            candidates.push(gpu_retry);
        }

        let earliest = candidates.into_iter().filter(|&t| t > now).min().unwrap_or(now + 60_000);
        let delay_ms = (earliest - now).clamp(1_000, 24 * 3600 * 1000) as isize;
        self.post_to_window(self.arm_timer_msg, 1, delay_ms);
    }

    fn notify_status(&mut self, now: i64, sched: SolarSchedule) {
        let current = theme::get_current_effective_theme();
        let snap = build_snapshot(
            now,
            current,
            sched,
            &self.config,
            &self.state,
            self.last_gpu_percent,
            self.next_gpu_retry_utc_ms,
            TzMode::Local,
        );
        let sig = (
            snap.current_theme,
            snap.is_paused_or_overridden,
            snap.tooltip_text.clone(),
        );
        *self.snapshot.lock().unwrap() = snap;
        if self.last_tray_signature.as_ref() != Some(&sig) {
            self.last_tray_signature = Some(sig);
            self.post_to_window(self.notify_msg, 0, 0);
        }
    }
}

pub fn clear_manual_pause_and_overrides(state: &mut AppState) {
    state.paused_by_manual_switch = false;
    state.manual_pause_theme = None;
    state.manual_pause_cycle_key = None;
    state.override_cycle_key = None;
    state.override_theme = None;
    state.skipped_cycle_key = None;
    state.postponed_until_utc = None;
}

pub fn apply_manual_state_transition(
    config: &mut AppConfig,
    state: &mut AppState,
    sched: &SolarSchedule,
    target: ThemeMode,
) -> (ManualTransitionOutcome, bool) {
    let mut config_changed = false;
    state.postponed_until_utc = None;
    state.override_cycle_key = None;
    state.override_theme = None;

    if config.auto_switch_enabled {
        if target != sched.scheduled_theme {
            config.auto_switch_enabled = false;
            config_changed = true;
            state.skipped_cycle_key = None;
            state.paused_by_manual_switch = true;
            state.manual_pause_theme = Some(target);
            state.manual_pause_cycle_key = Some(sched.cycle_key.clone());
            return (ManualTransitionOutcome::PausedByManualSwitch, config_changed);
        }

        state.paused_by_manual_switch = false;
        state.manual_pause_theme = None;
        state.manual_pause_cycle_key = None;
        if state.skipped_cycle_key.as_deref() == Some(sched.cycle_key.as_str()) {
            state.skipped_cycle_key = None;
        }
        state.last_auto_cycle_key = Some(sched.cycle_key.clone());
        return (ManualTransitionOutcome::None, config_changed);
    }

    if state.paused_by_manual_switch {
        if config.resume_auto_on_switch_back && target == sched.scheduled_theme {
            config.auto_switch_enabled = true;
            config_changed = true;
            state.paused_by_manual_switch = false;
            state.manual_pause_theme = None;
            state.manual_pause_cycle_key = None;
            if state.skipped_cycle_key.as_deref() == Some(sched.cycle_key.as_str()) {
                state.skipped_cycle_key = None;
            }
            state.last_auto_cycle_key = Some(sched.cycle_key.clone());
            return (ManualTransitionOutcome::ResumedAutoSwitch, config_changed);
        }

        let cycle_changed = state.manual_pause_cycle_key.as_deref() != Some(sched.cycle_key.as_str());
        state.manual_pause_theme = Some(target);
        state.manual_pause_cycle_key = Some(sched.cycle_key.clone());
        return (
            if cycle_changed {
                ManualTransitionOutcome::RemainedPausedNewCycle
            } else {
                ManualTransitionOutcome::None
            },
            config_changed,
        );
    }

    (ManualTransitionOutcome::None, config_changed)
}

pub fn cleanup_expired_state(state: &mut AppState, now: i64, sched: &SolarSchedule) -> bool {
    let mut changed = false;
    if state
        .override_cycle_key
        .as_deref()
        .is_some_and(|k| k != sched.cycle_key)
    {
        state.override_cycle_key = None;
        state.override_theme = None;
        changed = true;
    }
    if state
        .skipped_cycle_key
        .as_deref()
        .is_some_and(|k| k != sched.cycle_key && k != sched.next_target_key)
    {
        state.skipped_cycle_key = None;
        changed = true;
    }
    if state.postponed_until_utc.is_some_and(|p| now >= p) {
        state.postponed_until_utc = None;
        changed = true;
    }
    changed
}

pub fn build_tray_tooltip(
    status_text: &str,
    sched: &SolarSchedule,
    cfg: &AppConfig,
    tz: TzMode,
) -> String {
    let (sunrise_ms, sunset_ms) = sched.display_sun_times();
    let sunrise_hhmm = format_hh_mm_local(sunrise_ms, tz);
    let sunset_hhmm = format_hh_mm_local(sunset_ms, tz);
    let gpu_on = if cfg.gpu_monitoring_enabled {
        "开"
    } else {
        "关"
    };
    let notify_on = if cfg.pre_switch_notify_enabled {
        "开"
    } else {
        "关"
    };

    let full = format!(
        "SolarSwitch\n状态：{status_text}\n日出 {sunrise_hhmm} (浅) · 日落 {sunset_hhmm} (深)\nGPU ≥{}% 顺延：{gpu_on}\n切换前 {} 分钟提醒：{notify_on}",
        cfg.gpu_threshold_percent, cfg.notify_minutes_before
    );
    full.chars().take(127).collect()
}

pub fn build_snapshot(
    now: i64,
    current: ThemeMode,
    sched: SolarSchedule,
    config: &AppConfig,
    state: &AppState,
    last_gpu_percent: Option<f64>,
    next_gpu_retry_utc_ms: Option<i64>,
    tz: TzMode,
) -> StatusSnapshot {
    let theme_str = if current == ThemeMode::Dark {
        "深色"
    } else {
        "浅色"
    };
    let next_str = if sched.next_theme == ThemeMode::Dark {
        "深色"
    } else {
        "浅色"
    };
    let is_overridden = state.override_cycle_key.as_deref() == Some(sched.cycle_key.as_str());
    let is_postponed = state.postponed_until_utc.is_some_and(|p| p > now);
    let is_skipped = state.skipped_cycle_key.as_deref() == Some(sched.cycle_key.as_str())
        || state.skipped_cycle_key.as_deref() == Some(sched.next_target_key.as_str());
    let paused_badge = !config.auto_switch_enabled
        || is_overridden
        || is_postponed
        || is_skipped
        || next_gpu_retry_utc_ms.is_some();

    let (status, menu_status) = if !config.auto_switch_enabled {
        if state.paused_by_manual_switch {
            if config.resume_auto_on_switch_back && current != sched.scheduled_theme {
                let resume_target = if sched.scheduled_theme == ThemeMode::Dark {
                    "深色"
                } else {
                    "浅色"
                };
                (
                    format!("{theme_str} · 已暂停自动 (切回{resume_target}恢复)"),
                    format!("当前：{theme_str}（已暂停，切回{resume_target}恢复）"),
                )
            } else {
                (
                    format!("{theme_str} · 自动已暂停"),
                    format!("当前：{theme_str}（自动已暂停）"),
                )
            }
        } else {
            (
                format!("{theme_str} · 已关闭自动"),
                format!("当前：{theme_str}（已关闭自动）"),
            )
        }
    } else if let (Some(gpu_at), Some(gpu)) = (next_gpu_retry_utc_ms, last_gpu_percent) {
        let gpu_hhmm = format_hh_mm_local(gpu_at, tz);
        (
            format!("{theme_str} · GPU {gpu:.0}% ({gpu_hhmm} 重试)"),
            format!("当前：{theme_str} · GPU {gpu:.0}%"),
        )
    } else if is_postponed {
        let until = format_hh_mm_local(state.postponed_until_utc.unwrap(), tz);
        (
            format!("{theme_str} · 推迟至 {until}"),
            format!("当前：{theme_str} · 推迟至 {until}"),
        )
    } else if is_skipped {
        (
            format!("{theme_str} · 已跳过本次"),
            format!("当前：{theme_str}（已跳过本次）"),
        )
    } else if is_overridden {
        let resume_at = format_hh_mm_local(sched.next_transition_utc_ms, tz);
        (
            format!("{theme_str} · 临时 ({resume_at} 恢复)"),
            format!("当前：{theme_str}（临时，{resume_at} 恢复）"),
        )
    } else {
        let next_hhmm = format_hh_mm_local(sched.next_transition_utc_ms, tz);
        (
            format!("{theme_str} · {next_hhmm} 切{next_str}"),
            format!("当前：{theme_str}（自动）"),
        )
    };

    let tooltip_text = build_tray_tooltip(&status, &sched, config, tz);
    StatusSnapshot {
        current_theme: current,
        schedule: sched,
        status_text: status,
        menu_status_text: menu_status,
        tooltip_text,
        is_paused_or_overridden: paused_badge,
        is_auto_enabled: config.auto_switch_enabled,
        gpu_monitoring_enabled: config.gpu_monitoring_enabled,
        gpu_threshold_percent: config.gpu_threshold_percent,
        pre_switch_notify_enabled: config.pre_switch_notify_enabled,
        notify_minutes_before: config.notify_minutes_before,
        switch_cursors: config.switch_cursors,
        light_cursor_scheme: config.light_cursor_scheme.clone(),
        dark_cursor_scheme: config.dark_cursor_scheme.clone(),
    }
}

pub fn parse_postpone_minutes(uri_remainder: &str) -> i32 {
    let lower = uri_remainder.to_ascii_lowercase();
    let Some(q) = lower.find("min=") else {
        return 60;
    };
    let tail = &uri_remainder[q + 4..];
    let end = tail.find(['&', '/', '#']).unwrap_or(tail.len());
    tail[..end]
        .parse::<i32>()
        .ok()
        .filter(|&m| m > 0)
        .unwrap_or(60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time_util::local_ymd_hms_to_utc_ms;

    const LAT: f64 = 39.9042;
    const LON: f64 = 116.4074;
    const CHINA_TZ: TzMode = TzMode::FixedOffsetMinutes(8 * 60);

    #[test]
    fn postpone_parsing_matches_csharp() {
        assert_eq!(parse_postpone_minutes("postpone?min=45/"), 45);
        assert_eq!(parse_postpone_minutes("postpone?min=60"), 60);
        assert_eq!(parse_postpone_minutes("postpone"), 60);
    }

    #[test]
    fn temporary_switch_pause_and_resume_matrix() {
        let mut cfg = AppConfig::default();
        let mut state = AppState::default();
        let night_time = local_ymd_hms_to_utc_ms(2026, 12, 12, 23, 55, 0, CHINA_TZ);
        let night_sched = solar::evaluate(night_time, LAT, LON, 0, 0, CHINA_TZ);

        // 10a
        let (o_pause, c1) =
            apply_manual_state_transition(&mut cfg, &mut state, &night_sched, ThemeMode::Light);
        let snap1 = build_snapshot(
            night_time,
            ThemeMode::Light,
            night_sched.clone(),
            &cfg,
            &state,
            None,
            None,
            CHINA_TZ,
        );
        assert_eq!(o_pause, ManualTransitionOutcome::PausedByManualSwitch);
        assert!(c1 && !cfg.auto_switch_enabled && state.paused_by_manual_switch);
        assert_eq!(snap1.menu_status_text, "当前：浅色（已暂停，切回深色恢复）");
        assert!(snap1.tooltip_text.starts_with("SolarSwitch\n"));
        assert!(snap1.tooltip_text.chars().count() <= 127);

        // 10b
        let (o_resume, c2) =
            apply_manual_state_transition(&mut cfg, &mut state, &night_sched, ThemeMode::Dark);
        let snap2 = build_snapshot(
            night_time,
            ThemeMode::Dark,
            night_sched.clone(),
            &cfg,
            &state,
            None,
            None,
            CHINA_TZ,
        );
        assert_eq!(o_resume, ManualTransitionOutcome::ResumedAutoSwitch);
        assert!(c2 && cfg.auto_switch_enabled && !state.paused_by_manual_switch);
        assert_eq!(snap2.menu_status_text, "当前：深色（自动）");

        // 10c
        let _ = apply_manual_state_transition(&mut cfg, &mut state, &night_sched, ThemeMode::Light);
        let next_day = local_ymd_hms_to_utc_ms(2026, 12, 13, 9, 0, 0, CHINA_TZ);
        let next_day_sched = solar::evaluate(next_day, LAT, LON, 0, 0, CHINA_TZ);
        cleanup_expired_state(&mut state, next_day, &next_day_sched);
        let snap_day = build_snapshot(
            next_day,
            ThemeMode::Light,
            next_day_sched.clone(),
            &cfg,
            &state,
            None,
            None,
            CHINA_TZ,
        );
        assert!(state.paused_by_manual_switch);
        assert_eq!(snap_day.menu_status_text, "当前：浅色（自动已暂停）");

        let (o_day_dark, _) =
            apply_manual_state_transition(&mut cfg, &mut state, &next_day_sched, ThemeMode::Dark);
        assert_eq!(o_day_dark, ManualTransitionOutcome::RemainedPausedNewCycle);
        assert!(!cfg.auto_switch_enabled && state.paused_by_manual_switch);

        let (o_day_resume, _) = apply_manual_state_transition(
            &mut cfg,
            &mut state,
            &next_day_sched,
            ThemeMode::Light,
        );
        assert_eq!(o_day_resume, ManualTransitionOutcome::ResumedAutoSwitch);
        assert!(cfg.auto_switch_enabled && !state.paused_by_manual_switch);

        // 10d
        cfg.auto_switch_enabled = false;
        clear_manual_pause_and_overrides(&mut state);
        let (oe1, ec1) =
            apply_manual_state_transition(&mut cfg, &mut state, &night_sched, ThemeMode::Light);
        let (oe2, ec2) =
            apply_manual_state_transition(&mut cfg, &mut state, &night_sched, ThemeMode::Dark);
        let exp_snap = build_snapshot(
            night_time,
            ThemeMode::Dark,
            night_sched,
            &cfg,
            &state,
            None,
            None,
            CHINA_TZ,
        );
        assert_eq!(oe1, ManualTransitionOutcome::None);
        assert_eq!(oe2, ManualTransitionOutcome::None);
        assert!(!ec1 && !ec2 && !cfg.auto_switch_enabled);
        assert_eq!(exp_snap.menu_status_text, "当前：深色（已关闭自动）");
    }
}
