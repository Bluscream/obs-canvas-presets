//! Canvas Presets: named video presets (canvas and output resolution, FPS,
//! optional recording and monitoring overrides) that scenes pick and OBS
//! applies on scene switch, queued while outputs run; per-preset and
//! next/previous hotkeys; optional layout keeping; and "Mute to me".
//!
//! A clean-room reimplementation of the behaviour described by the Scene
//! Output Control plugin's README, written against the obs-rs SDK.
//!
//! # Shutdown
//!
//! Every Qt wrapper, hotkey and signal connection is dropped on
//! `Event::Exit`, while OBS's UI still exists. `obs_module_unload` runs
//! after the `QApplication` is gone, so it calls neither Qt nor the
//! frontend API: it only forgets what an `Exit` did not release
//! (`tests/unload.rs` checks this).

mod apply;
mod dock;
mod hotkeys;
mod import;
mod layout;
mod mute;
mod plan;
mod preset;
mod scenes;
mod state;
mod video;

use std::ffi::CStr;

use obs_rs::frontend::{self, Event, EventCallbackHandle};
use obs_rs::obs_register_module;
use obs_rs::prelude::*;

const LOG_PREFIX: &str = "[canvas-presets]";

struct CanvasPresetsModule {
    context: ModuleRef,
    events: Option<EventCallbackHandle>,
}

fn on_event(event: Event) {
    match event {
        Event::SceneChanged => state::on_scene_changed(),
        Event::StreamingStopped
        | Event::RecordingStopped
        | Event::ReplayBufferStopped
        | Event::VirtualcamStopped => state::on_output_stopped(),
        Event::FinishedLoading | Event::SceneCollectionChanged => {
            mute::recover();
            let imported = import::run();
            if imported > 0 {
                dock::set_status(
                    &format!(
                        "Imported Scene Output Control settings of {imported} scene(s) as presets."
                    ),
                    false,
                );
            }
            dock::refresh();
        }
        // Restore monitoring before the collection holding the recovery
        // data is unloaded.
        Event::SceneCollectionChanging => mute::set_active(false),
        Event::SceneListChanged => dock::refresh(),
        Event::Exit => {
            mute::shutdown();
            state::shutdown();
            dock::release();
        }
        _ => {}
    }
}

impl Module for CanvasPresetsModule {
    fn new(context: ModuleRef) -> Self {
        Self {
            context,
            events: None,
        }
    }

    fn get_ctx(&self) -> &ModuleRef {
        &self.context
    }

    fn load(&mut self, _load_context: &mut LoadContext) -> bool {
        let logger = obs_rs::log::Logger::new()
            .with_max_level(log::LevelFilter::Info)
            .with_promote_debug(false);
        if logger.init().is_err() {
            // Another plugin in this process already installed a `log` backend.
            eprintln!("{LOG_PREFIX} logger already initialised");
        }
        true
    }

    fn post_load(&mut self) {
        let (Ok(presets), Ok(lock)) = (
            self.context.config_path("presets.json"),
            self.context.config_path("mute.lock"),
        ) else {
            log::error!("{LOG_PREFIX} no config directory; the plugin stays inactive");
            return;
        };
        if let Some(dir) = lock.parent()
            && let Err(err) = std::fs::create_dir_all(dir)
        {
            log::warn!("{LOG_PREFIX} could not create {}: {err}", dir.display());
        }
        mute::init(&lock);
        state::init(presets);
        self.events = Some(frontend::add_event_callback(on_event));
        for (label, action) in [
            (
                "Canvas Presets: apply this scene's preset",
                state::on_scene_changed as fn(),
            ),
            ("Canvas Presets: Mute to me on/off", state::toggle_mute),
        ] {
            if let Err(err) = frontend::add_tools_menu_item(label, action) {
                log::warn!("{LOG_PREFIX} tools menu item rejected: {err}");
            }
        }
        dock::register();
        log::info!("{LOG_PREFIX} loaded");
    }

    fn unload(&mut self) {
        // No Qt and no frontend calls here (see the crate docs).
        if let Some(events) = self.events.take() {
            events.leak();
        }
        dock::leak();
    }

    fn description() -> &'static CStr {
        c"Named canvas/output/FPS presets per scene, hotkeys, and Mute to me."
    }

    fn name() -> &'static CStr {
        c"Canvas Presets"
    }

    fn author() -> &'static CStr {
        c"obs-canvas-presets contributors"
    }
}

obs_register_module!(CanvasPresetsModule);
