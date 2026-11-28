//! The plugin's UI-thread state: the preset store, the pending video change
//! and the status line, plus the handlers behind scene switches, hotkeys,
//! dock buttons and OBS's output events.

use std::cell::RefCell;
use std::fmt::Write as _;
use std::path::PathBuf;

use obs_rs::frontend;

use crate::plan::{self, Action, Pending, Step};
use crate::preset::Store;
use crate::{LOG_PREFIX, apply, dock, hotkeys, mute, scenes};

struct State {
    store: Store,
    path: PathBuf,
    pending: Option<Pending>,
    /// The preset last applied, for next/previous.
    active: Option<String>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with_borrow_mut(|state| state.as_mut().map(f))
}

/// Loads the presets and registers the hotkeys.
pub fn init(path: PathBuf) {
    let mut store = Store::load(&path).unwrap_or_else(|err| {
        log::warn!(
            "{LOG_PREFIX} could not read {}: {err}; starting empty",
            path.display()
        );
        Store::default()
    });
    hotkeys::register_all(&mut store);
    STATE.set(Some(State {
        store,
        path,
        pending: None,
        active: None,
    }));
}

/// Read-only access for the dock.
pub fn store<R>(f: impl FnOnce(&Store) -> R) -> Option<R> {
    STATE.with_borrow(|state| state.as_ref().map(|s| f(&s.store)))
}

/// Changes the store, saves it and re-registers hotkeys if presets changed.
pub fn edit_store(f: impl FnOnce(&mut Store)) {
    let result = with(|state| {
        let before: Vec<(String, String)> = names(&state.store);
        f(&mut state.store);
        if names(&state.store) != before {
            hotkeys::register_all(&mut state.store);
        }
        state.store.save(&state.path)
    });
    if let Some(Err(err)) = result {
        status(&format!("Could not save the presets: {err}."), true);
    }
}

fn names(store: &Store) -> Vec<(String, String)> {
    store
        .presets
        .iter()
        .map(|p| (p.id.clone(), p.name.clone()))
        .collect()
}

fn status(text: &str, alert: bool) {
    if alert {
        log::warn!("{LOG_PREFIX} {text}");
    } else {
        log::info!("{LOG_PREFIX} {text}");
    }
    dock::set_status(text, alert);
}

/// `SceneChanged`: apply the new program scene's preset, or the default
/// preset for a scene without one; with neither, video stays as it is.
pub fn on_scene_changed() {
    let Some(scene) = frontend::current_scene() else {
        return;
    };
    let own = scenes::preset_of(&scene);
    let id = with(|state| state.store.for_scene(own.as_deref()).map(|p| p.id.clone())).flatten();
    if let Some(id) = id {
        request(&id);
    }
    dock::refresh();
}

/// Applies preset `id` now, or queues it while outputs run.
pub fn request(id: &str) {
    let Some((name, restart)) = with(|state| {
        state
            .store
            .get(id)
            .map(|p| (p.name.clone(), state.store.restart_recording))
    })
    .flatten() else {
        status(&format!("Preset {id} no longer exists."), true);
        return;
    };
    let outputs = apply::outputs();
    match plan::action(outputs, restart) {
        Action::ApplyNow => {
            with(|state| state.pending = None);
            apply_now(id);
        }
        Action::RestartRecording => {
            with(|state| state.pending = Some(Pending::RestartingRecording(id.to_owned())));
            status(
                &format!("Restarting the recording to apply \"{name}\"…"),
                false,
            );
            frontend::recording_stop();
        }
        Action::Queue => {
            with(|state| state.pending = Some(Pending::Queued(id.to_owned())));
            status(
                &format!(
                    "\"{name}\" is queued until {} stops: OBS cannot change video while outputs run.",
                    outputs.describe()
                ),
                false,
            );
        }
    }
}

fn apply_now(id: &str) {
    let Some(preset) = with(|state| state.store.get(id).cloned()).flatten() else {
        return;
    };
    let old = apply::current_video();
    match apply::preset(&preset, old.as_ref()) {
        Ok(notes) => {
            with(|state| state.active = Some(id.to_owned()));
            let mut text = format!("Applied \"{}\": {}.", preset.name, preset.video);
            if preset.keep_layout
                && let Some(old) = old
                && old.canvas != preset.video.canvas
            {
                let n = scenes::rescale_scenes(id, old.canvas, preset.video.canvas);
                // Writing to a String cannot fail.
                let _ = write!(text, " Rescaled {n} scene(s).");
            }
            for note in &notes {
                let _ = write!(text, " Note: {note}.");
            }
            status(&text, !notes.is_empty());
        }
        Err(err) => status(
            &format!("Could not apply \"{}\": {err}.", preset.name),
            true,
        ),
    }
    dock::refresh();
}

/// Any `*Stopped` output event: apply a pending change once all stopped.
pub fn on_output_stopped() {
    let Some(pending) = with(|state| state.pending.clone()).flatten() else {
        return;
    };
    match plan::on_output_stopped(&pending, apply::outputs()) {
        Step::Wait => {}
        Step::Apply(id) => {
            with(|state| state.pending = None);
            apply_now(&id);
        }
        Step::ApplyAndRestartRecording(id) => {
            with(|state| state.pending = None);
            apply_now(&id);
            frontend::recording_start();
        }
    }
}

/// Next (`1`) or previous (`-1`) preset.
pub fn step_preset(step: isize) {
    let next = with(|state| {
        state
            .store
            .neighbour(state.active.as_deref(), step)
            .map(|p| p.id.clone())
    })
    .flatten();
    if let Some(id) = next {
        request(&id);
    }
}

pub fn toggle_mute() {
    mute::set_active(!mute::is_active());
    dock::refresh();
}

/// Text for the dock: what is pending, if anything.
pub fn pending_text() -> Option<String> {
    with(|state| {
        let id = match state.pending.as_ref()? {
            Pending::Queued(id) | Pending::RestartingRecording(id) => id,
        };
        state
            .store
            .get(id)
            .map(|p| format!("Waiting to apply \"{}\".", p.name))
    })
    .flatten()
}

/// `Exit`: save hotkey bindings and the store, drop hotkeys.
pub fn shutdown() {
    with(|state| {
        hotkeys::save_bindings(&mut state.store);
        if let Err(err) = state.store.save(&state.path) {
            log::warn!("{LOG_PREFIX} could not save the presets: {err}");
        }
    });
    hotkeys::clear();
    STATE.take();
}
