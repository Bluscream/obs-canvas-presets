//! One-time import of Scene Output Control's per-scene settings into named
//! presets.
//!
//! For interoperability only: the field names below were taken from that
//! plugin's saved-data format (the printable strings of its DLL, and what it
//! writes into a scene's private settings under `auto_resize_output`). None
//! of its code is used. A scene's settings become a preset; scenes with
//! identical settings share one. A scene is imported once (marked with
//! `canvas_preset_imported`) and never if it already has a preset of ours.

use std::collections::BTreeSet;
use std::ffi::CStr;

use serde::Deserialize;

use crate::preset::{Overrides, RecordingFormat};
use crate::video::{Fps, Resolution, Video};

/// Private-settings key Scene Output Control stores a scene's settings under.
const ORIGINAL_KEY: &str = "auto_resize_output";
/// Private-settings flag marking a scene as imported.
const IMPORTED_KEY: &CStr = c"canvas_preset_imported";

/// Scene Output Control's per-scene settings; every value is only used when
/// its `use_*` switch is on. Unknown fields are ignored, missing ones default.
// Mirrors the original's saved format, which pairs each value with an on/off switch.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Original {
    enabled: bool,
    use_base_res: bool,
    base_cx: u32,
    base_cy: u32,
    use_output_res: bool,
    output_cx: u32,
    output_cy: u32,
    use_fps: bool,
    fps: u32,
    use_rec_path: bool,
    rec_path: String,
    use_rec_format: bool,
    rec_format: String,
    use_audio_tracks: bool,
    audio_tracks: u32,
    use_rec_bitrate: bool,
    rec_bitrate: u32,
    use_monitor_device: bool,
    monitor_device_id: String,
    restart_recording: bool,
}

/// A preset to create from imported settings.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedPreset {
    pub name: String,
    pub video: Video,
    pub overrides: Overrides,
}

/// What an import creates.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    pub presets: Vec<ImportedPreset>,
    /// Scene name and index into `presets`.
    pub assignments: Vec<(String, usize)>,
    /// Any imported scene asked to restart recordings to apply changes.
    pub restart_recording: bool,
}

/// Turns `(scene name, the scene's private settings as JSON)` pairs into
/// presets. Parts a scene does not override take OBS's `current` video.
pub fn plan(scenes: &[(String, serde_json::Value)], current: &Video) -> Plan {
    let mut plan = Plan::default();
    for (scene, settings) in scenes {
        let Some(original) = settings
            .get(ORIGINAL_KEY)
            .and_then(|value| serde_json::from_value::<Original>(value.clone()).ok())
            .filter(|o| o.enabled)
        else {
            continue;
        };
        let Some((video, overrides)) = convert(&original, current) else {
            continue;
        };
        plan.restart_recording |= original.restart_recording;
        let index = plan
            .presets
            .iter()
            .position(|p| p.video == video && p.overrides == overrides)
            .unwrap_or_else(|| {
                plan.presets.push(ImportedPreset {
                    name: scene.clone(),
                    video,
                    overrides,
                });
                plan.presets.len() - 1
            });
        plan.assignments.push((scene.clone(), index));
    }
    plan
}

/// The preset a scene's original settings describe, or `None` if they
/// override nothing.
fn convert(o: &Original, current: &Video) -> Option<(Video, Overrides)> {
    let res = |on: bool, w, h, fallback: Resolution| {
        if on {
            Resolution::new(w, h).unwrap_or(fallback)
        } else {
            fallback
        }
    };
    let video = Video {
        canvas: res(o.use_base_res, o.base_cx, o.base_cy, current.canvas),
        output: res(o.use_output_res, o.output_cx, o.output_cy, current.output),
        fps: if o.use_fps {
            Fps::new(o.fps, 1).unwrap_or(current.fps)
        } else {
            current.fps
        },
    };
    let text =
        |on: bool, value: &str| (on && !value.trim().is_empty()).then(|| value.trim().to_owned());
    let overrides = Overrides {
        recording_folder: text(o.use_rec_path, &o.rec_path),
        recording_format: o
            .use_rec_format
            .then(|| {
                RecordingFormat::ALL
                    .into_iter()
                    .find(|f| f.config_value() == o.rec_format)
            })
            .flatten(),
        // Six recording tracks; other bits mean nothing to OBS.
        recording_tracks: (o.use_audio_tracks)
            .then(|| u8::try_from(o.audio_tracks & 0x3F).ok())
            .flatten()
            .filter(|&mask| mask != 0),
        recording_bitrate_kbps: (o.use_rec_bitrate && o.rec_bitrate > 0).then_some(o.rec_bitrate),
        monitoring_device_id: text(o.use_monitor_device, &o.monitor_device_id),
    };
    let overrides_any = overrides != Overrides::default();
    let video_any = o.use_base_res || o.use_output_res || o.use_fps;
    (video_any || overrides_any).then_some((video, overrides))
}

