# Canvas Presets for OBS

An OBS Studio plugin (Rust, on the [obs-rs](https://github.com/Bluscream/obs-rs) SDK) that gives
scenes their own video settings, so a vertical scene switches OBS to a vertical canvas and a
landscape scene switches it back.

A clean-room reimplementation of the behaviour described in
[Scene Output Control](https://github.com/snowyukitty/scene-output-control)'s README. No code
or assets of that project were used.

## Features

- **Named presets**: canvas (base) resolution, output (scaled) resolution and frame rate,
  including NTSC and other fractional rates (`29.97`, `59.94`, `30000/1001`). Optionally,
  per preset:
  - recording folder, container format, audio tracks and video bitrate (used by the next
    recording; the bitrate needs Advanced output mode with its own recording encoder);
  - the audio monitoring device (switches at once, even while recording);
  - **keep layout**: when the canvas size changes, the scenes using the preset keep their
    sources' relative positions and sizes.
- **Per scene**: each scene can use one preset. Switching the program scene applies it. A scene
  without a preset uses the preset marked **Default**; with no default, it leaves the video
  settings alone.
- **Outputs running**: OBS cannot change video while streaming, recording, replay buffer or
  virtual camera run. The change is queued and applied the moment the last one stops, and the
  dock says so. Optionally, when recording is the only output, the plugin restarts the
  recording to apply the change (this starts a new file; off by default).
- **Hotkeys** (*Settings → Hotkeys*): one per preset, next/previous preset, and Mute to me.
- **Tools menu**: apply the current scene's preset; Mute to me on/off.
- **Mute to me**: stops *you* hearing OBS's audio monitoring without changing what is recorded
  or streamed. *Monitor and Output* sources stop monitoring (they stay in the output mix);
  *Monitor Only* sources are muted (OBS leaves them out of outputs anyway). Sources that start
  monitoring while it is on are silenced too. Each source's original state is saved in the
  scene collection before it is changed, so turning the control off, closing OBS or starting
  after a crash restores it exactly. Only one OBS instance can use it at a time.

Video settings are written to the active profile, exactly where *Settings → Video* keeps them,
and OBS's video is reset; switching between scenes that share a preset does not reset video
again.

## Use

Open **Docks → Canvas Presets**:

1. **New from OBS settings** creates a preset from the current video settings; edit it in the
   *Preset* box (resolutions as `1920x1080`) and press **Save preset**. Empty override fields
   leave OBS's setting unchanged.
2. Pick a scene, choose the preset it **uses**, press **Set**.
3. Switch scenes, use **Apply now**, or bind the hotkeys.

Presets and hotkey bindings are stored in OBS's plugin config folder
(`plugin_config/obs_canvas_presets/presets.json`); which preset a scene uses is stored with the
scene, so duplicated scenes keep it.

## Coming from Scene Output Control

When a scene collection loads, each scene with Scene Output Control settings (and no preset
of its own here) is imported once: its settings become a named preset (scenes with identical
settings share one), parts it did not override take OBS's current values, and the scene is
assigned the preset. The original's settings stay untouched. For interoperability the field
names were taken from that plugin's saved-data format, read from its DLL's printable strings
and from what it saves; none of its code is used. Disable the original afterwards (*Tools →
Plugin Manager*), so the two do not both change video on scene switches.

## Shutdown safety

All Qt objects, hotkeys and signal connections are released when OBS signals that it exits,
while its UI still exists. The module unload, which runs after Qt is gone, calls neither Qt nor
OBS's frontend API; `tests/unload.rs` guards that rule.

## Build and install

The obs-rs SDK is the git submodule `obs-rs/` (pinned to a tested commit). Fetch it and the
OBS headers for your OBS version only:

```sh
git clone https://github.com/Bluscream/obs-canvas-presets
cd obs-canvas-presets
git submodule update --init obs-rs
git -C obs-rs submodule update --init --depth 1 obs-sys-rs/obs-v33
```

Windows: cross-compile on Linux with obs-rs's
[`cross/windows`](https://github.com/Bluscream/obs-rs/tree/master/cross/windows) build, from
this repository's root inside its Docker image:

```sh
PLUGIN=obs-canvas-presets OBS_DLL_DIR=/path/to/obs/bin/64bit bash obs-rs/cross/windows/build.sh
```

Copy `target/windows-dist/obs_canvas_presets` into `%ProgramData%\obs-studio\plugins\` (OBS 33's
flat layout: `plugins\obs_canvas_presets\obs_canvas_presets.dll`). Tested with OBS 33.0.0 on
Windows.

Linux (`cargo build --release`, needs OBS's development files, Qt 6 and libclang) builds the
same code; copy `target/release/libobs_canvas_presets.so` to
`~/.config/obs-studio/plugins/obs_canvas_presets/bin/64bit/`. Not tested yet.

## Development

`cargo fmt --check`, `cargo clippy --all-targets --all-features`, `cargo test`,
`cargo doc --no-deps` and `cargo build --release` must pass without warnings. The workflow in
`.github/workflows/build.yml` runs them on demand only.

## License

GPL-2.0, like obs-rs.
