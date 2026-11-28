//! Global hotkeys (*Settings → Hotkeys*): one per preset, next/previous
//! preset, and Mute to me. libobs does not persist frontend hotkeys, so
//! their bindings are kept in the preset store. UI thread only; the
//! callbacks only queue work for the UI thread.

use std::cell::RefCell;
use std::ffi::CString;

use obs_rs::data::{DataArray, DataObj};
use obs_rs::hotkey::FrontendHotkey;

use crate::preset::Store;
use crate::state;

thread_local! {
    static HOTKEYS: RefCell<Vec<(String, FrontendHotkey)>> = const { RefCell::new(Vec::new()) };
}

fn on_press(action: impl Fn() + Send + Sync + 'static) -> impl FnMut(bool) + Send + 'static {
    let action = std::sync::Arc::new(action);
    move |pressed| {
        if pressed {
            let action = std::sync::Arc::clone(&action);
            obs_rs::task::queue_ui_task(move || action());
        }
    }
}

fn register(
    name: &str,
    description: &str,
    callback: impl FnMut(bool) + Send + 'static,
) -> Option<(String, FrontendHotkey)> {
    let (Ok(c_name), Ok(c_description)) = (CString::new(name), CString::new(description)) else {
        return None;
    };
    Some((
        name.to_owned(),
        FrontendHotkey::register(&c_name, &c_description, callback),
    ))
}

/// (Re)registers every hotkey for the presets in `store`, keeping the
/// bindings of hotkeys that already existed.
pub fn register_all(store: &mut Store) {
    save_bindings(store);
    HOTKEYS.take();
    let mut hotkeys = Vec::new();
    hotkeys.extend(register(
        "canvas_presets.next",
        "Canvas preset: next",
        on_press(|| state::step_preset(1)),
    ));
    hotkeys.extend(register(
        "canvas_presets.previous",
        "Canvas preset: previous",
        on_press(|| state::step_preset(-1)),
    ));
    hotkeys.extend(register(
        "canvas_presets.mute_to_me",
        "Canvas presets: Mute to me on/off",
        on_press(state::toggle_mute),
    ));
    for preset in &store.presets {
        let id = preset.id.clone();
        hotkeys.extend(register(
            &format!("canvas_presets.apply.{}", preset.id),
            &format!("Canvas preset: {}", preset.name),
            on_press(move || state::request(&id)),
        ));
    }
    for (name, hotkey) in &hotkeys {
        if let Some(bindings) = store.hotkeys.get(name).and_then(from_json) {
            hotkey.load(&bindings);
        }
    }
    HOTKEYS.set(hotkeys);
}

/// Copies the current key bindings into `store` (to be saved with it).
pub fn save_bindings(store: &mut Store) {
    HOTKEYS.with_borrow(|hotkeys| {
        for (name, hotkey) in hotkeys {
            if let Some(json) = hotkey.save().as_ref().and_then(to_json) {
                store.hotkeys.insert(name.clone(), json);
            }
        }
    });
}

/// Unregisters everything; call on `Exit` after saving the bindings.
pub fn clear() {
    HOTKEYS.take();
}

const BINDINGS: &std::ffi::CStr = c"bindings";

fn to_json(bindings: &DataArray<'_>) -> Option<serde_json::Value> {
    let mut wrapper = DataObj::new();
    wrapper.set_array(BINDINGS, bindings);
    serde_json::from_str::<serde_json::Value>(&wrapper.get_json()?)
        .ok()?
        .get("bindings")
        .cloned()
}

fn from_json(value: &serde_json::Value) -> Option<DataArray<'static>> {
    let text = serde_json::json!({ "bindings": value }).to_string();
    let wrapper = DataObj::from_json(CString::new(text).ok()?)?;
    wrapper.get::<DataArray<'static>>(BINDINGS)
}
