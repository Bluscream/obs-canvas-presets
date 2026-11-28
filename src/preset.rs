//! Named presets and their storage (`presets.json` in the plugin's config
//! directory, via `obs_rs::settings`). A preset always sets the video (canvas, output, FPS) and may
//! override recording settings and the monitoring device; scenes refer to
//! a preset by id.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::video::Video;

/// Container formats OBS 33 offers for recordings (`RecFormat2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingFormat {
    Mkv,
    Mp4,
    Mov,
    HybridMp4,
    HybridMov,
    FragmentedMp4,
    FragmentedMov,
    Mpegts,
    /// Advanced output mode only.
    Flv,
    /// Advanced output mode only.
    Hls,
}

impl RecordingFormat {
    pub const ALL: [Self; 10] = [
        Self::Mkv,
        Self::Mp4,
        Self::Mov,
        Self::HybridMp4,
        Self::HybridMov,
        Self::FragmentedMp4,
        Self::FragmentedMov,
        Self::Mpegts,
        Self::Flv,
        Self::Hls,
    ];

    /// The profile value (`SimpleOutput`/`AdvOut` → `RecFormat2`).
    pub fn config_value(self) -> &'static str {
        match self {
            Self::Mkv => "mkv",
            Self::Mp4 => "mp4",
            Self::Mov => "mov",
            Self::HybridMp4 => "hybrid_mp4",
            Self::HybridMov => "hybrid_mov",
            Self::FragmentedMp4 => "fragmented_mp4",
            Self::FragmentedMov => "fragmented_mov",
            Self::Mpegts => "mpegts",
            Self::Flv => "flv",
            Self::Hls => "hls",
        }
    }

    /// Whether OBS's Simple output mode can record it.
    pub fn simple_mode(self) -> bool {
        !matches!(self, Self::Flv | Self::Hls)
    }
}

/// Optional overrides applied with a preset; `None` leaves OBS's setting.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Overrides {
    /// Recording folder (next recording).
    pub recording_folder: Option<String>,
    /// Recording container (next recording).
    pub recording_format: Option<RecordingFormat>,
    /// Audio tracks to record, bit 0 = track 1 (next recording).
    pub recording_tracks: Option<u8>,
    /// Recording video bitrate in kbit/s, written as CBR; Advanced output
    /// mode with its own recording encoder only (next recording).
    pub recording_bitrate_kbps: Option<u32>,
    /// Monitoring device id (applies at once, also while recording).
    pub monitoring_device_id: Option<String>,
}

/// A named set of video settings plus overrides.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    /// Stable id scenes and hotkeys refer to; never shown or reused.
    pub id: String,
    pub name: String,
    pub video: Video,
    /// Rescale scenes using this preset when the canvas size changes.
    #[serde(default)]
    pub keep_layout: bool,
    #[serde(default)]
    pub overrides: Overrides,
}

/// Everything the plugin stores outside scene collections.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Store {
    pub presets: Vec<Preset>,
    /// Stop and restart a recording that is the only active output to
    /// apply a video change (makes a new file). Off by default.
    pub restart_recording: bool,
    /// Applied when switching to a scene without a preset of its own;
    /// `None` leaves the video settings unchanged.
    pub default_preset: Option<String>,
    /// Saved key bindings per hotkey name (libobs's own JSON format).
    pub hotkeys: BTreeMap<String, serde_json::Value>,
    next_id: u64,
}

impl Store {
    pub fn load(path: &Path) -> io::Result<Self> {
        obs_rs::settings::load(path)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        obs_rs::settings::save(path, self)
    }

    /// The preset for a scene: its own, else the default one.
    pub fn for_scene(&self, own: Option<&str>) -> Option<&Preset> {
        own.and_then(|id| self.get(id))
            .or_else(|| self.default_preset.as_deref().and_then(|id| self.get(id)))
    }

    pub fn get(&self, id: &str) -> Option<&Preset> {
        self.presets.iter().find(|p| p.id == id)
    }

