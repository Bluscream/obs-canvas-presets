//! When a preset may change video settings. libobs cannot reset video
//! while any output (stream, recording, replay buffer, virtual camera) is
//! running, so a change is applied at once, queued until they all stop, or
//! (opt-in) applied by restarting a recording that is the only output.
//! Pure logic, driven by `state` with OBS's output state and events.

/// Which outputs are running.
// Four independent on/off states mirroring OBS's four output kinds; an
// enum or bit set would only hide that.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Outputs {
    pub streaming: bool,
    pub recording: bool,
    pub replay_buffer: bool,
    pub virtual_camera: bool,
}

impl Outputs {
    pub fn idle(self) -> bool {
        self == Self::default()
    }

    fn only_recording(self) -> bool {
        self == Self {
            recording: true,
            ..Self::default()
        }
    }

    /// Names of the running outputs, for the dock's status line.
    pub fn describe(self) -> String {
        [
            (self.streaming, "streaming"),
            (self.recording, "recording"),
            (self.replay_buffer, "replay buffer"),
            (self.virtual_camera, "virtual camera"),
        ]
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, name)| *name)
        .collect::<Vec<_>>()
        .join(", ")
    }
}

/// What to do with a requested video change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Nothing is running: reset video now.
    ApplyNow,
    /// Stop the recording, apply once it stopped, start a new recording.
    RestartRecording,
    /// Wait until every output stopped.
    Queue,
}

/// Decides how to apply a change given the running outputs and the
/// "restart the recording to apply" option.
pub fn action(outputs: Outputs, restart_recording: bool) -> Action {
    if outputs.idle() {
        Action::ApplyNow
    } else if restart_recording && outputs.only_recording() {
        Action::RestartRecording
    } else {
        Action::Queue
    }
}

/// A video change waiting for outputs to stop, keyed by the preset id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pending {
    /// Apply when every output has stopped.
    Queued(String),
    /// Recording was stopped to apply; apply, then start recording again.
    RestartingRecording(String),
}

/// What an output-stopped event means for a pending change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Still waiting.
    Wait,
    /// Apply the preset now.
    Apply(String),
    /// Apply the preset now, then start recording again.
    ApplyAndRestartRecording(String),
}

/// Called whenever an output stopped; `outputs` is the state afterwards.
pub fn on_output_stopped(pending: &Pending, outputs: Outputs) -> Step {
    if !outputs.idle() {
        return Step::Wait;
    }
    match pending {
        Pending::Queued(id) => Step::Apply(id.clone()),
        Pending::RestartingRecording(id) => Step::ApplyAndRestartRecording(id.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECORDING: Outputs = Outputs {
        streaming: false,
        recording: true,
        replay_buffer: false,
        virtual_camera: false,
    };

    #[test]
    fn idle_applies_at_once() {
        assert_eq!(action(Outputs::default(), false), Action::ApplyNow);
        assert_eq!(action(Outputs::default(), true), Action::ApplyNow);
    }

    #[test]
    fn restart_only_when_opted_in_and_recording_is_alone() {
        assert_eq!(action(RECORDING, true), Action::RestartRecording);
        assert_eq!(action(RECORDING, false), Action::Queue);
        let busy = Outputs {
            streaming: true,
            ..RECORDING
        };
        assert_eq!(action(busy, true), Action::Queue);
    }

    #[test]
    fn queued_change_waits_for_the_last_output() {
        let pending = Pending::Queued("p".into());
        let still = Outputs {
            virtual_camera: true,
            ..Outputs::default()
        };
        assert_eq!(on_output_stopped(&pending, still), Step::Wait);
        assert_eq!(
            on_output_stopped(&pending, Outputs::default()),
            Step::Apply("p".into())
        );
        let restart = Pending::RestartingRecording("p".into());
        assert_eq!(
            on_output_stopped(&restart, Outputs::default()),
            Step::ApplyAndRestartRecording("p".into())
        );
    }

    #[test]
    fn describes_running_outputs() {
        let outputs = Outputs {
            streaming: true,
            replay_buffer: true,
            ..Outputs::default()
        };
        assert_eq!(outputs.describe(), "streaming, replay buffer");
    }
}
