//! Real-time WASAPI audio engine (`cpal`), Pattern/Song scheduler, multi-bus FX mixer, and offline WAV renderer.

mod clock;
mod engine;
mod offline;
mod snapshot;

pub use clock::TransportClock;
pub use engine::{
    probe_default_output_device, AudioEngineHandle, EngineCommand, MeterSnapshot, SCRATCH_FRAMES,
};
pub use offline::{
    render_offline_preview_wav, render_project_to_buffers, render_project_to_wav,
};
pub use snapshot::{MAX_AUDIO_CLIPS, MAX_BUSES, MAX_CHANNELS, MAX_DRUM_PADS, MAX_FX_SLOTS};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_clock_advances_accurately() {
        let mut clock = TransportClock::new(48_000, 120.0, 96);
        clock.sample_pos = 48_000;
        // 120 BPM = 2 beats/sec -> 2 * 96 = 192 ticks per second
        assert!((clock.playhead_ticks() - 192.0).abs() < 1e-6);
    }

    #[test]
    fn offline_handle_accepts_commands() {
        let mut handle = AudioEngineHandle::new_offline();
        assert!(handle.send_command(EngineCommand::Play).is_ok());
    }
}
