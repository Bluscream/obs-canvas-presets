//! "Mute to me": silences OBS's audio monitoring (what plays to the user's
//! own speakers or headphones) without touching the recorded or streamed
//! mix.
//!
//! - A *Monitor and Output* source gets monitoring turned off; its audio
//!   stays in the output mix.
//! - A *Monitor Only* source is muted; OBS leaves it out of outputs anyway.
//!
//! Before changing a source its original state is written to the source's
//! private settings (saved with the scene collection), so turning the
//! control off, closing OBS or starting after a crash restores it exactly.
//! Sources that start monitoring while the control is on are suppressed as
//! well. Only one OBS instance may use it at a time (a lock file), so two
//! instances never fight over the same recovery state.
//!
//! UI thread only, except the signal callbacks, which only queue work.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::CStr;
use std::fs::File;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use obs_rs::frontend;
use obs_rs::signal::{self, SignalConnection};
use obs_rs::source::{MonitoringType, SourceRef};
use serde::{Deserialize, Serialize};

/// Private-settings key holding a suppressed source's original state.
const RECOVERY_KEY: &CStr = c"canvas_presets_mute";

/// What the dock shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Off,
    /// On, with this many sources silenced.
    Muted(usize),
    /// On, but nothing is monitored yet; new monitoring is suppressed.
    Armed,
    /// A source could not be changed or restored.
    Error(String),
    /// Another OBS instance owns the control.
    Unavailable,
}

/// A source's state before suppression.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Original {
    monitoring: MonitoringKind,
    muted: bool,
}

/// Serializable mirror of [`MonitoringType`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum MonitoringKind {
    None,
    MonitorOnly,
    MonitorAndOutput,
}

impl From<MonitoringType> for MonitoringKind {
    fn from(value: MonitoringType) -> Self {
        match value {
            MonitoringType::None => Self::None,
            MonitoringType::MonitorOnly => Self::MonitorOnly,
            MonitoringType::MonitorAndOutput => Self::MonitorAndOutput,
        }
    }
}

impl From<MonitoringKind> for MonitoringType {
    fn from(value: MonitoringKind) -> Self {
        match value {
            MonitoringKind::None => Self::None,
            MonitoringKind::MonitorOnly => Self::MonitorOnly,
            MonitoringKind::MonitorAndOutput => Self::MonitorAndOutput,
        }
    }
}

/// What suppressing a source in a given state means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Suppression {
    /// Not monitored: nothing to do.
    Nothing,
    /// Turn monitoring off.
    StopMonitoring,
    /// Mute the source.
    Mute,
}

fn suppression(monitoring: MonitoringType) -> Suppression {
    match monitoring {
        MonitoringType::None => Suppression::Nothing,
        MonitoringType::MonitorAndOutput => Suppression::StopMonitoring,
        MonitoringType::MonitorOnly => Suppression::Mute,
    }
}

/// Per-source `audio_monitoring` connections, keyed by the source pointer.
/// Shared with `source_destroy`, which may run on any thread and must drop
/// a connection before libobs frees the source's signal handler.
static WATCHED: Mutex<Option<HashMap<usize, SignalConnection>>> = Mutex::new(None);

fn watched<R>(f: impl FnOnce(&mut HashMap<usize, SignalConnection>) -> R) -> R {
    f(WATCHED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(HashMap::new))
}

thread_local! {
    /// Set while this module changes a source, so the resulting
    /// `audio_monitoring` signal (emitted synchronously) is ignored.
    static CHANGING: Cell<bool> = const { Cell::new(false) };
    static MUTE: RefCell<Mute> = RefCell::new(Mute::default());
}

#[derive(Default)]
struct Mute {
    /// Held for the life of the process once acquired.
    guard: Option<File>,
    unavailable: bool,
    active: bool,
    error: Option<String>,
    global: Vec<SignalConnection>,
}

