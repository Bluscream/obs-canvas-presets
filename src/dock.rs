//! The "Canvas Presets" dock: status, Mute to me, which preset the scenes
//! use, and an editor for the presets.
//!
//! # Widget lifetime
//!
//! Every qtrs wrapper is dropped on `Event::Exit` ([`release`]), while
//! OBS's widgets still exist; `obs_module_unload` only forgets them
//! ([`leak`]) and never calls into Qt, because by then the
//! `QApplication` may be gone. Layouts own the widgets added to them, so
//! widgets the dock reads later are looked up once by object name.

use std::cell::{Cell, RefCell};

use obs_rs::frontend::{self, OwnedQtPtr};
use obs_rs::source::monitoring;
use qtrs::{
    AsWidget, CheckBox, ComboBox, FoundWidget, GridLayout, GroupBox, HBoxLayout, Label, LineEdit,
    PushButton, VBoxLayout, Widget, WidgetKind,
};

use crate::preset::{Overrides, RecordingFormat};
use crate::video::{Fps, Resolution, Video};
use crate::{LOG_PREFIX, mute, scenes, state};

const DOCK_ID: &str = "obs-canvas-presets";
const DOCK_TITLE: &str = "Canvas Presets";
const NONE: &str = "(none)";
const UNCHANGED: &str = "(unchanged)";
const ALERT_STYLE: &str = "QLabel#status { color: #e5484d; font-weight: bold; }";

/// Looked-up handles first: field order is drop order.
struct Ui {
    status: Label,
    mute_status: Label,
    pending: Label,
    scene: ComboBox,
    scene_preset: ComboBox,
    preset: ComboBox,
    name: LineEdit,
    canvas: LineEdit,
    output: LineEdit,
    fps: LineEdit,
    keep_layout: CheckBox,
    is_default: CheckBox,
    folder: LineEdit,
    format: ComboBox,
    tracks: LineEdit,
    bitrate: LineEdit,
    device: ComboBox,
    restart: CheckBox,
    _layouts: Vec<Box<dyn std::any::Any>>,
    root: Widget,
}

thread_local! {
    static DOCK: RefCell<Option<Ui>> = const { RefCell::new(None) };
    /// Set while the dock refills its combo boxes, whose change signals fire
    /// synchronously and must not be treated as user input.
    static REFILLING: Cell<bool> = const { Cell::new(false) };
}

/// Runs `f` with the dock unless it is gone or already in use (a signal
/// fired while the dock was being updated).
fn with_ui<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    DOCK.with(|dock| dock.try_borrow_mut().ok()?.as_mut().map(f))
}

fn button(text: &str, action: impl Fn() + 'static) -> PushButton {
    PushButton::new(text).on_clicked(action).build()
}

fn named<T: AsWidget>(widget: T, name: &str) -> T {
    widget.set_object_name(name);
    widget
}

fn row(widgets: Vec<Box<dyn AsWidget>>) -> (Widget, HBoxLayout) {
    let row = Widget::new().build();
    let mut layout = HBoxLayout::with_parent(&row);
    layout.set_contents_margins(0, 0, 0, 0);
    for widget in widgets {
        layout.add_widget(widget);
    }
    (row, layout)
}

fn editor(layouts: &mut Vec<Box<dyn std::any::Any>>) -> GroupBox {
    let group = GroupBox::new("Preset").build();
    let mut grid = GridLayout::with_parent(&group);
    let mut r = 0;
    let mut add = |label: &str, widget: Box<dyn AsWidget>| {
        grid.add(Label::new(label).build(), r, 0, 1, 1);
        grid.add_widget(widget, r, 1, 1, 1);
        r += 1;
    };
    add("Name", Box::new(named(LineEdit::new("").build(), "name")));
    add(
        "Canvas (base)",
        Box::new(named(LineEdit::new("").build(), "canvas")),
    );
    add(
        "Output (scaled)",
        Box::new(named(LineEdit::new("").build(), "output")),
    );
    add(
        "FPS (60, 29.97, 30000/1001)",
        Box::new(named(LineEdit::new("").build(), "fps")),
    );
    add(
        "",
        Box::new(named(
            CheckBox::new("Keep the scenes' layout when the canvas changes").build(),
            "keep_layout",
        )),
    );
    add(
        "",
        Box::new(named(
            CheckBox::new("Default: also used by scenes without a preset").build(),
            "is_default",
        )),
    );
    add(
        "Recording folder",
        Box::new(named(LineEdit::new("").build(), "folder")),
    );
    let format = named(ComboBox::new().build(), "format");
    format.add_item(UNCHANGED);
    for f in RecordingFormat::ALL {
        format.add_item(f.config_value());
    }
    add("Recording format", Box::new(format));
    add(
        "Recording tracks (e.g. 1,2)",
        Box::new(named(LineEdit::new("").build(), "tracks")),
    );
    add(
        "Recording bitrate (kbit/s)",
        Box::new(named(LineEdit::new("").build(), "bitrate")),
    );
    add(
        "Monitoring device",
        Box::new(named(ComboBox::new().build(), "device")),
    );
    let (buttons, buttons_layout) = row(vec![
        Box::new(button("Save preset", save_preset)),
        Box::new(button("Apply now", apply_selected)),
    ]);
    grid.add(buttons, r, 0, 1, 2);
    layouts.push(Box::new(buttons_layout));
    layouts.push(Box::new(grid));
    group
}

