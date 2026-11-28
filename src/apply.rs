//! Writing a preset into OBS: the profile's video settings followed by a
//! video reset, the recording overrides (read by OBS when the next
//! recording starts) and the monitoring device (applies at once).
//! UI thread only.

use std::ffi::{CStr, CString};

use obs_rs::frontend::{self, config};
use obs_rs::media::VideoRef;
use obs_rs::source::monitoring;

use crate::plan::Outputs;
use crate::preset::{Overrides, Preset};
use crate::video::{Fps, ProfileFps, Resolution, Video};

const VIDEO: &CStr = c"Video";

/// Which outputs are running now.
pub fn outputs() -> Outputs {
    Outputs {
        streaming: frontend::streaming_active(),
        recording: frontend::recording_active(),
        replay_buffer: frontend::replay_buffer_active(),
        virtual_camera: frontend::virtualcam_active(),
    }
}

/// The video settings in the active profile.
pub fn current_video() -> Option<Video> {
    let profile = config::profile()?;
    let res = |w: &CStr, h: &CStr| {
        let side = |key| u32::try_from(profile.get_uint(VIDEO, key)).ok();
        Resolution::new(side(w)?, side(h)?)
    };
    Some(Video {
        canvas: res(c"BaseCX", c"BaseCY")?,
        output: res(c"OutputCX", c"OutputCY")?,
        fps: Fps::from_profile(
            profile.get_uint(VIDEO, c"FPSType"),
            profile.get_string(VIDEO, c"FPSCommon").as_deref(),
            profile.get_uint(VIDEO, c"FPSInt"),
            profile.get_uint(VIDEO, c"FPSNum"),
            profile.get_uint(VIDEO, c"FPSDen"),
        ),
    })
}

/// Writes `video` to the profile (in the form OBS's Settings dialog would
/// use) and resets video. Only call while no output runs.
///
/// # Errors
///
/// A message if there is no profile, it could not be saved, or OBS did not
/// end up with the requested canvas.
pub fn video(video: &Video) -> Result<(), String> {
    let mut profile = config::profile().ok_or("no OBS profile is loaded")?;
    profile.set_uint(VIDEO, c"BaseCX", video.canvas.width.into());
    profile.set_uint(VIDEO, c"BaseCY", video.canvas.height.into());
    profile.set_uint(VIDEO, c"OutputCX", video.output.width.into());
    profile.set_uint(VIDEO, c"OutputCY", video.output.height.into());
    match video.fps.profile_form() {
        ProfileFps::Common(name) => {
            profile.set_uint(VIDEO, c"FPSType", 0);
            profile.set_string(VIDEO, c"FPSCommon", &cstring(name)?);
        }
        ProfileFps::Integer(fps) => {
            profile.set_uint(VIDEO, c"FPSType", 1);
            profile.set_uint(VIDEO, c"FPSInt", fps.into());
        }
        ProfileFps::Fraction(num, den) => {
            profile.set_uint(VIDEO, c"FPSType", 2);
            profile.set_uint(VIDEO, c"FPSNum", num.into());
            profile.set_uint(VIDEO, c"FPSDen", den.into());
        }
    }
    profile
        .save()
        .map_err(|code| format!("could not save the profile (error {code})"))?;
    frontend::reset_video();
    let info = VideoRef::main_info().ok_or("OBS has no video after the reset")?;
    if (info.base_width, info.base_height) == (video.canvas.width, video.canvas.height) {
        Ok(())
    } else {
        Err(format!(
            "OBS kept a {}x{} canvas; an output may have started",
            info.base_width, info.base_height
        ))
    }
}

