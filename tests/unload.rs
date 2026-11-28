//! Guards the shutdown rule: `obs_module_unload` runs after OBS destroyed
//! its `QApplication` and frontend, so `unload` must not call Qt or the
//! frontend API (Scene Output Control crashed OBS on exit that way). Qt
//! objects are released on `Event::Exit` instead.

// Test code: a failing unwrap is a failing test.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::Path;

/// The source text of `fn <name>` in `src`, up to its closing brace.
fn function_body<'a>(src: &'a str, name: &str) -> &'a str {
    let start = src.find(&format!("fn {name}(")).unwrap();
    let open = start + src[start..].find('{').unwrap();
    let mut depth = 0;
    for (i, c) in src[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &src[open..=open + i];
                }
            }
            _ => {}
        }
    }
    panic!("unbalanced braces in fn {name}");
}

#[test]
fn unload_calls_neither_qt_nor_the_frontend() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let lib = fs::read_to_string(root.join("src/lib.rs")).unwrap();
    let unload = function_body(&lib, "unload");
    for forbidden in [
        "qtrs",
        "frontend::",
        "release()",
        "shutdown()",
        "refresh()",
        "drop(",
    ] {
        assert!(
            !unload.contains(forbidden),
            "unload must not use {forbidden:?}:\n{unload}"
        );
    }
    assert!(
        unload.contains("dock::leak()"),
        "unload forgets the dock wrappers:\n{unload}"
    );
    assert!(
        unload.contains(".leak()"),
        "unload leaks the event callback handle:\n{unload}"
    );

    // `dock::leak` itself only forgets.
    let dock = fs::read_to_string(root.join("src/dock.rs")).unwrap();
    let leak = function_body(&dock, "leak");
    assert!(leak.contains("std::mem::forget"), "{leak}");
}

#[test]
fn exit_releases_qt_objects() {
    let lib = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lib.rs")).unwrap();
    let exit = &lib[lib.find("Event::Exit =>").unwrap()..];
    let exit = &exit[..exit.find('}').unwrap()];
    for call in ["mute::shutdown()", "state::shutdown()", "dock::release()"] {
        assert!(exit.contains(call), "Exit must call {call}:\n{exit}");
    }
}