fn build() -> Option<Ui> {
    let mut root = Widget::new().build();
    let mut main = VBoxLayout::with_parent(&root);
    let mut layouts: Vec<Box<dyn std::any::Any>> = Vec::new();
    main.add(named(Label::new("Ready.").build(), "status"));
    main.add(named(Label::new("").build(), "pending"));

    let (mute_row, mute_layout) = row(vec![
        Box::new(button("Mute to me on/off", state::toggle_mute)),
        Box::new(named(Label::new("").build(), "mute_status")),
    ]);
    main.add(mute_row);
    layouts.push(Box::new(mute_layout));

    let (scene_row, scene_layout) = row(vec![
        Box::new(Label::new("Scene").build()),
        Box::new(named(ComboBox::new().build(), "scene")),
        Box::new(Label::new("uses").build()),
        Box::new(named(ComboBox::new().build(), "scene_preset")),
        Box::new(button("Set", assign_preset)),
    ]);
    main.add(scene_row);
    layouts.push(Box::new(scene_layout));

    let (preset_row, preset_layout) = row(vec![
        Box::new(named(ComboBox::new().build(), "preset")),
        Box::new(button("New from OBS settings", new_preset)),
        Box::new(button("Delete", delete_preset)),
    ]);
    main.add(preset_row);
    layouts.push(Box::new(preset_layout));
    main.add(editor(&mut layouts));
    main.add(named(
        CheckBox::new("Restart a recording to apply a video change (starts a new file)")
            .on_toggled(set_restart)
            .build(),
        "restart",
    ));
    layouts.push(Box::new(main));
    // OBS reparents the root into its QDockWidget and owns it from here on.
    root.set_has_parent();
    look_up(root, layouts)
}

fn look_up(root: Widget, layouts: Vec<Box<dyn std::any::Any>>) -> Option<Ui> {
    let label = |name| match root.find(WidgetKind::Label, name) {
        Some(FoundWidget::Label(w)) => Some(w),
        _ => None,
    };
    let edit = |name| match root.find(WidgetKind::LineEdit, name) {
        Some(FoundWidget::LineEdit(w)) => Some(w),
        _ => None,
    };
    let combo = |name| match root.find(WidgetKind::ComboBox, name) {
        Some(FoundWidget::ComboBox(w)) => Some(w),
        _ => None,
    };
    let check = |name| match root.find(WidgetKind::CheckBox, name) {
        Some(FoundWidget::CheckBox(w)) => Some(w),
        _ => None,
    };
    let mut ui = Ui {
        status: label("status")?,
        mute_status: label("mute_status")?,
        pending: label("pending")?,
        scene: combo("scene")?,
        scene_preset: combo("scene_preset")?,
        preset: combo("preset")?,
        name: edit("name")?,
        canvas: edit("canvas")?,
        output: edit("output")?,
        fps: edit("fps")?,
        keep_layout: check("keep_layout")?,
        is_default: check("is_default")?,
        folder: edit("folder")?,
        format: combo("format")?,
        tracks: edit("tracks")?,
        bitrate: edit("bitrate")?,
        device: combo("device")?,
        restart: check("restart")?,
        _layouts: layouts,
        root,
    };
    ui.preset.connect_current_index_changed(|_| {
        if !REFILLING.get() {
            load_selected();
        }
    });
    ui.scene.connect_current_index_changed(|_| {
        if !REFILLING.get() {
            show_scene_preset();
        }
    });
    Some(ui)
}