    /// Adds a preset with a fresh id and returns that id.
    pub fn add(&mut self, name: String, video: Video) -> String {
        self.next_id += 1;
        let id = format!("p{}", self.next_id);
        self.presets.push(Preset {
            id: id.clone(),
            name,
            video,
            keep_layout: false,
            overrides: Overrides::default(),
        });
        id
    }

    pub fn remove(&mut self, id: &str) {
        self.presets.retain(|p| p.id != id);
        if self.default_preset.as_deref() == Some(id) {
            self.default_preset = None;
        }
    }

    /// The preset after (`step` = 1) or before (`step` = -1) `current`,
    /// wrapping around; the first one if `current` is unknown.
    pub fn neighbour(&self, current: Option<&str>, step: isize) -> Option<&Preset> {
        let len = isize::try_from(self.presets.len())
            .ok()
            .filter(|&n| n > 0)?;
        let index = current
            .and_then(|id| self.presets.iter().position(|p| p.id == id))
            .and_then(|i| isize::try_from(i).ok())
            .map_or(0, |i| (i + step).rem_euclid(len));
        usize::try_from(index)
            .ok()
            .and_then(|i| self.presets.get(i))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::{Fps, Resolution};

    fn video(w: u32, h: u32) -> Video {
        let res = Resolution::new(w, h).unwrap();
        Video {
            canvas: res,
            output: res,
            fps: Fps::new(60, 1).unwrap(),
        }
    }

    #[test]
    fn ids_stay_unique_after_removal() {
        let mut store = Store::default();
        let a = store.add("A".into(), video(1920, 1080));
        store.remove(&a);
        let b = store.add("B".into(), video(1280, 720));
        assert_ne!(a, b, "a removed id is never handed out again");
    }

    #[test]
    fn scenes_without_a_preset_use_the_default() {
        let mut store = Store::default();
        let a = store.add("A".into(), video(1920, 1080));
        let b = store.add("B".into(), video(1080, 1920));
        assert!(
            store.for_scene(None).is_none(),
            "no default: leave video alone"
        );
        store.default_preset = Some(a.clone());
        assert_eq!(store.for_scene(None).unwrap().id, a);
        assert_eq!(
            store.for_scene(Some(&b)).unwrap().id,
            b,
            "a scene's own preset wins"
        );
        assert_eq!(
            store.for_scene(Some("gone")).unwrap().id,
            a,
            "a deleted preset falls back"
        );
        store.remove(&a);
        assert_eq!(store.default_preset, None, "deleting the default clears it");
    }

    #[test]
    fn next_and_previous_wrap_around() {
        let mut store = Store::default();
        let a = store.add("A".into(), video(1920, 1080));
        let b = store.add("B".into(), video(1280, 720));
        assert_eq!(store.neighbour(Some(&a), 1).unwrap().id, b);
        assert_eq!(store.neighbour(Some(&b), 1).unwrap().id, a);
        assert_eq!(store.neighbour(Some(&a), -1).unwrap().id, b);
        assert_eq!(store.neighbour(None, 1).unwrap().id, a);
        assert!(Store::default().neighbour(None, 1).is_none());
    }

    #[test]
    fn round_trips_through_json() {
        let dir = std::env::temp_dir().join(format!("canvas-presets-test-{}", std::process::id()));
        let path = dir.join("presets.json");
        let mut store = Store::default();
        let id = store.add("Vertical".into(), video(1080, 1920));
        store.presets[0].overrides.recording_format = Some(RecordingFormat::HybridMp4);
        store.save(&path).unwrap();
        let loaded = Store::load(&path).unwrap();
        assert_eq!(loaded, store);
        assert_eq!(loaded.get(&id).unwrap().name, "Vertical");
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(Store::load(&path).unwrap(), Store::default());
    }

    #[test]
    fn formats_match_obs_values() {
        assert_eq!(RecordingFormat::HybridMp4.config_value(), "hybrid_mp4");
        assert!(!RecordingFormat::Hls.simple_mode());
        let json = serde_json::to_string(&RecordingFormat::FragmentedMov).unwrap();
        assert_eq!(json, "\"fragmented_mov\"");
    }
}