/// Takes the single-instance lock in the plugin's config directory and
/// restores sources an interrupted run left suppressed. Call once the
/// scene collection is loaded.
pub fn init(lock_path: &Path) {
    let locked = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock_path)
        .and_then(|file| {
            file.try_lock()
                .map(|()| file)
                .map_err(std::io::Error::other)
        });
    MUTE.with_borrow_mut(|mute| match locked {
        Ok(file) => mute.guard = Some(file),
        Err(err) => {
            log::warn!(
                "[canvas-presets] Mute to me unavailable, another OBS instance owns it: {err}"
            );
            mute.unavailable = true;
        }
    });
    recover();
}

/// Restores every source that still carries recovery data (after a crash,
/// or after a scene collection loaded). Only the lock owner does this.
pub fn recover() {
    if MUTE.with_borrow(|mute| mute.guard.is_none() || mute.active) {
        return;
    }
    let restored = SourceRef::inputs().iter().filter(|s| restore(s)).count();
    if restored > 0 {
        log::info!("[canvas-presets] restored monitoring of {restored} source(s) left muted");
        frontend::save();
    }
}

pub fn status() -> Status {
    MUTE.with_borrow(|mute| {
        if mute.unavailable {
            Status::Unavailable
        } else if let Some(error) = &mute.error {
            Status::Error(error.clone())
        } else if !mute.active {
            Status::Off
        } else {
            match SourceRef::inputs()
                .iter()
                .filter(|s| original(s).is_some())
                .count()
            {
                0 => Status::Armed,
                n => Status::Muted(n),
            }
        }
    })
}

/// Turns the control on or off.
pub fn set_active(active: bool) {
    let allowed = MUTE.with_borrow(|mute| mute.guard.is_some() && mute.active != active);
    if !allowed {
        return;
    }
    if active {
        MUTE.with_borrow_mut(|mute| {
            mute.active = true;
            mute.error = None;
            mute.global = watch_new_sources();
        });
        for source in SourceRef::inputs() {
            watch(&source);
            suppress(&source);
        }
    } else {
        MUTE.with_borrow_mut(|mute| {
            mute.active = false;
            mute.error = None;
            mute.global.clear();
        });
        watched(HashMap::clear);
        for source in SourceRef::inputs() {
            restore(&source);
        }
    }
    frontend::save();
}

pub fn is_active() -> bool {
    MUTE.with_borrow(|mute| mute.active)
}

fn original(source: &SourceRef) -> Option<Original> {
    let settings = source.private_settings().ok()?;
    let json = settings.get::<std::ffi::CString>(RECOVERY_KEY)?;
    serde_json::from_slice(json.as_bytes()).ok()
}

fn record_error(message: String) {
    log::warn!("[canvas-presets] Mute to me: {message}");
    MUTE.with_borrow_mut(|mute| mute.error = Some(message));
}

fn while_changing(f: impl FnOnce()) {
    CHANGING.set(true);
    f();
    CHANGING.set(false);
}

/// Silences `source` if it is monitored and not already suppressed. The
/// recovery data is written before the change.
fn suppress(source: &SourceRef) {
    let monitoring = source.monitoring_type();
    let action = suppression(monitoring);
    if action == Suppression::Nothing || original(source).is_some() {
        return;
    }
    let state = Original {
        monitoring: monitoring.into(),
        muted: source.muted(),
    };
    let json = serde_json::to_string(&state)
        .ok()
        .and_then(|json| std::ffi::CString::new(json).ok());
    let (Ok(mut settings), Some(json)) = (source.private_settings(), json) else {
        return record_error("could not store a source's state".into());
    };
    settings.set_string(RECOVERY_KEY, &json);
    while_changing(|| match action {
        Suppression::StopMonitoring => source.set_monitoring_type(MonitoringType::None),
        Suppression::Mute => source.set_muted(true),
        Suppression::Nothing => {}
    });
    let silenced = match action {
        Suppression::StopMonitoring => source.monitoring_type() == MonitoringType::None,
        Suppression::Mute => source.muted(),
        Suppression::Nothing => true,
    };
    if !silenced {
        record_error(format!("{} could not be silenced", name(source)));
    }
}