/// Builds the dock and hands it to OBS.
pub fn register() {
    let Some(ui) = build() else {
        log::error!("{LOG_PREFIX} dock widgets not found by name; the dock is not added");
        return;
    };
    // SAFETY: `root` is a live QWidget created on the UI thread, and
    // `set_has_parent` in `build` stops qtrs from deleting it, so OBS becomes
    // its only owner.
    let widget = unsafe { OwnedQtPtr::from_raw(ui.root.widget_ptr().cast()) };
    match frontend::add_dock_by_id(DOCK_ID, DOCK_TITLE, widget) {
        Ok(true) => DOCK.set(Some(ui)),
        Ok(false) => log::warn!("{LOG_PREFIX} a dock with id {DOCK_ID} already exists"),
        Err(err) => log::error!("{LOG_PREFIX} invalid dock id or title: {err}"),
    }
    refresh();
}

pub fn set_status(text: &str, alert: bool) {
    with_ui(|ui| {
        ui.status.set_text(text);
        ui.root
            .set_style_sheet(if alert { ALERT_STYLE } else { "" });
    });
}

fn refill(combo: &ComboBox, items: &[String], keep: &str) {
    combo.clear();
    for item in items {
        combo.add_item(item);
    }
    let index = items.iter().position(|i| i == keep).unwrap_or(0);
    combo.set_current_index(i32::try_from(index).unwrap_or(0));
}

/// Re-reads presets, scenes, devices and the mute state into the widgets.
pub fn refresh() {
    let presets: Vec<String> =
        state::store(|s| s.presets.iter().map(|p| p.name.clone()).collect()).unwrap_or_default();
    let restart = state::store(|s| s.restart_recording).unwrap_or(false);
    let scene_names: Vec<String> = scenes::all().into_iter().map(|(name, _)| name).collect();
    let mut devices = vec![UNCHANGED.to_owned()];
    devices.extend(monitoring::monitoring_devices().into_iter().map(|d| d.name));
    let mute_text = match mute::status() {
        mute::Status::Off => "Off".to_owned(),
        mute::Status::Muted(n) => format!("Muted to you ({n} source(s) silenced)"),
        mute::Status::Armed => "Armed: nothing is monitored yet".to_owned(),
        mute::Status::Error(e) => format!("Mute error: {e}"),
        mute::Status::Unavailable => "Unavailable: another OBS instance uses it".to_owned(),
    };
    let pending = state::pending_text().unwrap_or_default();
    quietly(|| {
        with_ui(|ui| {
            let (preset, scene) = (ui.preset.current_text(), ui.scene.current_text());
            let current_scene = frontend::current_scene()
                .and_then(|s| s.name().ok())
                .map(|n| n.to_string_lossy().into_owned());
            refill(&ui.preset, &presets, &preset);
            refill(
                &ui.scene,
                &scene_names,
                if scene.is_empty() {
                    current_scene.as_deref().unwrap_or("")
                } else {
                    &scene
                },
            );
            let mut choices = vec![NONE.to_owned()];
            choices.extend(presets.iter().cloned());
            let device = ui.device.current_text();
            refill(&ui.scene_preset, &choices, NONE);
            refill(&ui.device, &devices, &device);
            ui.restart.set_checked(restart);
            ui.mute_status.set_text(&mute_text);
            ui.pending.set_text(&pending);
        });
    });
    show_scene_preset();
    load_selected();
}

/// Shows the selected scene's preset in the "uses" box.
fn show_scene_preset() {
    let Some(scene_name) = with_ui(|ui| ui.scene.current_text()) else {
        return;
    };
    let preset_name = scenes::all()
        .into_iter()
        .find(|(name, _)| *name == scene_name)
        .and_then(|(_, scene)| scenes::preset_of(&scene))
        .and_then(|id| state::store(|s| s.get(&id).map(|p| p.name.clone())).flatten())
        .unwrap_or_else(|| NONE.to_owned());
    let mut names = vec![NONE.to_owned()];
    names.extend(
        state::store(|s| s.presets.iter().map(|p| p.name.clone()).collect::<Vec<_>>())
            .unwrap_or_default(),
    );
    quietly(|| {
        with_ui(|ui| refill(&ui.scene_preset, &names, &preset_name));
    });
}

fn selected_id() -> Option<String> {
    let name = with_ui(|ui| ui.preset.current_text())?;
    state::store(|s| {
        s.presets
            .iter()
            .find(|p| p.name == name)
            .map(|p| p.id.clone())
    })
    .flatten()
}