/// Applies the overrides that are set. Returns notes on overrides that
/// cannot apply in the current output mode.
///
/// # Errors
///
/// A message if there is no profile or a file could not be written.
pub fn overrides(overrides: &Overrides) -> Result<Vec<String>, String> {
    let mut notes = Vec::new();
    let mut profile = config::profile().ok_or("no OBS profile is loaded")?;
    let advanced = profile.get_string(c"Output", c"Mode").as_deref() == Some("Advanced");
    let section: &CStr = if advanced { c"AdvOut" } else { c"SimpleOutput" };
    if let Some(folder) = &overrides.recording_folder {
        let ffmpeg = advanced && profile.get_uint(c"AdvOut", c"RecType") == 1;
        let key: &CStr = match (advanced, ffmpeg) {
            (false, _) => c"FilePath",
            (true, false) => c"RecFilePath",
            (true, true) => c"FFFilePath",
        };
        // OBS refuses to record into a folder that does not exist ("Bad File
        // Path"), so create it, or keep the current folder and say why.
        match std::fs::create_dir_all(folder) {
            Ok(()) => profile.set_string(section, key, &cstring(folder)?),
            Err(err) => notes.push(format!(
                "recording folder {folder} could not be created ({err}); folder left unchanged"
            )),
        }
    }
    if let Some(format) = overrides.recording_format {
        if advanced || format.simple_mode() {
            profile.set_string(section, c"RecFormat2", &cstring(format.config_value())?);
        } else {
            notes.push(format!(
                "{} recordings need Advanced output mode; format left unchanged",
                format.config_value()
            ));
        }
    }
    if let Some(tracks) = overrides.recording_tracks {
        profile.set_int(section, c"RecTracks", i64::from(tracks));
    }
    if let Some(kbps) = overrides.recording_bitrate_kbps {
        let own_encoder =
            advanced && profile.get_string(c"AdvOut", c"RecEncoder").as_deref() != Some("none");
        if own_encoder {
            recording_bitrate(kbps)?;
        } else {
            notes.push(
                "a recording bitrate needs Advanced output mode with its own recording encoder"
                    .into(),
            );
        }
    }
    if let Some(id) = &overrides.monitoring_device_id {
        match monitoring::monitoring_devices()
            .into_iter()
            .find(|d| &d.id == id)
        {
            Some(device) if monitoring::set_monitoring_device(&device) => {
                profile.set_string(c"Audio", c"MonitoringDeviceId", &cstring(&device.id)?);
                profile.set_string(c"Audio", c"MonitoringDeviceName", &cstring(&device.name)?);
            }
            _ => notes.push("the monitoring device is not available".into()),
        }
    }
    profile
        .save()
        .map_err(|code| format!("could not save the profile (error {code})"))?;
    Ok(notes)
}

/// Sets the recording encoder's bitrate (CBR) in the profile's
/// `recordEncoder.json`, keeping its other settings.
fn recording_bitrate(kbps: u32) -> Result<(), String> {
    let dir = frontend::current_profile_path().ok_or("no OBS profile path")?;
    let path = dir.join("recordEncoder.json");
    let mut settings: serde_json::Value = match std::fs::read(&path) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))?
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
        Err(err) => return Err(format!("{}: {err}", path.display())),
    };
    let object = settings
        .as_object_mut()
        .ok_or_else(|| format!("{} is not a JSON object", path.display()))?;
    object.insert("bitrate".into(), kbps.into());
    object.insert("rate_control".into(), "CBR".into());
    let text = serde_json::to_vec_pretty(&settings).map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
}

fn cstring(text: &str) -> Result<CString, String> {
    CString::new(text).map_err(|_| format!("{text:?} contains a NUL byte"))
}

/// Everything a preset changes besides layout, in order; returns notes.
/// The video reset (a visible hitch) is skipped when `current` already
/// matches, e.g. when switching between scenes that share a preset.
///
/// # Errors
///
/// The first failure.
pub fn preset(preset: &Preset, current: Option<&Video>) -> Result<Vec<String>, String> {
    if current != Some(&preset.video) {
        video(&preset.video)?;
    }
    overrides(&preset.overrides)
}