/// Imports every scene of the loaded collection that has Scene Output
/// Control settings, no preset of ours and no import mark. Returns the
/// number of scenes imported. UI thread only.
pub fn run() -> usize {
    let Some(current) = crate::apply::current_video() else {
        return 0;
    };
    let mut candidates = Vec::new();
    let mut sources = Vec::new();
    for (name, scene) in crate::scenes::all() {
        let Ok(settings) = scene.private_settings() else {
            continue;
        };
        if settings.get::<bool>(IMPORTED_KEY).unwrap_or(false)
            || crate::scenes::preset_of(&scene).is_some()
        {
            continue;
        }
        let Some(json) = settings
            .get_json()
            .and_then(|j| serde_json::from_str(&j).ok())
        else {
            continue;
        };
        candidates.push((name.clone(), json));
        sources.push((name, scene));
    }
    let plan = plan(&candidates, &current);
    if plan.assignments.is_empty() {
        return 0;
    }
    let mut ids = Vec::new();
    crate::state::edit_store(|store| {
        let taken: BTreeSet<String> = store.presets.iter().map(|p| p.name.clone()).collect();
        for preset in &plan.presets {
            let mut name = preset.name.clone();
            if taken.contains(&name) {
                name.push_str(" (imported)");
            }
            let id = store.add(name, preset.video);
            if let Some(added) = store.presets.iter_mut().find(|p| p.id == id) {
                added.overrides = preset.overrides.clone();
            }
            ids.push(id);
        }
        store.restart_recording |= plan.restart_recording;
    });
    for (scene_name, index) in &plan.assignments {
        let Some((_, scene)) = sources.iter().find(|(name, _)| name == scene_name) else {
            continue;
        };
        crate::scenes::set_preset(scene, ids.get(*index).map(String::as_str));
        if let Ok(mut settings) = scene.private_settings() {
            settings.set_bool(IMPORTED_KEY, true);
        }
    }
    obs_rs::frontend::save();
    let count = plan.assignments.len();
    log::info!(
        "[canvas-presets] imported Scene Output Control settings of {count} scene(s) into {} preset(s)",
        plan.presets.len()
    );
    count
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn current() -> Video {
        Video {
            canvas: Resolution::new(1920, 1080).unwrap(),
            output: Resolution::new(1280, 720).unwrap(),
            fps: Fps::new(60, 1).unwrap(),
        }
    }

    fn scene(name: &str, original: &serde_json::Value) -> (String, serde_json::Value) {
        (name.to_owned(), json!({ "auto_resize_output": original }))
    }

    #[test]
    fn imports_overrides_and_fills_the_rest_from_obs() {
        let scenes = [scene(
            "Vertical",
            &json!({"enabled": true, "use_base_res": true, "base_cx": 1080, "base_cy": 1920,
                   "use_fps": true, "fps": 30, "use_rec_format": true, "rec_format": "hybrid_mp4",
                   "use_audio_tracks": true, "audio_tracks": 3, "schema_version": 1}),
        )];
        let plan = plan(&scenes, &current());
        assert_eq!(plan.presets.len(), 1);
        let p = &plan.presets[0];
        assert_eq!(p.name, "Vertical");
        assert_eq!(p.video.canvas, Resolution::new(1080, 1920).unwrap());
        assert_eq!(
            p.video.output,
            current().output,
            "not overridden: OBS's value"
        );
        assert_eq!(p.video.fps, Fps::new(30, 1).unwrap());
        assert_eq!(
            p.overrides.recording_format,
            Some(RecordingFormat::HybridMp4)
        );
        assert_eq!(p.overrides.recording_tracks, Some(0b11));
        assert_eq!(plan.assignments, [("Vertical".to_owned(), 0)]);
    }

    #[test]
    fn identical_settings_share_a_preset() {
        let same = json!({"enabled": true, "use_base_res": true, "base_cx": 1280, "base_cy": 720});
        let plan = plan(&[scene("A", &same), scene("B", &same)], &current());
        assert_eq!(plan.presets.len(), 1);
        assert_eq!(plan.assignments, [("A".to_owned(), 0), ("B".to_owned(), 0)]);
    }

    #[test]
    fn disabled_empty_or_foreign_settings_are_skipped() {
        let scenes = [
            scene(
                "Off",
                &json!({"enabled": false, "use_base_res": true, "base_cx": 1280, "base_cy": 720}),
            ),
            scene("Nothing", &json!({"enabled": true})),
            ("Plain".to_owned(), json!({"other_plugin": {"x": 1}})),
            scene("Garbage", &json!("not an object")),
        ];
        assert_eq!(plan(&scenes, &current()), Plan::default());
    }

    #[test]
    fn values_without_their_switch_or_out_of_range_are_ignored() {
        let scenes = [scene(
            "S",
            &json!({"enabled": true, "use_rec_path": false, "rec_path": "D:/x",
                   "use_base_res": true, "base_cx": 0, "base_cy": 0,
                   "use_rec_bitrate": true, "rec_bitrate": 8000, "restart_recording": true}),
        )];
        let plan = plan(&scenes, &current());
        let p = &plan.presets[0];
        assert_eq!(p.overrides.recording_folder, None);
        assert_eq!(
            p.video.canvas,
            current().canvas,
            "an invalid size keeps OBS's"
        );
        assert_eq!(p.overrides.recording_bitrate_kbps, Some(8000));
        assert!(plan.restart_recording);
    }
}