/// Fills the editor from the selected preset.
fn load_selected() {
    let Some(preset) = selected_id().and_then(|id| state::store(|s| s.get(&id).cloned()).flatten())
    else {
        return;
    };
    let is_default =
        state::store(|s| s.default_preset.as_deref() == Some(preset.id.as_str())).unwrap_or(false);
    let device_name = preset
        .overrides
        .monitoring_device_id
        .as_ref()
        .and_then(|id| {
            monitoring::monitoring_devices()
                .into_iter()
                .find(|d| &d.id == id)
                .map(|d| d.name)
        });
    quietly(|| {
        with_ui(|ui| {
            let o = &preset.overrides;
            ui.name.set_text(&preset.name);
            ui.canvas.set_text(preset.video.canvas.to_string());
            ui.output.set_text(preset.video.output.to_string());
            ui.fps.set_text(preset.video.fps.to_string());
            if preset.video.fps.den != 1 && preset.video.fps.den != 1001 {
                ui.fps
                    .set_text(format!("{}/{}", preset.video.fps.num, preset.video.fps.den));
            }
            ui.keep_layout.set_checked(preset.keep_layout);
            ui.is_default.set_checked(is_default);
            ui.folder
                .set_text(o.recording_folder.clone().unwrap_or_default());
            let format = o
                .recording_format
                .map_or(UNCHANGED, RecordingFormat::config_value);
            select(&ui.format, format);
            ui.tracks
                .set_text(o.recording_tracks.map(tracks_text).unwrap_or_default());
            ui.bitrate.set_text(
                o.recording_bitrate_kbps
                    .map(|b| b.to_string())
                    .unwrap_or_default(),
            );
            select(&ui.device, device_name.as_deref().unwrap_or(UNCHANGED));
        });
    });
}

/// Runs `f` with combo-box change signals ignored (they fire synchronously).
fn quietly(f: impl FnOnce()) {
    let outer = REFILLING.replace(true);
    f();
    REFILLING.set(outer);
}

/// Selects the item with `text`, or the first one. qtrs has no per-item
/// text getter, so each index is visited (signals ignored meanwhile).
fn select(combo: &ComboBox, text: &str) {
    quietly(|| {
        let index = (0..combo.count())
            .find(|&i| {
                combo.set_current_index(i);
                combo.current_text() == text
            })
            .unwrap_or(0);
        combo.set_current_index(index);
    });
}

fn tracks_text(mask: u8) -> String {
    (0..6)
        .filter(|bit| mask & (1 << bit) != 0)
        .map(|bit| (bit + 1).to_string())
        .collect::<Vec<_>>()
        .join(",")
}

fn parse_tracks(text: &str) -> Result<Option<u8>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let mut mask = 0_u8;
    for part in text.split([',', ' ']).filter(|p| !p.is_empty()) {
        match part.parse::<u8>() {
            Ok(track @ 1..=6) => mask |= 1 << (track - 1),
            _ => return Err(format!("tracks are 1 to 6, not {part:?}")),
        }
    }
    Ok(Some(mask))
}

/// Reads the editor into a video + overrides, or explains what is wrong.
fn read_editor() -> Result<(String, Video, bool, Overrides), String> {
    let fields = with_ui(|ui| {
        for edit in [
            &mut ui.name,
            &mut ui.canvas,
            &mut ui.output,
            &mut ui.fps,
            &mut ui.folder,
            &mut ui.tracks,
            &mut ui.bitrate,
        ] {
            edit.refresh_text();
        }
        (
            ui.name.text().trim().to_owned(),
            ui.canvas.text().to_owned(),
            ui.output.text().to_owned(),
            ui.fps.text().to_owned(),
            ui.keep_layout.is_checked(),
            ui.folder.text().trim().to_owned(),
            ui.format.current_text(),
            ui.tracks.text().to_owned(),
            ui.bitrate.text().trim().to_owned(),
            ui.device.current_text(),
        )
    })
    .ok_or("the dock is busy")?;
    let (name, canvas, output, fps, keep, folder, format, tracks, bitrate, device) = fields;
    if name.is_empty() {
        return Err("give the preset a name".into());
    }
    let video = Video {
        canvas: Resolution::parse(&canvas).ok_or("canvas must look like 1920x1080 (8 to 16384)")?,
        output: Resolution::parse(&output).ok_or("output must look like 1280x720 (8 to 16384)")?,
        fps: Fps::parse(&fps).ok_or("FPS must look like 60, 29.97 or 30000/1001")?,
    };
    let overrides = Overrides {
        recording_folder: (!folder.is_empty()).then_some(folder),
        recording_format: RecordingFormat::ALL
            .into_iter()
            .find(|f| f.config_value() == format),
        recording_tracks: parse_tracks(&tracks)?,
        recording_bitrate_kbps: if bitrate.is_empty() {
            None
        } else {
            Some(
                bitrate
                    .parse()
                    .map_err(|_| "the bitrate must be a whole number of kbit/s")?,
            )
        },
        monitoring_device_id: monitoring::monitoring_devices()
            .into_iter()
            .find(|d| d.name == device)
            .map(|d| d.id),
    };
    Ok((name, video, keep, overrides))
}

