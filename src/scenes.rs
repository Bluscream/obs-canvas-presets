//! Which preset a scene uses, kept in the scene's private settings so it is
//! saved with the scene collection and copied when a scene is duplicated,
//! and rescaling a scene's layout to a new canvas. UI thread only.

use std::ffi::{CStr, CString};

use obs_rs::obs_sys_rs::obs_bounds_type_OBS_BOUNDS_NONE;
use obs_rs::source::SourceRef;
use obs_rs::source::scene::{SceneItemRef, SceneRef};

use crate::layout::{self, Placement};
use crate::video::Resolution;

/// Private-settings key: the id of the scene's preset.
const PRESET_KEY: &CStr = c"canvas_preset";
/// Private-settings key: the canvas (`WxH`) the scene's layout fits, so a
/// rescale always starts from the size it was really arranged for.
const LAYOUT_KEY: &CStr = c"canvas_preset_layout";

fn private_string(scene: &SourceRef, key: &CStr) -> Option<String> {
    let settings = scene.private_settings().ok()?;
    settings
        .get::<CString>(key)
        .map(|value| value.to_string_lossy().into_owned())
        .filter(|value| !value.is_empty())
}

fn set_private_string(scene: &SourceRef, key: &CStr, value: &str) {
    if let (Ok(mut settings), Ok(value)) = (scene.private_settings(), CString::new(value)) {
        settings.set_string(key, &value);
    }
}

/// The preset id assigned to `scene`.
pub fn preset_of(scene: &SourceRef) -> Option<String> {
    private_string(scene, PRESET_KEY)
}

/// Assigns a preset to `scene` (`None` removes the assignment).
pub fn set_preset(scene: &SourceRef, preset: Option<&str>) {
    set_private_string(scene, PRESET_KEY, preset.unwrap_or(""));
}

/// Every scene of the current collection with its name.
pub fn all() -> Vec<(String, SourceRef)> {
    let mut scenes = Vec::new();
    SceneRef::enum_scenes(|source| {
        if !source.is_group() {
            let name = source
                .name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            scenes.push((name, source.clone()));
        }
        true
    });
    scenes
}

/// Rescales the layout of every scene assigned to `preset` from the canvas
/// it was arranged for (`old` if unknown) to `new`; returns how many scenes
/// changed.
pub fn rescale_scenes(preset: &str, old: Resolution, new: Resolution) -> usize {
    let mut changed = 0;
    for (_, scene) in all() {
        if preset_of(&scene).as_deref() != Some(preset) {
            continue;
        }
        let from = private_string(&scene, LAYOUT_KEY)
            .and_then(|text| Resolution::parse(&text))
            .unwrap_or(old);
        if from != new {
            rescale_scene(&scene, from, new);
            changed += 1;
        }
        set_private_string(&scene, LAYOUT_KEY, &new.to_string());
    }
    changed
}

fn rescale_scene(scene: &SourceRef, from: Resolution, to: Resolution) {
    let Some(scene) = SceneRef::from_source(scene) else {
        return;
    };
    // Items are collected first: their transforms must not change while
    // libobs holds the scene's lock for the enumeration.
    let mut items: Vec<SceneItemRef> = Vec::new();
    scene.enum_items(|item| {
        items.push(item.clone());
        true
    });
    for mut item in items {
        let mut info = item.info();
        let placement = layout::rescale(
            Placement {
                pos: info.pos,
                scale: info.scale,
                bounds: (info.bounds_type != obs_bounds_type_OBS_BOUNDS_NONE)
                    .then_some(info.bounds),
            },
            from,
            to,
        );
        info.pos = placement.pos;
        info.scale = placement.scale;
        if let Some(bounds) = placement.bounds {
            info.bounds = bounds;
        }
        item.defer_update(|item| item.set_info(&info));
    }
}