/// Puts `source` back as recorded; returns whether it had recovery data.
fn restore(source: &SourceRef) -> bool {
    let Some(state) = original(source) else {
        return false;
    };
    while_changing(|| {
        source.set_monitoring_type(state.monitoring.into());
        source.set_muted(state.muted);
    });
    if source.monitoring_type() == MonitoringType::from(state.monitoring) {
        if let Ok(mut settings) = source.private_settings() {
            settings.remove(RECOVERY_KEY);
        }
    } else {
        record_error(format!("{} could not be restored", name(source)));
    }
    true
}

fn name(source: &SourceRef) -> String {
    source.name().map_or_else(
        |_| "a source".into(),
        |n| format!("\"{}\"", n.to_string_lossy()),
    )
}

/// Suppresses a source that starts monitoring while the control is on (the
/// user changed it, or a new source loaded with monitoring).
fn on_monitoring_changed(source: &SourceRef) {
    if !is_active() {
        return;
    }
    if let Some(state) = original(source) {
        // The user picked a new monitoring mode for a silenced source:
        // remember it as the one to restore, keep the source silent.
        let now = source.monitoring_type();
        if now != MonitoringType::None && MonitoringKind::from(now) != state.monitoring {
            if let Ok(mut settings) = source.private_settings() {
                settings.remove(RECOVERY_KEY);
            }
            suppress(source);
        }
        return;
    }
    suppress(source);
}

/// Connects to `source`'s `audio_monitoring` signal.
fn watch(source: &SourceRef) {
    let key = source.id();
    let connection = source.connect_signal(c"audio_monitoring", |call| {
        if CHANGING.get() {
            return;
        }
        if let Some(source) = call.source(c"source") {
            let weak = source.downgrade();
            obs_rs::task::queue_ui_task(move || {
                if let Some(source) = weak.upgrade() {
                    on_monitoring_changed(&source);
                }
            });
        }
    });
    if let Some(connection) = connection {
        watched(|map| map.insert(key, connection));
    }
}

/// Watches sources created while on, and forgets destroyed ones before
/// libobs frees their signal handlers.
fn watch_new_sources() -> Vec<SignalConnection> {
    let created = signal::connect_global(c"source_create", |call| {
        if let Some(source) = call.source(c"source") {
            let weak = source.downgrade();
            obs_rs::task::queue_ui_task(move || {
                if let Some(source) = weak.upgrade()
                    && is_active()
                {
                    watch(&source);
                    suppress(&source);
                }
            });
        }
    });
    let destroyed = signal::connect_global(c"source_destroy", |call| {
        if let Some(ptr) = call.ptr(c"source") {
            // Runs on the destroying thread, before the handler is freed. The
            // address is only compared with `SourceRef::id`, never dereferenced.
            watched(|map| map.remove(&(ptr as usize)));
        }
    });
    created.into_iter().chain(destroyed).collect()
}

/// Restores everything and lets go of signals; call on `Exit`.
pub fn shutdown() {
    set_active(false);
    MUTE.with_borrow_mut(|mute| mute.global.clear());
    watched(HashMap::clear);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suppression_matches_the_monitoring_mode() {
        assert_eq!(suppression(MonitoringType::None), Suppression::Nothing);
        assert_eq!(
            suppression(MonitoringType::MonitorAndOutput),
            Suppression::StopMonitoring
        );
        assert_eq!(suppression(MonitoringType::MonitorOnly), Suppression::Mute);
    }

    #[test]
    fn recovery_data_round_trips() {
        let state = Original {
            monitoring: MonitoringKind::MonitorOnly,
            muted: false,
        };
        let json = serde_json::to_string(&state).unwrap();
        assert_eq!(json, r#"{"monitoring":"monitor_only","muted":false}"#);
        assert_eq!(serde_json::from_str::<Original>(&json).unwrap(), state);
    }
}