fn save_preset() {
    let Some(id) = selected_id() else {
        set_status("Create a preset first.", false);
        return;
    };
    match read_editor() {
        Ok((name, video, keep_layout, overrides)) => {
            let make_default = with_ui(|ui| ui.is_default.is_checked()).unwrap_or(false);
            let duplicate =
                state::store(|s| s.presets.iter().any(|p| p.name == name && p.id != id))
                    .unwrap_or(false);
            if duplicate {
                set_status(
                    &format!("Another preset is already called \"{name}\"."),
                    true,
                );
                return;
            }
            state::edit_store(|store| {
                if let Some(preset) = store.presets.iter_mut().find(|p| p.id == id) {
                    preset.name.clone_from(&name);
                    preset.video = video;
                    preset.keep_layout = keep_layout;
                    preset.overrides = overrides;
                }
                if make_default {
                    store.default_preset = Some(id.clone());
                } else if store.default_preset.as_deref() == Some(id.as_str()) {
                    store.default_preset = None;
                }
            });
            set_status(&format!("Saved \"{name}\"."), false);
            refresh();
        }
        Err(err) => set_status(&format!("Not saved: {err}."), true),
    }
}

fn new_preset() {
    let Some(video) = crate::apply::current_video() else {
        set_status("Could not read OBS's video settings.", true);
        return;
    };
    let count = state::store(|s| s.presets.len()).unwrap_or(0);
    let name = format!("{} @ {} fps", video.canvas, video.fps);
    let name = if count == 0 {
        name
    } else {
        format!("{name} ({})", count + 1)
    };
    state::edit_store(|store| {
        store.add(name.clone(), video);
    });
    refresh();
    with_ui(|ui| select(&ui.preset, &name));
    load_selected();
    set_status(
        &format!("Created \"{name}\" from OBS's current settings."),
        false,
    );
}

fn delete_preset() {
    let Some(id) = selected_id() else { return };
    for (_, scene) in scenes::all() {
        if scenes::preset_of(&scene).as_deref() == Some(id.as_str()) {
            scenes::set_preset(&scene, None);
        }
    }
    state::edit_store(|store| store.remove(&id));
    set_status(
        "Preset deleted; scenes that used it no longer change video.",
        false,
    );
    refresh();
}

fn apply_selected() {
    if let Some(id) = selected_id() {
        state::request(&id);
    }
}

fn assign_preset() {
    let Some((scene_name, preset_name)) =
        with_ui(|ui| (ui.scene.current_text(), ui.scene_preset.current_text()))
    else {
        return;
    };
    let Some((_, scene)) = scenes::all()
        .into_iter()
        .find(|(name, _)| *name == scene_name)
    else {
        return;
    };
    let id = state::store(|s| {
        s.presets
            .iter()
            .find(|p| p.name == preset_name)
            .map(|p| p.id.clone())
    })
    .flatten();
    scenes::set_preset(&scene, id.as_deref());
    frontend::save();
    set_status(
        &match &id {
            Some(_) => format!("\"{scene_name}\" now uses \"{preset_name}\"."),
            None => format!("\"{scene_name}\" no longer changes video."),
        },
        false,
    );
}

fn set_restart(on: bool) {
    if !REFILLING.get() {
        state::edit_store(|store| store.restart_recording = on);
    }
}

/// `Event::Exit`: drop every Qt wrapper while OBS's widgets still exist.
pub fn release() {
    DOCK.take();
}

/// `obs_module_unload` without a prior `Exit`: the widgets may be gone, so
/// forget the wrappers without touching Qt.
pub fn leak() {
    if let Some(ui) = DOCK.take() {
        std::mem::forget(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_round_trip() {
        assert_eq!(parse_tracks("1,2"), Ok(Some(0b11)));
        assert_eq!(parse_tracks(" 6 "), Ok(Some(0b10_0000)));
        assert_eq!(parse_tracks(""), Ok(None));
        assert!(parse_tracks("7").is_err());
        assert_eq!(tracks_text(0b101), "1,3");
    }
}
