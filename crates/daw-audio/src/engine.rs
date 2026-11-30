//! Lock-free real-time WASAPI audio engine (`cpal` + `ringbuf`), sequencer/automation scheduler, and 17-bus mixer.

use crate::clock::{sanitize_bpm, SegmentAdvance, TransportClock};
use crate::snapshot::{
    resolve_or_assign_clip_id, AudioProjectSnapshot, AutomationTargetSnap, ChannelSnapshot,
    ClipKindSnapshot, CompLimSnap, DrumPadSnapshot, FxConfigSnap, FxKindTag, FxSlotSnapshot,
    InstrumentSnapshot, SoftSatSnap, StereoDelaySnap, MAX_AUDIO_CLIPS,
    MAX_BUSES, MAX_CHANNELS, MAX_DRUM_PADS, MAX_FX_SLOTS,
};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, SampleFormat, Stream, StreamConfig};
use daw_core::{eval_automation, vol_to_linear, Project, TransportMode};
use daw_dsp::{
    stereo_balance_pan, AlgorithmicReverb, AudioEffect, CompressorLimiter, DrumSynthKit, FmSynth,
    ParametricEq, SamplerSynth, SoftSaturator, StereoDelay, ThreeXOscSynth, UtilityFx,
};
use ringbuf::{
    traits::{Consumer, Observer, Producer, Split},
    HeapCons, HeapProd, HeapRb,
};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

pub const SCRATCH_FRAMES: usize = 2048;
const MAX_ACTIVE_NOTE_OFFS: usize = 512;
const MAX_EVENTS_PER_SEGMENT: usize = 512;
const RT_DELAY_POOL_CAP: usize = 24;
const RT_REVERB_POOL_CAP: usize = 24;
const CMD_RING_CAPACITY: usize = 128;
const METER_RING_CAPACITY: usize = 64;
const GARBAGE_RING_CAPACITY: usize = 512;

/// Commands sent from the UI thread to the real-time audio engine.
#[derive(Debug, Clone)]
pub enum EngineCommand {
    Play,
    Pause,
    Stop,
    SeekTicks(f64),
    SetBpm(f32),
    SetSwing(f32),
    SetTransportMode(TransportMode),
    SetActivePattern(u32),
    SetLoop {
        enabled: bool,
        start_tick: u32,
        end_tick: u32,
    },
    SetMetronome(bool),
    SyncProject(Box<Project>),
    SetSamplerAudio {
        channel_id: u32,
        sample_rate: u32,
        samples: Arc<[[f32; 2]]>,
    },
    SetDrumPadAudio {
        channel_id: u32,
        pad_idx: usize,
        sample_rate: u32,
        samples: Arc<[[f32; 2]]>,
    },
    SetAudioClip {
        path: String,
        sample_rate: u32,
        samples: Arc<[[f32; 2]]>,
    },
    TriggerNote {
        channel_id: u32,
        pitch: u8,
        velocity: u8,
        pan: f32,
    },
    ReleaseNote {
        channel_id: u32,
        pitch: u8,
    },
    TriggerDrumPad {
        channel_id: u32,
        pad_idx: usize,
        velocity: u8,
    },
    PreviewSample {
        sample_rate: u32,
        samples: Arc<[[f32; 2]]>,
    },
    StopAllNotes,
}

/// Lock-free telemetry snapshot sent from the real-time audio callback to the UI thread.
#[derive(Debug, Clone, Copy, Default)]
pub struct MeterSnapshot {
    pub master_peak_l: f32,
    pub master_peak_r: f32,
    pub bus_peaks: [[f32; 2]; MAX_BUSES],
    pub bus_fx_gr_db: [f32; MAX_BUSES],
    pub playhead_ticks: f64,
    pub playing: bool,
    pub cpu_load: f32,
    pub sample_rate: u32,
    pub active_voices: u32,
}

/// RT-safe command variant carrying zero `String`s or unconverted `Project`s.
pub(crate) enum RtCommand {
    Play,
    Pause,
    Stop,
    SeekTicks(f64),
    SetBpm(f32),
    SetSwing(f32),
    SetTransportMode(TransportMode),
    SetActivePattern(u32),
    SetLoop {
        enabled: bool,
        start_tick: u32,
        end_tick: u32,
    },
    SetMetronome(bool),
    SyncProject(Box<AudioProjectSnapshot>),
    SetSamplerAudio {
        channel_id: u32,
        sample_rate: u32,
        samples: Arc<[[f32; 2]]>,
    },
    SetDrumPadAudio {
        channel_id: u32,
        pad_idx: usize,
        sample_rate: u32,
        samples: Arc<[[f32; 2]]>,
    },
    SetAudioClip {
        clip_id: usize,
        sample_rate: u32,
        samples: Arc<[[f32; 2]]>,
    },
    TriggerNote {
        channel_id: u32,
        pitch: u8,
        velocity: u8,
        pan: f32,
    },
    ReleaseNote {
        channel_id: u32,
        pitch: u8,
    },
    TriggerDrumPad {
        channel_id: u32,
        pad_idx: usize,
        velocity: u8,
    },
    PreviewSample {
        sample_rate: u32,
        samples: Arc<[[f32; 2]]>,
    },
    StopAllNotes,
}

pub(crate) enum GarbageItem {
    Snapshot(Box<AudioProjectSnapshot>),
    Sample(Arc<[[f32; 2]]>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveInstrumentKind {
    ThreeXOsc,
    FmSynth,
    DrumKit,
    Sampler,
}

struct ChannelUnit {
    bound_id: Option<u32>,
    kind: ActiveInstrumentKind,
    three_x: ThreeXOscSynth,
    fm: FmSynth,
    drums: DrumSynthKit,
    sampler: SamplerSynth,
    sampler_mirror: Option<Arc<[[f32; 2]]>>,
    drum_pad_mirrors: [Option<Arc<[[f32; 2]]>>; MAX_DRUM_PADS],
    base_cutoff_hz: f32,
    cutoff_mult: f32,
}

impl ChannelUnit {
    fn new() -> Self {
        Self {
            bound_id: None,
            kind: ActiveInstrumentKind::ThreeXOsc,
            three_x: ThreeXOscSynth::default(),
            fm: FmSynth::default(),
            drums: DrumSynthKit::new(),
            sampler: SamplerSynth::default(),
            sampler_mirror: None,
            drum_pad_mirrors: std::array::from_fn(|_| None),
            base_cutoff_hz: 6_500.0,
            cutoff_mult: 1.0,
        }
    }

    fn apply_config(&mut self, cfg: &ChannelSnapshot) {
        let new_kind = match cfg.instrument {
            InstrumentSnapshot::ThreeXOsc(_) => ActiveInstrumentKind::ThreeXOsc,
            InstrumentSnapshot::FmSynth(_) => ActiveInstrumentKind::FmSynth,
            InstrumentSnapshot::DrumKit { .. } => ActiveInstrumentKind::DrumKit,
            InstrumentSnapshot::Sampler(_) => ActiveInstrumentKind::Sampler,
        };
        if self.kind != new_kind {
            self.all_notes_off();
            self.kind = new_kind;
            self.cutoff_mult = 1.0;
        }
        match cfg.instrument {
            InstrumentSnapshot::ThreeXOsc(params) => {
                self.three_x.params = params;
                self.base_cutoff_hz = params.filter_cutoff_hz;
            }
            InstrumentSnapshot::FmSynth(params) => {
                self.fm.params = params;
                self.base_cutoff_hz = params.filter_cutoff_hz;
            }
            InstrumentSnapshot::DrumKit { pads, pad_count } => {
                for (dst, src) in self.drums.pads.iter_mut().zip(pads.iter()).take(pad_count) {
                    apply_drum_pad_snap(dst, src);
                }
            }
            InstrumentSnapshot::Sampler(params) => {
                self.sampler.params = params;
                self.base_cutoff_hz = params.filter_cutoff_hz;
            }
        }
    }

    fn note_on(&mut self, pitch: u8, vel: f32, pan: f32, cutoff_mult: f32) {
        self.cutoff_mult = if cutoff_mult.is_finite() {
            cutoff_mult.clamp(0.125, 8.0)
        } else {
            1.0
        };
        match self.kind {
            ActiveInstrumentKind::ThreeXOsc => {
                self.three_x.params.filter_cutoff_hz =
                    (self.base_cutoff_hz * self.cutoff_mult).clamp(20.0, 20_000.0);
                self.three_x.note_on(pitch, vel, pan);
            }
            ActiveInstrumentKind::FmSynth => {
                self.fm.params.filter_cutoff_hz =
                    (self.base_cutoff_hz * self.cutoff_mult).clamp(20.0, 20_000.0);
                self.fm.note_on(pitch, vel, pan);
            }
            ActiveInstrumentKind::DrumKit => self.drums.note_on(pitch, vel, pan),
            ActiveInstrumentKind::Sampler => {
                self.sampler.params.filter_cutoff_hz =
                    (self.base_cutoff_hz * self.cutoff_mult).clamp(20.0, 20_000.0);
                self.sampler.note_on(pitch, vel, pan);
            }
        }
    }

    fn note_off(&mut self, pitch: u8) {
        match self.kind {
            ActiveInstrumentKind::ThreeXOsc => self.three_x.note_off(pitch),
            ActiveInstrumentKind::FmSynth => self.fm.note_off(pitch),
            ActiveInstrumentKind::DrumKit => self.drums.note_off(pitch),
            ActiveInstrumentKind::Sampler => self.sampler.note_off(pitch),
        }
    }

    fn all_notes_off(&mut self) {
        self.three_x.all_notes_off();
        self.fm.all_notes_off();
        self.drums.all_notes_off();
        self.sampler.all_notes_off();
    }

    fn active_voices(&self) -> usize {
        self.three_x.active_voices()
            + self.fm.active_voices()
            + self.drums.active_voices()
            + self.sampler.active_voices()
    }

    fn set_cutoff_override(&mut self, cutoff_hz: f32) {
        let c = cutoff_hz.clamp(20.0, 20_000.0);
        match self.kind {
            ActiveInstrumentKind::ThreeXOsc => self.three_x.params.filter_cutoff_hz = c,
            ActiveInstrumentKind::FmSynth => self.fm.params.filter_cutoff_hz = c,
            ActiveInstrumentKind::Sampler => self.sampler.params.filter_cutoff_hz = c,
            ActiveInstrumentKind::DrumKit => {}
        }
    }

    fn set_resonance_override(&mut self, res: f32) {
        let r = res.clamp(0.0, 0.98);
        match self.kind {
            ActiveInstrumentKind::ThreeXOsc => self.three_x.params.filter_resonance = r,
            ActiveInstrumentKind::FmSynth => self.fm.params.filter_resonance = r,
            ActiveInstrumentKind::Sampler => self.sampler.params.filter_resonance = r,
            ActiveInstrumentKind::DrumKit => {}
        }
    }

    fn process_add(&mut self, left: &mut [f32], right: &mut [f32], sr: f32) {
        self.three_x.process_stereo_add(left, right, sr);
        self.fm.process_stereo_add(left, right, sr);
        self.drums.process_stereo_add(left, right, sr);
        self.sampler.process_stereo_add(left, right, sr);
    }
}

fn apply_drum_pad_snap(dst: &mut daw_dsp::DrumPad, src: &DrumPadSnapshot) {
    dst.kind = src.kind;
    dst.level = src.level;
    dst.pan = src.pan;
    dst.tune_semitones = src.tune_semitones;
    dst.decay = src.decay_scale;
    dst.mute = src.mute;
    dst.choke_group = src.choke_group;
    dst.midi_note = src.midi_note;
}

struct DelayPoolSlot {
    owner: Option<(usize, u32)>,
    delay: StereoDelay,
}

struct ReverbPoolSlot {
    owner: Option<(usize, u32)>,
    reverb: AlgorithmicReverb,
}

#[derive(Clone, Copy)]
struct ActiveNoteOff {
    active: bool,
    unit_idx: u8,
    pitch: u8,
    end_cont_tick: f64,
}

impl Default for ActiveNoteOff {
    fn default() -> Self {
        Self {
            active: false,
            unit_idx: 0,
            pitch: 0,
            end_cont_tick: 0.0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum EventPriority {
    NoteOff = 0,
    NoteOn = 1,
    Metronome = 2,
}

#[derive(Clone, Copy)]
enum ScheduledEventKind {
    NoteOff {
        unit_idx: u8,
        pitch: u8,
    },
    NoteOn {
        unit_idx: u8,
        pitch: u8,
        velocity: f32,
        pan: f32,
        cutoff_mult: f32,
    },
    Metronome {
        downbeat: bool,
    },
}

#[derive(Clone, Copy)]
struct ScheduledEvent {
    sample_offset: usize,
    priority: EventPriority,
    kind: ScheduledEventKind,
}

impl Default for ScheduledEvent {
    fn default() -> Self {
        Self {
            sample_offset: 0,
            priority: EventPriority::NoteOn,
            kind: ScheduledEventKind::Metronome { downbeat: false },
        }
    }
}

#[derive(Clone, Copy, Default)]
struct MetronomeClick {
    active: bool,
    freq_hz: f32,
    amp: f32,
    phase: f32,
    elapsed_s: f32,
}

impl MetronomeClick {
    fn trigger(&mut self, downbeat: bool) {
        self.active = true;
        self.freq_hz = if downbeat { 1_320.0 } else { 880.0 };
        self.amp = if downbeat { 0.34 } else { 0.24 };
        self.phase = 0.0;
        self.elapsed_s = 0.0;
    }

    fn process_add(&mut self, left: &mut [f32], right: &mut [f32], sr: f32) {
        if !self.active {
            return;
        }
        let dt = 1.0 / sr.max(1_000.0);
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            if self.elapsed_s > 0.045 {
                self.active = false;
                break;
            }
            let env = (-self.elapsed_s / 0.008).exp();
            self.phase = (self.phase + self.freq_hz * dt).rem_euclid(1.0);
            let s = (self.phase * std::f32::consts::TAU).sin() * env * self.amp;
            *l += s;
            *r += s;
            self.elapsed_s += dt;
        }
    }
}

#[derive(Clone)]
struct AudioClipSlot {
    sample_rate: u32,
    samples: Arc<[[f32; 2]]>,
}

struct PreviewPlayback {
    sample_rate: u32,
    samples: Arc<[[f32; 2]]>,
    pos: f64,
}

#[derive(Clone, Copy)]
struct SegmentAutoOverrides {
    master_vol: Option<f32>,
    channel_vol: [Option<f32>; MAX_CHANNELS],
    channel_pan: [Option<f32>; MAX_CHANNELS],
    channel_cutoff: [Option<f32>; MAX_CHANNELS],
    channel_res: [Option<f32>; MAX_CHANNELS],
    bus_vol: [Option<f32>; MAX_BUSES],
    bus_pan: [Option<f32>; MAX_BUSES],
}

impl SegmentAutoOverrides {
    fn clear(&mut self) {
        self.master_vol = None;
        self.channel_vol.fill(None);
        self.channel_pan.fill(None);
        self.channel_cutoff.fill(None);
        self.channel_res.fill(None);
        self.bus_vol.fill(None);
        self.bus_pan.fill(None);
    }
}

/// Pre-allocated, zero-RT-allocation audio engine core shared by live WASAPI and offline WAV renderers.
pub(crate) struct AudioEngineCore {
    pub clock: TransportClock,
    snapshot: Box<AudioProjectSnapshot>,
    active_pattern_id: u32,
    metronome_enabled: bool,
    metronome: MetronomeClick,
    units: Box<[ChannelUnit]>,
    channel_slot_to_unit: [Option<usize>; MAX_CHANNELS],
    audio_clips: Box<[Option<AudioClipSlot>]>,
    preview: Option<PreviewPlayback>,

    // Mixer & FX state (pre-allocated once at construction)
    bus_bufs: Box<[[[f32; SCRATCH_FRAMES]; 2]]>,
    channel_tmp_l: Box<[f32]>,
    channel_tmp_r: Box<[f32]>,
    send_tmp_l: Box<[f32]>,
    send_tmp_r: Box<[f32]>,
    bus_eqs: Box<[[ParametricEq; MAX_FX_SLOTS]]>,
    bus_comps: Box<[[CompressorLimiter; MAX_FX_SLOTS]]>,
    bus_sats: Box<[[SoftSaturator; MAX_FX_SLOTS]]>,
    /// LMMS-style utility effects (bitcrusher, flanger, enhancer, bass booster), one per slot.
    bus_utils: Box<[[UtilityFx; MAX_FX_SLOTS]]>,
    /// FX slot id each utility state currently belongs to (state is cleared when it changes).
    bus_util_ids: [[u32; MAX_FX_SLOTS]; MAX_BUSES],
    delay_pool: Box<[DelayPoolSlot]>,
    reverb_pool: Box<[ReverbPoolSlot]>,
    delay_map: [[Option<usize>; MAX_FX_SLOTS]; MAX_BUSES],
    reverb_map: [[Option<usize>; MAX_FX_SLOTS]; MAX_BUSES],

    // Fixed-capacity event & note-off tables
    active_note_offs: Box<[ActiveNoteOff]>,
    event_buf: Box<[ScheduledEvent]>,
    auto_overrides: Box<SegmentAutoOverrides>,

    // Lock-free rings
    cmd_rx: Option<HeapCons<RtCommand>>,
    meter_tx: Option<HeapProd<MeterSnapshot>>,
    garbage_tx: Option<HeapProd<GarbageItem>>,

    // Live metering state
    /// Consecutive frames each bus FX chain has seen silent input and produced silent output.
    bus_silent_frames: [u32; MAX_BUSES],
    smoothed_cpu: f32,
    bus_peaks: [[f32; 2]; MAX_BUSES],
    bus_fx_gr_db: [f32; MAX_BUSES],
}

impl AudioEngineCore {
    pub(crate) fn new(
        sample_rate: u32,
        initial_snapshot: Box<AudioProjectSnapshot>,
        delay_pool_cap: usize,
        reverb_pool_cap: usize,
        cmd_rx: Option<HeapCons<RtCommand>>,
        meter_tx: Option<HeapProd<MeterSnapshot>>,
        garbage_tx: Option<HeapProd<GarbageItem>>,
    ) -> Box<Self> {
        let sr = sample_rate.max(1);
        let mut clock = TransportClock::new(sr, initial_snapshot.bpm, initial_snapshot.ppq);
        clock.set_swing(initial_snapshot.swing);
        clock.mode = initial_snapshot.transport_mode;
        let active_pattern_id = initial_snapshot.patterns.first().map(|p| p.id).unwrap_or(1);

        let units: Box<[ChannelUnit]> = (0..MAX_CHANNELS)
            .map(|_| ChannelUnit::new())
            .collect::<Vec<_>>()
            .into_boxed_slice();
        let audio_clips: Box<[Option<AudioClipSlot>]> = (0..MAX_AUDIO_CLIPS)
            .map(|_| None)
            .collect::<Vec<_>>()
            .into_boxed_slice();
        let bus_bufs = vec![[[0.0_f32; SCRATCH_FRAMES]; 2]; MAX_BUSES].into_boxed_slice();
        let channel_tmp_l = vec![0.0_f32; SCRATCH_FRAMES].into_boxed_slice();
        let channel_tmp_r = vec![0.0_f32; SCRATCH_FRAMES].into_boxed_slice();
        let send_tmp_l = vec![0.0_f32; SCRATCH_FRAMES].into_boxed_slice();
        let send_tmp_r = vec![0.0_f32; SCRATCH_FRAMES].into_boxed_slice();

        let bus_eqs: Box<[[ParametricEq; MAX_FX_SLOTS]]> = (0..MAX_BUSES)
            .map(|_| std::array::from_fn(|_| ParametricEq::default()))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        let bus_comps: Box<[[CompressorLimiter; MAX_FX_SLOTS]]> = (0..MAX_BUSES)
            .map(|_| std::array::from_fn(|_| CompressorLimiter::default()))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        let bus_sats: Box<[[SoftSaturator; MAX_FX_SLOTS]]> = (0..MAX_BUSES)
            .map(|_| std::array::from_fn(|_| SoftSaturator::default()))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        let bus_utils: Box<[[UtilityFx; MAX_FX_SLOTS]]> = (0..MAX_BUSES)
            .map(|_| std::array::from_fn(|_| UtilityFx::new(sr)))
            .collect::<Vec<_>>()
            .into_boxed_slice();

        let delay_pool: Box<[DelayPoolSlot]> = (0..delay_pool_cap)
            .map(|_| DelayPoolSlot {
                owner: None,
                delay: StereoDelay::new(),
            })
            .collect::<Vec<_>>()
            .into_boxed_slice();
        let reverb_pool: Box<[ReverbPoolSlot]> = (0..reverb_pool_cap)
            .map(|_| ReverbPoolSlot {
                owner: None,
                reverb: AlgorithmicReverb::new(),
            })
            .collect::<Vec<_>>()
            .into_boxed_slice();

        let active_note_offs = vec![ActiveNoteOff::default(); MAX_ACTIVE_NOTE_OFFS].into_boxed_slice();
        let event_buf = vec![ScheduledEvent::default(); MAX_EVENTS_PER_SEGMENT].into_boxed_slice();
        let auto_overrides = Box::new(SegmentAutoOverrides {
            master_vol: None,
            channel_vol: [None; MAX_CHANNELS],
            channel_pan: [None; MAX_CHANNELS],
            channel_cutoff: [None; MAX_CHANNELS],
            channel_res: [None; MAX_CHANNELS],
            bus_vol: [None; MAX_BUSES],
            bus_pan: [None; MAX_BUSES],
        });

        let mut core = Box::new(Self {
            clock,
            snapshot: initial_snapshot,
            active_pattern_id,
            metronome_enabled: false,
            metronome: MetronomeClick::default(),
            units,
            channel_slot_to_unit: [None; MAX_CHANNELS],
            audio_clips,
            preview: None,
            bus_bufs,
            channel_tmp_l,
            channel_tmp_r,
            send_tmp_l,
            send_tmp_r,
            bus_eqs,
            bus_comps,
            bus_sats,
            bus_utils,
            bus_util_ids: [[0; MAX_FX_SLOTS]; MAX_BUSES],
            delay_pool,
            reverb_pool,
            delay_map: [[None; MAX_FX_SLOTS]; MAX_BUSES],
            reverb_map: [[None; MAX_FX_SLOTS]; MAX_BUSES],
            active_note_offs,
            event_buf,
            auto_overrides,
            cmd_rx,
            meter_tx,
            garbage_tx,
            bus_silent_frames: [u32::MAX; MAX_BUSES],
            smoothed_cpu: 0.0,
            bus_peaks: [[0.0; 2]; MAX_BUSES],
            bus_fx_gr_db: [0.0; MAX_BUSES],
        });

        core.apply_snapshot_bindings(true);
        core
    }

    #[inline]
    fn push_garbage(&mut self, item: GarbageItem) {
        if let Some(ref mut tx) = self.garbage_tx {
            let _ = tx.try_push(item);
        }
    }

    fn drain_commands(&mut self) {
        while let Some(cmd) = self.cmd_rx.as_mut().and_then(|rx| rx.try_pop()) {
            self.handle_command(cmd);
        }
    }

    pub(crate) fn handle_command(&mut self, cmd: RtCommand) {
        match cmd {
            RtCommand::Play => {
                self.clock.playing = true;
            }
            RtCommand::Pause => {
                self.clock.playing = false;
                self.stop_all_notes_internal();
            }
            RtCommand::Stop => {
                self.clock.playing = false;
                self.clock.seek_ticks(0.0);
                self.stop_all_notes_internal();
                self.metronome.active = false;
            }
            RtCommand::SeekTicks(ticks) => {
                self.clock.seek_ticks(ticks);
                self.stop_all_notes_internal();
            }
            RtCommand::SetBpm(bpm) => {
                self.clock.set_bpm(bpm);
            }
            RtCommand::SetSwing(swing) => {
                self.clock.set_swing(swing);
            }
            RtCommand::SetTransportMode(mode) => {
                if self.clock.mode != mode {
                    self.clock.mode = mode;
                    self.stop_all_notes_internal();
                }
            }
            RtCommand::SetActivePattern(pat_id) => {
                if self.active_pattern_id != pat_id {
                    self.active_pattern_id = pat_id;
                    let pat_len = self.active_pattern_length_ticks();
                    self.clock.sync_lengths(pat_len, self.snapshot.song_length_ticks);
                    if self.clock.mode == TransportMode::Pattern {
                        self.stop_all_notes_internal();
                    }
                }
            }
            RtCommand::SetLoop {
                enabled,
                start_tick,
                end_tick,
            } => {
                self.clock.loop_enabled = enabled;
                self.clock.loop_start_tick = start_tick;
                self.clock.loop_end_tick = end_tick;
            }
            RtCommand::SetMetronome(enabled) => {
                self.metronome_enabled = enabled;
                if !enabled {
                    self.metronome.active = false;
                }
            }
            RtCommand::SyncProject(new_snap) => {
                let old = std::mem::replace(&mut self.snapshot, new_snap);
                self.push_garbage(GarbageItem::Snapshot(old));
                self.apply_snapshot_bindings(false);
            }
            RtCommand::SetSamplerAudio {
                channel_id,
                sample_rate,
                samples,
            } => {
                if let Some(u_idx) = self.find_or_claim_unit(channel_id) {
                    let sr = sample_rate.max(1) as f32;
                    if samples.is_empty() {
                        let old = self.units[u_idx].sampler_mirror.take();
                        self.units[u_idx].sampler.clear_sample();
                        if let Some(prev) = old {
                            self.push_garbage(GarbageItem::Sample(prev));
                        }
                    } else {
                        let old = self.units[u_idx].sampler_mirror.replace(Arc::clone(&samples));
                        self.units[u_idx].sampler.set_sample(sr, samples);
                        if let Some(prev) = old {
                            self.push_garbage(GarbageItem::Sample(prev));
                        }
                    }
                } else {
                    self.push_garbage(GarbageItem::Sample(samples));
                }
            }
            RtCommand::SetDrumPadAudio {
                channel_id,
                pad_idx,
                sample_rate,
                samples,
            } => {
                if pad_idx < MAX_DRUM_PADS {
                    if let Some(u_idx) = self.find_or_claim_unit(channel_id) {
                        let sr = sample_rate.max(1) as f32;
                        if samples.is_empty() {
                            let old = self.units[u_idx].drum_pad_mirrors[pad_idx].take();
                            self.units[u_idx].drums.clear_pad_sample(pad_idx);
                            if let Some(prev) = old {
                                self.push_garbage(GarbageItem::Sample(prev));
                            }
                        } else {
                            let old = self.units[u_idx].drum_pad_mirrors[pad_idx]
                                .replace(Arc::clone(&samples));
                            self.units[u_idx].drums.set_pad_sample(pad_idx, sr, samples);
                            if let Some(prev) = old {
                                self.push_garbage(GarbageItem::Sample(prev));
                            }
                        }
                        return;
                    }
                }
                self.push_garbage(GarbageItem::Sample(samples));
            }
            RtCommand::SetAudioClip {
                clip_id,
                sample_rate,
                samples,
            } => {
                if clip_id < MAX_AUDIO_CLIPS {
                    let new_slot = if samples.is_empty() {
                        None
                    } else {
                        Some(AudioClipSlot {
                            sample_rate: sample_rate.max(1),
                            samples,
                        })
                    };
                    let old = std::mem::replace(&mut self.audio_clips[clip_id], new_slot);
                    if let Some(prev) = old {
                        self.push_garbage(GarbageItem::Sample(prev.samples));
                    }
                } else {
                    self.push_garbage(GarbageItem::Sample(samples));
                }
            }
            RtCommand::TriggerNote {
                channel_id,
                pitch,
                velocity,
                pan,
            } => {
                if let Some(u_idx) = self.find_unit_by_id(channel_id) {
                    let vel = f32::from(velocity.min(127)) / 127.0;
                    let p = if pan.is_finite() {
                        pan.clamp(-1.0, 1.0)
                    } else {
                        0.0
                    };
                    self.units[u_idx].note_on(pitch, vel, p, 1.0);
                }
            }
            RtCommand::ReleaseNote { channel_id, pitch } => {
                if let Some(u_idx) = self.find_unit_by_id(channel_id) {
                    self.units[u_idx].note_off(pitch);
                }
            }
            RtCommand::TriggerDrumPad {
                channel_id,
                pad_idx,
                velocity,
            } => {
                if let Some(u_idx) = self.find_unit_by_id(channel_id) {
                    let vel = f32::from(velocity.min(127)) / 127.0;
                    self.units[u_idx].drums.trigger_pad(pad_idx, vel, 0.0);
                }
            }
            RtCommand::PreviewSample {
                sample_rate,
                samples,
            } => {
                let next = if samples.is_empty() {
                    None
                } else {
                    Some(PreviewPlayback {
                        sample_rate: sample_rate.max(1),
                        samples,
                        pos: 0.0,
                    })
                };
                if let Some(old) = std::mem::replace(&mut self.preview, next) {
                    self.push_garbage(GarbageItem::Sample(old.samples));
                }
            }
            RtCommand::StopAllNotes => {
                self.stop_all_notes_internal();
                if let Some(old) = self.preview.take() {
                    self.push_garbage(GarbageItem::Sample(old.samples));
                }
            }
        }
    }

    fn find_unit_by_id(&self, channel_id: u32) -> Option<usize> {
        self.units
            .iter()
            .position(|u| u.bound_id == Some(channel_id))
    }

    fn find_or_claim_unit(&mut self, channel_id: u32) -> Option<usize> {
        if let Some(idx) = self.find_unit_by_id(channel_id) {
            return Some(idx);
        }
        if let Some(idx) = self.units.iter().position(|u| u.bound_id.is_none()) {
            self.units[idx].bound_id = Some(channel_id);
            return Some(idx);
        }
        None
    }

    fn stop_all_notes_internal(&mut self) {
        for u in self.units.iter_mut() {
            u.all_notes_off();
        }
        for n in self.active_note_offs.iter_mut() {
            n.active = false;
        }
    }

    fn apply_snapshot_bindings(&mut self, _sync_transport_from_snap: bool) {
        self.clock.set_bpm(self.snapshot.bpm);
        self.clock.set_swing(self.snapshot.swing);
        self.clock.mode = self.snapshot.transport_mode;
        self.clock.ppq = self.snapshot.ppq.max(1);

        // Ensure active_pattern_id points to an existing pattern if current ID vanished.
        if !self
            .snapshot
            .patterns
            .iter()
            .any(|p| p.id == self.active_pattern_id)
        {
            if let Some(first) = self.snapshot.patterns.first() {
                self.active_pattern_id = first.id;
            }
        }
        let pat_len = self.active_pattern_length_ticks();
        self.clock
            .sync_lengths(pat_len, self.snapshot.song_length_ticks);

        // Reclaim units whose channel IDs were deleted.
        for u_idx in 0..MAX_CHANNELS {
            if let Some(id) = self.units[u_idx].bound_id {
                let still_present = self.snapshot.channels.iter().any(|c| c.id == id);
                if !still_present {
                    self.units[u_idx].bound_id = None;
                    self.units[u_idx].all_notes_off();
                    if let Some(old_s) = self.units[u_idx].sampler_mirror.take() {
                        self.units[u_idx].sampler.clear_sample();
                        self.push_garbage(GarbageItem::Sample(old_s));
                    }
                    for pad_idx in 0..MAX_DRUM_PADS {
                        if let Some(old_p) = self.units[u_idx].drum_pad_mirrors[pad_idx].take() {
                            self.units[u_idx].drums.clear_pad_sample(pad_idx);
                            self.push_garbage(GarbageItem::Sample(old_p));
                        }
                    }
                }
            }
        }

        // Bind every snapshot channel to a persistent unit slot.
        self.channel_slot_to_unit.fill(None);
        let ch_count = self.snapshot.channels.len().min(MAX_CHANNELS);
        for ch_slot in 0..ch_count {
            let ch_cfg = self.snapshot.channels[ch_slot];
            if let Some(u_idx) = self.find_or_claim_unit(ch_cfg.id) {
                self.units[u_idx].apply_config(&ch_cfg);
                self.channel_slot_to_unit[ch_slot] = Some(u_idx);
            }
        }

        // Release delay/reverb pool slots no longer owned by any active slot.
        for d in self.delay_pool.iter_mut() {
            if let Some((bus_idx, slot_id)) = d.owner {
                let keep = bus_idx < MAX_BUSES
                    && self.snapshot.mixer_buses[bus_idx].fx_chain.iter().any(|s| {
                        matches!(
                            s,
                            Some(FxSlotSnapshot {
                                id,
                                effect: FxConfigSnap::StereoDelay(_),
                                ..
                            }) if *id == slot_id
                        )
                    });
                if !keep {
                    d.owner = None;
                    d.delay.reset();
                }
            }
        }
        for r in self.reverb_pool.iter_mut() {
            if let Some((bus_idx, slot_id)) = r.owner {
                let keep = bus_idx < MAX_BUSES
                    && self.snapshot.mixer_buses[bus_idx].fx_chain.iter().any(|s| {
                        matches!(
                            s,
                            Some(FxSlotSnapshot {
                                id,
                                effect: FxConfigSnap::AlgorithmicReverb { .. },
                                ..
                            }) if *id == slot_id
                        )
                    });
                if !keep {
                    r.owner = None;
                    r.reverb.reset();
                }
            }
        }

        // Update FX slot params & pool maps across all 17 buses.
        self.delay_map = [[None; MAX_FX_SLOTS]; MAX_BUSES];
        self.reverb_map = [[None; MAX_FX_SLOTS]; MAX_BUSES];
        let bpm = self.clock.bpm;

        for bus_idx in 0..MAX_BUSES {
            for slot_idx in 0..MAX_FX_SLOTS {
                let Some(slot) = self.snapshot.mixer_buses[bus_idx].fx_chain[slot_idx] else {
                    continue;
                };
                match slot.effect {
                    FxConfigSnap::ParametricEq(bands) => {
                        let eq = &mut self.bus_eqs[bus_idx][slot_idx];
                        eq.bands[..5].copy_from_slice(&bands);
                        eq.bands[5].enabled = false;
                        eq.bands[6].enabled = false;
                        eq.mix = slot.mix;
                        eq.bypassed = !slot.enabled;
                    }
                    FxConfigSnap::CompressorLimiter(cfg) => {
                        let comp = &mut self.bus_comps[bus_idx][slot_idx];
                        apply_comp_config(comp, &cfg, slot.mix, !slot.enabled);
                    }
                    FxConfigSnap::StereoDelay(cfg) => {
                        if let Some(p_idx) = self.acquire_delay_pool(bus_idx, slot.id) {
                            apply_delay_config(
                                &mut self.delay_pool[p_idx].delay,
                                &cfg,
                                bpm,
                                slot.mix,
                                !slot.enabled,
                            );
                            self.delay_map[bus_idx][slot_idx] = Some(p_idx);
                        }
                    }
                    FxConfigSnap::AlgorithmicReverb {
                        room_size,
                        decay,
                        damping,
                        pre_delay_ms,
                        width,
                    } => {
                        if let Some(p_idx) = self.acquire_reverb_pool(bus_idx, slot.id) {
                            let rev = &mut self.reverb_pool[p_idx].reverb;
                            rev.room_size = room_size;
                            rev.decay = decay;
                            rev.damping = damping;
                            rev.pre_delay_ms = pre_delay_ms;
                            rev.width = width;
                            rev.mix = slot.mix;
                            rev.bypassed = !slot.enabled;
                            self.reverb_map[bus_idx][slot_idx] = Some(p_idx);
                        }
                    }
                    FxConfigSnap::SoftSaturator(cfg) => {
                        let sat = &mut self.bus_sats[bus_idx][slot_idx];
                        apply_sat_config(sat, &cfg, slot.mix, !slot.enabled);
                    }
                    FxConfigSnap::Utility(_) => {
                        if self.bus_util_ids[bus_idx][slot_idx] != slot.id {
                            self.bus_util_ids[bus_idx][slot_idx] = slot.id;
                            self.bus_utils[bus_idx][slot_idx].reset();
                        }
                    }
                }
            }
        }
    }

    fn acquire_delay_pool(&mut self, bus_idx: usize, slot_id: u32) -> Option<usize> {
        if let Some(idx) = self
            .delay_pool
            .iter()
            .position(|d| d.owner == Some((bus_idx, slot_id)))
        {
            return Some(idx);
        }
        if let Some(idx) = self.delay_pool.iter().position(|d| d.owner.is_none()) {
            self.delay_pool[idx].owner = Some((bus_idx, slot_id));
            self.delay_pool[idx].delay.reset();
            return Some(idx);
        }
        None
    }

    fn acquire_reverb_pool(&mut self, bus_idx: usize, slot_id: u32) -> Option<usize> {
        if let Some(idx) = self
            .reverb_pool
            .iter()
            .position(|r| r.owner == Some((bus_idx, slot_id)))
        {
            return Some(idx);
        }
        if let Some(idx) = self.reverb_pool.iter().position(|r| r.owner.is_none()) {
            self.reverb_pool[idx].owner = Some((bus_idx, slot_id));
            self.reverb_pool[idx].reverb.reset();
            return Some(idx);
        }
        None
    }

    fn active_pattern_idx(&self) -> Option<usize> {
        self.snapshot
            .patterns
            .iter()
            .position(|p| p.id == self.active_pattern_id)
            .or(if self.snapshot.patterns.is_empty() {
                None
            } else {
                Some(0)
            })
    }

    fn active_pattern_length_ticks(&self) -> u32 {
        self.active_pattern_idx()
            .map(|i| self.snapshot.patterns[i].length_ticks.max(1))
            .unwrap_or_else(|| u32::from(self.clock.ppq.max(1)) * 4)
    }

    /// Processes an arbitrary-sized stereo output block (`left.len() == right.len()`) on the RT thread or offline.
    pub(crate) fn process_block(&mut self, out_l: &mut [f32], out_r: &mut [f32]) {
        let total_frames = out_l.len().min(out_r.len());
        if total_frames == 0 {
            return;
        }
        let start_time = Instant::now();
        // Decaying filters / envelopes drift into denormal floats, which are 10-100x slower
        // to compute. Treat them as zero for the duration of this audio block.
        let _denormal_guard = DenormalGuard::new();

        self.drain_commands();

        // Decay peak meters per host block for responsive UI display.
        for b in 0..MAX_BUSES {
            self.bus_peaks[b][0] *= 0.65;
            self.bus_peaks[b][1] *= 0.65;
            self.bus_fx_gr_db[b] = 0.0;
        }

        let mut offset = 0;
        while offset < total_frames {
            let chunk_frames = (total_frames - offset).min(SCRATCH_FRAMES);
            if self.clock.playing {
                let mut seg_done = 0;
                while seg_done < chunk_frames {
                    let rem = chunk_frames - seg_done;
                    if let Some(seg) = self.clock.advance_segment(rem) {
                        let f_count = seg.frames;
                        self.process_playing_segment(
                            &seg,
                            &mut out_l[offset + seg_done..offset + seg_done + f_count],
                            &mut out_r[offset + seg_done..offset + seg_done + f_count],
                        );
                        seg_done += f_count;
                    } else {
                        // Transport stopped right at song end; render remaining tail frames.
                        self.process_idle_segment(
                            rem,
                            &mut out_l[offset + seg_done..offset + seg_done + rem],
                            &mut out_r[offset + seg_done..offset + seg_done + rem],
                        );
                        seg_done += rem;
                    }
                }
            } else {
                self.process_idle_segment(
                    chunk_frames,
                    &mut out_l[offset..offset + chunk_frames],
                    &mut out_r[offset..offset + chunk_frames],
                );
            }
            offset += chunk_frames;
        }

        let elapsed_s = start_time.elapsed().as_secs_f32();
        let block_s = total_frames as f32 / self.clock.sample_rate.max(1) as f32;
        let inst_cpu = if block_s > 0.0 {
            (elapsed_s / block_s).clamp(0.0, 2.0)
        } else {
            0.0
        };
        self.smoothed_cpu = self.smoothed_cpu * 0.8 + inst_cpu * 0.2;

        if self.meter_tx.is_some() {
            let active_voices: u32 = self
                .units
                .iter()
                .map(|u| u.active_voices() as u32)
                .sum();
            let snap = MeterSnapshot {
                master_peak_l: self.bus_peaks[0][0],
                master_peak_r: self.bus_peaks[0][1],
                bus_peaks: self.bus_peaks,
                bus_fx_gr_db: self.bus_fx_gr_db,
                playhead_ticks: self.clock.playhead_ticks(),
                playing: self.clock.playing,
                cpu_load: self.smoothed_cpu,
                sample_rate: self.clock.sample_rate,
                active_voices,
            };
            if let Some(ref mut tx) = self.meter_tx {
                let _ = tx.try_push(snap);
            }
        }
    }

    pub(crate) fn total_active_voices(&self) -> usize {
        self.units.iter().map(|u| u.active_voices()).sum()
    }

    fn process_idle_segment(&mut self, frames: usize, out_l: &mut [f32], out_r: &mut [f32]) {
        self.clear_bus_buffers(frames);
        self.auto_overrides.clear();
        self.render_all_channels(0, frames);
        self.render_preview_sample(frames);
        self.mix_and_master(frames, out_l, out_r);
    }

    fn process_playing_segment(
        &mut self,
        seg: &SegmentAdvance,
        out_l: &mut [f32],
        out_r: &mut [f32],
    ) {
        let frames = seg.frames;
        self.clear_bus_buffers(frames);
        self.auto_overrides.clear();

        // 1. Evaluate Song automation curves for this segment.
        if self.clock.mode == TransportMode::Song {
            self.evaluate_song_automation(seg.t0);
        }

        // 2. Collect all sample-accurate events inside [scan_start, scan_end) & [cont_start, cont_end).
        let event_count = self.collect_segment_events(seg);
        if event_count > 1 {
            self.event_buf[..event_count].sort_unstable_by(|a, b| {
                a.sample_offset
                    .cmp(&b.sample_offset)
                    .then_with(|| a.priority.cmp(&b.priority))
            });
        }

        // 3. Render channels & metronome across sample-accurate sub-slices.
        let sr = self.clock.sample_rate as f32;
        let mut cursor = 0;
        let mut ev_idx = 0;

        while cursor < frames {
            while ev_idx < event_count && self.event_buf[ev_idx].sample_offset <= cursor {
                let kind = self.event_buf[ev_idx].kind;
                self.dispatch_scheduled_event(kind);
                ev_idx += 1;
            }
            let next_pos = if ev_idx < event_count {
                self.event_buf[ev_idx].sample_offset.min(frames)
            } else {
                frames
            };
            if next_pos > cursor {
                self.render_all_channels(cursor, next_pos);
                let [bus0_l, bus0_r] = &mut self.bus_bufs[0];
                self.metronome.process_add(
                    &mut bus0_l[cursor..next_pos],
                    &mut bus0_r[cursor..next_pos],
                    sr,
                );
                cursor = next_pos;
            }
        }
        // Flush any events scheduled right at end-of-segment (`sample_offset == frames`, shouldn't happen).
        while ev_idx < event_count {
            let kind = self.event_buf[ev_idx].kind;
            self.dispatch_scheduled_event(kind);
            ev_idx += 1;
        }

        if seg.stopped_at_end {
            self.stop_all_notes_internal();
        }

        // 4. Render Song Audio clips & Preview sample into target buses.
        if self.clock.mode == TransportMode::Song {
            self.render_song_audio_clips(seg);
        }
        self.render_preview_sample(frames);

        // 5. Run Mixer buses -> sends -> Master FX -> soft-clip safety guard.
        self.mix_and_master(frames, out_l, out_r);
    }

    fn clear_bus_buffers(&mut self, frames: usize) {
        for b in 0..MAX_BUSES {
            self.bus_bufs[b][0][..frames].fill(0.0);
            self.bus_bufs[b][1][..frames].fill(0.0);
        }
    }

    fn evaluate_song_automation(&mut self, tick: f64) {
        let any_track_solo = self.snapshot.tracks.iter().any(|t| t.solo);
        let cur_tick_u32 = tick.max(0.0).floor() as u32;
        for clip in &self.snapshot.clips {
            if clip.muted {
                continue;
            }
            if let Some(tr) = self.snapshot.tracks.get(clip.track_index) {
                if tr.muted || (any_track_solo && !tr.solo) {
                    continue;
                }
            }
            let end_tick = clip.start_tick.saturating_add(clip.length_ticks);
            if cur_tick_u32 < clip.start_tick || cur_tick_u32 >= end_tick {
                continue;
            }
            if let ClipKindSnapshot::Automation { target, points } = &clip.kind {
                if points.is_empty() {
                    continue;
                }
                let local_tick = cur_tick_u32.saturating_sub(clip.start_tick);
                let val = eval_automation(points, local_tick);
                if !val.is_finite() {
                    continue;
                }
                match *target {
                    AutomationTargetSnap::MasterVolume => {
                        self.auto_overrides.master_vol = Some(val.clamp(0.0, 1.25));
                    }
                    AutomationTargetSnap::ChannelVolume { channel_slot } => {
                        if channel_slot < MAX_CHANNELS {
                            self.auto_overrides.channel_vol[channel_slot] =
                                Some(val.clamp(0.0, 1.5));
                        }
                    }
                    AutomationTargetSnap::ChannelPan { channel_slot } => {
                        if channel_slot < MAX_CHANNELS {
                            self.auto_overrides.channel_pan[channel_slot] =
                                Some((val.clamp(0.0, 1.0) * 2.0 - 1.0).clamp(-1.0, 1.0));
                        }
                    }
                    AutomationTargetSnap::ChannelCutoff { channel_slot } => {
                        if channel_slot < MAX_CHANNELS {
                            let hz = if val <= 1.0 {
                                80.0 * (18_000.0 / 80.0_f32).powf(val.clamp(0.0, 1.0))
                            } else {
                                val.clamp(20.0, 20_000.0)
                            };
                            self.auto_overrides.channel_cutoff[channel_slot] = Some(hz);
                        }
                    }
                    AutomationTargetSnap::ChannelResonance { channel_slot } => {
                        if channel_slot < MAX_CHANNELS {
                            self.auto_overrides.channel_res[channel_slot] =
                                Some(val.clamp(0.0, 0.98));
                        }
                    }
                    AutomationTargetSnap::MixerVolume { bus_index } => {
                        if bus_index < MAX_BUSES {
                            self.auto_overrides.bus_vol[bus_index] = Some(val.clamp(0.0, 1.25));
                        }
                    }
                    AutomationTargetSnap::MixerPan { bus_index } => {
                        if bus_index < MAX_BUSES {
                            self.auto_overrides.bus_pan[bus_index] =
                                Some((val.clamp(0.0, 1.0) * 2.0 - 1.0).clamp(-1.0, 1.0));
                        }
                    }
                    AutomationTargetSnap::FxMix { bus_index, slot_id } => {
                        if bus_index < MAX_BUSES {
                            let mix = val.clamp(0.0, 1.0);
                            for slot_idx in 0..MAX_FX_SLOTS {
                                if let Some(slot) =
                                    self.snapshot.mixer_buses[bus_index].fx_chain[slot_idx]
                                {
                                    if slot.id == slot_id {
                                        self.bus_eqs[bus_index][slot_idx].mix = mix;
                                        self.bus_comps[bus_index][slot_idx].mix = mix;
                                        self.bus_sats[bus_index][slot_idx].mix = mix;
                                        if let Some(p) = self.delay_map[bus_index][slot_idx] {
                                            self.delay_pool[p].delay.mix = mix;
                                        }
                                        if let Some(p) = self.reverb_map[bus_index][slot_idx] {
                                            self.reverb_pool[p].reverb.mix = mix;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    AutomationTargetSnap::Unsupported => {}
                }
            }
        }
    }

    fn collect_segment_events(&mut self, seg: &SegmentAdvance) -> usize {
        let mut count = 0_usize;
        let cont_end = seg.cont_start + seg.frames as f64 * seg.dt;

        // 1. Collect due NoteOff events from active_note_offs.
        for slot in self.active_note_offs.iter_mut() {
            if !slot.active {
                continue;
            }
            if slot.end_cont_tick < cont_end {
                let offset = if slot.end_cont_tick <= seg.cont_start {
                    0
                } else {
                    (((slot.end_cont_tick - seg.cont_start) / seg.dt).ceil() as usize)
                        .min(seg.frames - 1)
                };
                if count < MAX_EVENTS_PER_SEGMENT {
                    self.event_buf[count] = ScheduledEvent {
                        sample_offset: offset,
                        priority: EventPriority::NoteOff,
                        kind: ScheduledEventKind::NoteOff {
                            unit_idx: slot.unit_idx,
                            pitch: slot.pitch,
                        },
                    };
                    count += 1;
                }
                slot.active = false;
            }
        }

        // 2. Collect Metronome beat events if enabled.
        if self.metronome_enabled {
            let ppq = f64::from(self.clock.ppq.max(1));
            let first_beat = (seg.scan_start / ppq).ceil().max(0.0) as u64;
            let mut b = first_beat;
            loop {
                let beat_tick = (b as f64) * ppq;
                if beat_tick >= seg.scan_end || count >= MAX_EVENTS_PER_SEGMENT {
                    break;
                }
                if beat_tick >= seg.scan_start {
                    let offset = tick_to_sample_offset(beat_tick, seg);
                    self.event_buf[count] = ScheduledEvent {
                        sample_offset: offset,
                        priority: EventPriority::Metronome,
                        kind: ScheduledEventKind::Metronome {
                            downbeat: b.is_multiple_of(4),
                        },
                    };
                    count += 1;
                }
                b += 1;
            }
        }

        // 3. Collect Step & Note triggers for active mode.
        match self.clock.mode {
            TransportMode::Pattern => {
                if let Some(pat_idx) = self.active_pattern_idx() {
                    count = self.collect_pattern_events(
                        pat_idx,
                        0.0,
                        u32::MAX,
                        seg,
                        cont_end,
                        count,
                    );
                }
            }
            TransportMode::Song => {
                let any_track_solo = self.snapshot.tracks.iter().any(|t| t.solo);
                for c_idx in 0..self.snapshot.clips.len() {
                    let (muted, track_index, start_tick, length_ticks, pat_idx) = {
                        let clip = &self.snapshot.clips[c_idx];
                        let pat_idx = match clip.kind {
                            ClipKindSnapshot::Pattern { pattern_idx } => pattern_idx,
                            _ => None,
                        };
                        (
                            clip.muted,
                            clip.track_index,
                            clip.start_tick,
                            clip.length_ticks,
                            pat_idx,
                        )
                    };
                    if muted || length_ticks == 0 {
                        continue;
                    }
                    let Some(p_idx) = pat_idx else {
                        continue;
                    };
                    if let Some(tr) = self.snapshot.tracks.get(track_index) {
                        if tr.muted || (any_track_solo && !tr.solo) {
                            continue;
                        }
                    }
                    let clip_start = f64::from(start_tick);
                    let clip_end = f64::from(start_tick.saturating_add(length_ticks));
                    if seg.scan_end <= clip_start || seg.scan_start >= clip_end {
                        continue;
                    }
                    count = self.collect_pattern_events(
                        p_idx,
                        clip_start,
                        length_ticks,
                        seg,
                        cont_end,
                        count,
                    );
                }
            }
        }

        count
    }

    fn collect_pattern_events(
        &mut self,
        pat_idx: usize,
        clip_start_tick: f64,
        clip_len_ticks: u32,
        seg: &SegmentAdvance,
        cont_end: f64,
        mut count: usize,
    ) -> usize {
        let step_ticks = self.clock.step_ticks();
        let clip_end_tick = clip_start_tick + f64::from(clip_len_ticks);
        let row_count = self.snapshot.patterns[pat_idx].channel_rows.len();
        let step_count = self.snapshot.patterns[pat_idx].step_count;

        for row_idx in 0..row_count {
            let (ch_slot, is_drum_kit) = {
                let row = &self.snapshot.patterns[pat_idx].channel_rows[row_idx];
                (row.channel_slot, row.is_drum_kit)
            };
            let Some(unit_idx) = self
                .channel_slot_to_unit
                .get(ch_slot)
                .copied()
                .flatten()
            else {
                continue;
            };

            // A) Step sequencer steps with FL-style swing on odd 16th steps.
            let num_steps = self.snapshot.patterns[pat_idx].channel_rows[row_idx]
                .steps
                .len()
                .min(step_count);
            for s_idx in 0..num_steps {
                let (active, vel_u8, pan_u8, pitch_offset, cutoff_offset) = {
                    let st = &self.snapshot.patterns[pat_idx].channel_rows[row_idx].steps[s_idx];
                    (
                        st.active,
                        st.velocity,
                        st.pan,
                        st.pitch_offset,
                        st.filter_cutoff_offset,
                    )
                };
                if !active || count >= MAX_EVENTS_PER_SEGMENT {
                    continue;
                }
                let local_tick = self.clock.swing_step_tick(s_idx);
                let abs_tick = clip_start_tick + local_tick;
                if abs_tick >= clip_end_tick {
                    continue;
                }
                if abs_tick >= seg.scan_start && abs_tick < seg.scan_end {
                    let offset = tick_to_sample_offset(abs_tick, seg);
                    let base_pitch = if is_drum_kit { 36_i16 } else { 60_i16 };
                    let pitch = (base_pitch + i16::from(pitch_offset)).clamp(0, 127) as u8;
                    let velocity = f32::from(vel_u8.min(127)) / 127.0;
                    let pan = ((f32::from(pan_u8.min(127)) - 64.0) / 64.0).clamp(-1.0, 1.0);
                    let cutoff_mult = 2.0_f32.powf(f32::from(cutoff_offset) / 24.0);
                    let dur_ticks = step_ticks * 0.85;
                    count = self.push_note_trigger_and_release(
                        count,
                        offset,
                        unit_idx as u8,
                        pitch,
                        velocity,
                        pan,
                        cutoff_mult,
                        dur_ticks,
                        seg,
                        cont_end,
                    );
                }
            }

            // B) Piano roll notes (sorted by start_tick).
            let num_notes = self.snapshot.patterns[pat_idx].channel_rows[row_idx]
                .notes
                .len();
            for n_idx in 0..num_notes {
                let (start_tick, dur_ticks_u32, pitch, vel_u8, pan_u8) = {
                    let n = &self.snapshot.patterns[pat_idx].channel_rows[row_idx].notes[n_idx];
                    (n.start_tick, n.duration_ticks, n.pitch, n.velocity, n.pan)
                };
                let abs_tick = clip_start_tick + f64::from(start_tick);
                if abs_tick >= seg.scan_end || abs_tick >= clip_end_tick {
                    break;
                }
                if abs_tick >= seg.scan_start && count < MAX_EVENTS_PER_SEGMENT {
                    let offset = tick_to_sample_offset(abs_tick, seg);
                    let velocity = f32::from(vel_u8.min(127)) / 127.0;
                    let pan = ((f32::from(pan_u8.min(127)) - 64.0) / 64.0).clamp(-1.0, 1.0);
                    let dur_ticks = f64::from(dur_ticks_u32.max(1));
                    count = self.push_note_trigger_and_release(
                        count,
                        offset,
                        unit_idx as u8,
                        pitch,
                        velocity,
                        pan,
                        1.0,
                        dur_ticks,
                        seg,
                        cont_end,
                    );
                }
            }
        }
        count
    }

    #[allow(clippy::too_many_arguments)]
    fn push_note_trigger_and_release(
        &mut self,
        mut count: usize,
        offset: usize,
        unit_idx: u8,
        pitch: u8,
        velocity: f32,
        pan: f32,
        cutoff_mult: f32,
        dur_ticks: f64,
        seg: &SegmentAdvance,
        cont_end: f64,
    ) -> usize {
        if count < MAX_EVENTS_PER_SEGMENT {
            self.event_buf[count] = ScheduledEvent {
                sample_offset: offset,
                priority: EventPriority::NoteOn,
                kind: ScheduledEventKind::NoteOn {
                    unit_idx,
                    pitch,
                    velocity,
                    pan,
                    cutoff_mult,
                },
            };
            count += 1;
        }
        let trigger_cont = seg.cont_start + offset as f64 * seg.dt;
        let off_cont = trigger_cont + dur_ticks;
        if off_cont < cont_end {
            let off_offset = (offset + ((dur_ticks / seg.dt).ceil() as usize).max(1))
                .min(seg.frames - 1);
            if count < MAX_EVENTS_PER_SEGMENT {
                self.event_buf[count] = ScheduledEvent {
                    sample_offset: off_offset,
                    priority: EventPriority::NoteOff,
                    kind: ScheduledEventKind::NoteOff { unit_idx, pitch },
                };
                count += 1;
            }
        } else {
            self.schedule_future_note_off(unit_idx, pitch, off_cont);
        }
        count
    }

    fn schedule_future_note_off(&mut self, unit_idx: u8, pitch: u8, end_cont_tick: f64) {
        if let Some(existing) = self
            .active_note_offs
            .iter_mut()
            .find(|n| n.active && n.unit_idx == unit_idx && n.pitch == pitch)
        {
            existing.end_cont_tick = end_cont_tick;
            return;
        }
        if let Some(free) = self.active_note_offs.iter_mut().find(|n| !n.active) {
            *free = ActiveNoteOff {
                active: true,
                unit_idx,
                pitch,
                end_cont_tick,
            };
            return;
        }
        // Fallback: steal the earliest-ending note-off slot.
        if let Some((idx, _)) = self
            .active_note_offs
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| a.end_cont_tick.total_cmp(&b.end_cont_tick))
        {
            self.active_note_offs[idx] = ActiveNoteOff {
                active: true,
                unit_idx,
                pitch,
                end_cont_tick,
            };
        }
    }

    fn dispatch_scheduled_event(&mut self, kind: ScheduledEventKind) {
        match kind {
            ScheduledEventKind::NoteOff { unit_idx, pitch } => {
                if let Some(unit) = self.units.get_mut(usize::from(unit_idx)) {
                    unit.note_off(pitch);
                }
            }
            ScheduledEventKind::NoteOn {
                unit_idx,
                pitch,
                velocity,
                pan,
                cutoff_mult,
            } => {
                if let Some(unit) = self.units.get_mut(usize::from(unit_idx)) {
                    unit.note_on(pitch, velocity, pan, cutoff_mult);
                }
            }
            ScheduledEventKind::Metronome { downbeat } => {
                self.metronome.trigger(downbeat);
            }
        }
    }

    fn render_all_channels(&mut self, start_frame: usize, end_frame: usize) {
        let len = end_frame.saturating_sub(start_frame);
        if len == 0 {
            return;
        }
        let sr = self.clock.sample_rate as f32;
        let any_solo = self.snapshot.channels.iter().any(|c| c.solo);

        for (ch_slot, ch) in self.snapshot.channels.iter().enumerate().take(MAX_CHANNELS) {
            let Some(u_idx) = self.channel_slot_to_unit[ch_slot] else {
                continue;
            };
            let audible = !ch.muted && (!any_solo || ch.solo);
            let unit = &mut self.units[u_idx];

            // Apply automation overrides or restore snapshot cutoff/resonance.
            let target_cutoff = self.auto_overrides.channel_cutoff[ch_slot]
                .unwrap_or(unit.base_cutoff_hz * unit.cutoff_mult);
            unit.set_cutoff_override(target_cutoff);
            if let Some(res) = self.auto_overrides.channel_res[ch_slot] {
                unit.set_resonance_override(res);
            }

            if unit.active_voices() == 0 {
                continue;
            }

            self.channel_tmp_l[..len].fill(0.0);
            self.channel_tmp_r[..len].fill(0.0);
            unit.process_add(&mut self.channel_tmp_l[..len], &mut self.channel_tmp_r[..len], sr);

            if !audible {
                continue;
            }

            let vol = self.auto_overrides.channel_vol[ch_slot].unwrap_or(ch.volume);
            let pan = self.auto_overrides.channel_pan[ch_slot].unwrap_or(ch.pan);
            let gain = vol_to_linear(vol);
            let (pan_l, pan_r) = stereo_balance_pan(pan);
            let gl = gain * pan_l;
            let gr = gain * pan_r;
            let bus = ch.mixer_bus.min(MAX_BUSES - 1);

            let [bus_l, bus_r] = &mut self.bus_bufs[bus];
            let dst_l = &mut bus_l[start_frame..end_frame];
            let dst_r = &mut bus_r[start_frame..end_frame];
            for i in 0..len {
                dst_l[i] += self.channel_tmp_l[i] * gl;
                dst_r[i] += self.channel_tmp_r[i] * gr;
            }
        }
    }

    fn render_song_audio_clips(&mut self, seg: &SegmentAdvance) {
        let any_track_solo = self.snapshot.tracks.iter().any(|t| t.solo);
        let ticks_per_sec = (f64::from(sanitize_bpm(self.clock.bpm)) / 60.0)
            * f64::from(self.clock.ppq.max(1));
        if ticks_per_sec <= 0.0 {
            return;
        }

        for clip in &self.snapshot.clips {
            if clip.muted || clip.length_ticks == 0 {
                continue;
            }
            let ClipKindSnapshot::Audio {
                clip_id,
                offset_samples,
                gain,
                fade_in_ticks,
                fade_out_ticks,
                reversed,
                inverted,
            } = clip.kind
            else {
                continue;
            };
            let Some(cid) = clip_id else {
                continue;
            };
            let Some(loaded) = self.audio_clips.get(cid).and_then(|o| o.as_ref()) else {
                continue;
            };
            let n = loaded.samples.len();
            if n == 0 {
                continue;
            }
            let mut target_bus = 0;
            if let Some(tr) = self.snapshot.tracks.get(clip.track_index) {
                if tr.muted || (any_track_solo && !tr.solo) {
                    continue;
                }
                target_bus = tr.mixer_bus.min(MAX_BUSES - 1);
            }

            let clip_start = f64::from(clip.start_tick);
            let clip_end = f64::from(clip.start_tick.saturating_add(clip.length_ticks));
            if seg.scan_end <= clip_start || seg.scan_start >= clip_end {
                continue;
            }

            let f_start = if seg.t0 >= clip_start {
                0
            } else {
                (((clip_start - seg.t0) / seg.dt).ceil() as usize).min(seg.frames)
            };
            let f_end = if seg.scan_end <= clip_end {
                seg.frames
            } else {
                (((clip_end - seg.t0) / seg.dt).ceil() as usize).min(seg.frames)
            };
            if f_end <= f_start {
                continue;
            }

            let src_sr = f64::from(loaded.sample_rate);
            let data = &loaded.samples;
            let [dst_l, dst_r] = &mut self.bus_bufs[target_bus];

            let clip_len = f64::from(clip.length_ticks);
            let fade_in = f64::from(fade_in_ticks);
            let fade_out = f64::from(fade_out_ticks);
            let polarity = if inverted { -gain } else { gain };
            // Source samples advanced per output frame; the read position moves incrementally.
            let src_per_tick = src_sr / ticks_per_sec;
            let src_step = seg.dt * src_per_tick;
            let region_last = offset_samples as f64 + clip_len * src_per_tick - 1.0;
            let mut local_ticks = (seg.t0 + f_start as f64 * seg.dt - clip_start).max(0.0);
            let mut src_pos = if reversed {
                region_last - local_ticks * src_per_tick
            } else {
                offset_samples as f64 + local_ticks * src_per_tick
            };
            let dir = if reversed { -src_step } else { src_step };

            for f in f_start..f_end {
                if src_pos < 0.0 {
                    break;
                }
                let idx0 = src_pos as usize;
                if idx0 >= n {
                    if reversed {
                        // Region runs past the file end: silence until the read head is back inside.
                        src_pos += dir;
                        local_ticks += seg.dt;
                        continue;
                    }
                    break;
                }
                let idx1 = (idx0 + 1).min(n - 1);
                let frac = (src_pos - idx0 as f64) as f32;
                let a = data[idx0];
                let b = data[idx1];
                let mut g = polarity;
                if local_ticks < fade_in {
                    g *= (local_ticks / fade_in) as f32;
                }
                let to_end = clip_len - local_ticks;
                if to_end < fade_out {
                    g *= (to_end.max(0.0) / fade_out) as f32;
                }
                dst_l[f] += (a[0] + (b[0] - a[0]) * frac) * g;
                dst_r[f] += (a[1] + (b[1] - a[1]) * frac) * g;
                src_pos += dir;
                local_ticks += seg.dt;
            }
        }
    }

    fn render_preview_sample(&mut self, frames: usize) {
        let Some(ref mut prev) = self.preview else {
            return;
        };
        let n = prev.samples.len();
        if n == 0 {
            if let Some(old) = self.preview.take() {
                self.push_garbage(GarbageItem::Sample(old.samples));
            }
            return;
        }
        let step = f64::from(prev.sample_rate) / f64::from(self.clock.sample_rate.max(1));
        let mut finished = false;
        for f in 0..frames {
            let idx0 = prev.pos.floor() as usize;
            if idx0 >= n {
                finished = true;
                break;
            }
            let idx1 = (idx0 + 1).min(n - 1);
            let frac = (prev.pos - idx0 as f64) as f32;
            let sl = prev.samples[idx0][0] + (prev.samples[idx1][0] - prev.samples[idx0][0]) * frac;
            let sr_s =
                prev.samples[idx0][1] + (prev.samples[idx1][1] - prev.samples[idx0][1]) * frac;
            self.bus_bufs[0][0][f] += sl * 0.85;
            self.bus_bufs[0][1][f] += sr_s * 0.85;
            prev.pos += step;
        }
        if finished || prev.pos >= n as f64 {
            if let Some(old) = self.preview.take() {
                self.push_garbage(GarbageItem::Sample(old.samples));
            }
        }
    }

    fn mix_and_master(&mut self, frames: usize, out_l: &mut [f32], out_r: &mut [f32]) {
        let any_insert_solo = (1..MAX_BUSES).any(|b| self.snapshot.mixer_buses[b].solo);

        // Identify buses targeted by auxiliary sends from other inserts so source buses run first.
        let mut is_send_target = [false; MAX_BUSES];
        for (b, bus) in self
            .snapshot
            .mixer_buses
            .iter()
            .enumerate()
            .take(MAX_BUSES)
            .skip(1)
        {
            for s in bus.sends.iter().take(bus.send_count) {
                let target = s.target_bus;
                if (1..MAX_BUSES).contains(&target) && target != b {
                    is_send_target[target] = true;
                }
            }
        }

        // Pass 1: source insert buses (not targeted by aux sends)
        for (b, &targeted) in is_send_target.iter().enumerate().take(MAX_BUSES).skip(1) {
            if !targeted {
                self.process_insert_bus(b, frames, any_insert_solo);
            }
        }
        // Pass 2: aux / return insert buses (targeted by sends)
        for (b, &targeted) in is_send_target.iter().enumerate().take(MAX_BUSES).skip(1) {
            if targeted {
                self.process_insert_bus(b, frames, any_insert_solo);
            }
        }

        // Pass 3: Master bus (0)
        let _ = self.process_bus_fx_chain(0, frames);
        let master = self.snapshot.mixer_buses[0];
        let master_vol = self.auto_overrides.bus_vol[0]
            .or(self.auto_overrides.master_vol)
            .unwrap_or(master.volume);
        let master_pan = self.auto_overrides.bus_pan[0].unwrap_or(master.pan);
        let gain = if master.muted {
            0.0
        } else {
            vol_to_linear(master_vol)
        };
        let (pan_l, pan_r) = stereo_balance_pan(master_pan);
        let sep = 1.0 + master.stereo_separation.clamp(-1.0, 1.0);

        let mut peak_l = 0.0_f32;
        let mut peak_r = 0.0_f32;
        for i in 0..frames {
            let l_in = sanitize_RT(self.bus_bufs[0][0][i]);
            let r_in = sanitize_RT(self.bus_bufs[0][1][i]);
            let mid = 0.5 * (l_in + r_in);
            let side = 0.5 * (l_in - r_in) * sep;
            let l_fader = (mid + side) * gain * pan_l;
            let r_fader = (mid - side) * gain * pan_r;

            let safe_l = soft_clip_guard(l_fader);
            let safe_r = soft_clip_guard(r_fader);
            out_l[i] = safe_l;
            out_r[i] = safe_r;
            peak_l = peak_l.max(safe_l.abs());
            peak_r = peak_r.max(safe_r.abs());
        }
        self.bus_peaks[0][0] = self.bus_peaks[0][0].max(peak_l);
        self.bus_peaks[0][1] = self.bus_peaks[0][1].max(peak_r);
    }

    fn process_insert_bus(&mut self, b: usize, frames: usize, any_insert_solo: bool) {
        let bus = self.snapshot.mixer_buses[b];
        let audible = !bus.muted && (!any_insert_solo || bus.solo);

        // Save pre-fader copy if any pre-fader send exists (rare fast path skip if none).
        let has_pre_send = (0..bus.send_count).any(|i| bus.sends[i].pre_fader);
        if has_pre_send {
            self.send_tmp_l[..frames].copy_from_slice(&self.bus_bufs[b][0][..frames]);
            self.send_tmp_r[..frames].copy_from_slice(&self.bus_bufs[b][1][..frames]);
        }

        if self.process_bus_fx_chain(b, frames) {
            // Bus is fully idle (silent in, FX tails finished): nothing to mix or send.
            return;
        }

        if has_pre_send && audible {
            for s in bus.sends.iter().take(bus.send_count) {
                if s.pre_fader && s.target_bus < MAX_BUSES && s.target_bus != b && s.amount > 0.0 {
                    let amt = s.amount;
                    let (left_slice, right_slice) = self.bus_bufs[s.target_bus].split_at_mut(1);
                    for i in 0..frames {
                        left_slice[0][i] += self.send_tmp_l[i] * amt;
                        right_slice[0][i] += self.send_tmp_r[i] * amt;
                    }
                }
            }
        }

        let bus_vol = self.auto_overrides.bus_vol[b].unwrap_or(bus.volume);
        let bus_pan = self.auto_overrides.bus_pan[b].unwrap_or(bus.pan);
        let gain = if audible { vol_to_linear(bus_vol) } else { 0.0 };
        let (pan_l, pan_r) = stereo_balance_pan(bus_pan);
        let sep = 1.0 + bus.stereo_separation.clamp(-1.0, 1.0);

        let mut peak_l = 0.0_f32;
        let mut peak_r = 0.0_f32;
        for i in 0..frames {
            let l_in = sanitize_RT(self.bus_bufs[b][0][i]);
            let r_in = sanitize_RT(self.bus_bufs[b][1][i]);
            let mid = 0.5 * (l_in + r_in);
            let side = 0.5 * (l_in - r_in) * sep;
            let out_l = (mid + side) * gain * pan_l;
            let out_r = (mid - side) * gain * pan_r;
            self.send_tmp_l[i] = out_l;
            self.send_tmp_r[i] = out_r;
            peak_l = peak_l.max(out_l.abs());
            peak_r = peak_r.max(out_r.abs());
        }
        self.bus_peaks[b][0] = self.bus_peaks[b][0].max(peak_l);
        self.bus_peaks[b][1] = self.bus_peaks[b][1].max(peak_r);

        if audible {
            // Post-fader sends to other insert buses.
            for s in bus.sends.iter().take(bus.send_count) {
                if !s.pre_fader && s.target_bus < MAX_BUSES && s.target_bus != b && s.amount > 0.0
                {
                    let amt = s.amount;
                    let (left_slice, right_slice) = self.bus_bufs[s.target_bus].split_at_mut(1);
                    for i in 0..frames {
                        left_slice[0][i] += self.send_tmp_l[i] * amt;
                        right_slice[0][i] += self.send_tmp_r[i] * amt;
                    }
                }
            }
            // Sum post-fader insert output into Master (0).
            let (master_l, master_r) = self.bus_bufs[0].split_at_mut(1);
            for i in 0..frames {
                master_l[0][i] += self.send_tmp_l[i];
                master_r[0][i] += self.send_tmp_r[i];
            }
        }
    }

    /// Runs the bus FX chain in place. Returns `true` when the bus was skipped because its
    /// input is silent and every effect tail has already decayed (idle CPU saver).
    fn process_bus_fx_chain(&mut self, b: usize, frames: usize) -> bool {
        let sr = self.clock.sample_rate as f32;
        let (bus_l, bus_r) = self.bus_bufs[b].split_at_mut(1);
        let l_slice = &mut bus_l[0][..frames];
        let r_slice = &mut bus_r[0][..frames];

        let in_silent = is_silent_block(l_slice) && is_silent_block(r_slice);
        let idle_hold_frames = (sr * IDLE_TAIL_HOLD_SECS) as u32;
        if in_silent && self.bus_silent_frames[b] >= idle_hold_frames {
            return true;
        }

        let mut max_gr_db = 0.0_f32;
        for slot_idx in 0..MAX_FX_SLOTS {
            let Some(slot) = self.snapshot.mixer_buses[b].fx_chain[slot_idx] else {
                continue;
            };
            if !slot.enabled {
                continue;
            }
            match slot.effect.kind_tag() {
                FxKindTag::ParametricEq => {
                    self.bus_eqs[b][slot_idx].process_stereo(l_slice, r_slice, sr);
                }
                FxKindTag::CompressorLimiter => {
                    let comp = &mut self.bus_comps[b][slot_idx];
                    comp.process_stereo(l_slice, r_slice, sr);
                    max_gr_db = max_gr_db.max(comp.gain_reduction_db());
                }
                FxKindTag::StereoDelay => {
                    if let Some(p_idx) = self.delay_map[b][slot_idx] {
                        let delay = &mut self.delay_pool[p_idx].delay;
                        if let FxConfigSnap::StereoDelay(cfg) = slot.effect {
                            if let Some(steps) = cfg.tempo_sync_16ths {
                                delay.set_tempo_sync(self.clock.bpm, f32::from(steps));
                            }
                        }
                        delay.process_stereo(l_slice, r_slice, sr);
                    }
                }
                FxKindTag::AlgorithmicReverb => {
                    if let Some(p_idx) = self.reverb_map[b][slot_idx] {
                        self.reverb_pool[p_idx]
                            .reverb
                            .process_stereo(l_slice, r_slice, sr);
                    }
                }
                FxKindTag::SoftSaturator => {
                    self.bus_sats[b][slot_idx].process_stereo(l_slice, r_slice, sr);
                }
                FxKindTag::Utility => {
                    if let FxConfigSnap::Utility(params) = slot.effect {
                        self.bus_utils[b][slot_idx].process(&params, slot.mix, l_slice, r_slice, sr);
                    }
                }
            }
        }
        self.bus_fx_gr_db[b] = self.bus_fx_gr_db[b].max(max_gr_db);

        if in_silent && is_silent_block(l_slice) && is_silent_block(r_slice) {
            self.bus_silent_frames[b] = self.bus_silent_frames[b].saturating_add(frames as u32);
        } else {
            self.bus_silent_frames[b] = 0;
        }
        false
    }
}

#[inline]
fn tick_to_sample_offset(tick: f64, seg: &SegmentAdvance) -> usize {
    if tick <= seg.t0 {
        0
    } else {
        (((tick - seg.t0) / seg.dt).ceil() as usize).min(seg.frames - 1)
    }
}

#[inline]
#[allow(non_snake_case)]
fn sanitize_RT(x: f32) -> f32 {
    if x.is_finite() {
        if x.abs() < 1.0e-24 {
            0.0
        } else {
            x
        }
    } else {
        0.0
    }
}

#[inline]
fn soft_clip_guard(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    let ax = x.abs();
    if ax <= 0.94 {
        x
    } else {
        let excess = ax - 0.94;
        let shaped = 0.94 + 0.06 * (excess / 0.06).tanh();
        x.signum() * shaped.min(1.0)
    }
}

fn apply_comp_config(
    comp: &mut CompressorLimiter,
    cfg: &CompLimSnap,
    mix: f32,
    bypassed: bool,
) {
    comp.threshold_db = cfg.threshold_db;
    comp.ratio = cfg.ratio;
    comp.attack_ms = cfg.attack_ms;
    comp.release_ms = cfg.release_ms;
    comp.ceiling_db = cfg.ceiling_db;
    comp.makeup_db = cfg.makeup_db;
    comp.soft_clip = if cfg.soft_clip { 1.0 } else { 0.0 };
    comp.limiter_enabled = true;
    comp.mix = mix;
    comp.bypassed = bypassed;
}

fn apply_delay_config(
    delay: &mut StereoDelay,
    cfg: &StereoDelaySnap,
    bpm: f32,
    mix: f32,
    bypassed: bool,
) {
    if let Some(steps) = cfg.tempo_sync_16ths {
        delay.set_tempo_sync(bpm, f32::from(steps));
    } else {
        delay.set_delay_ms(cfg.time_ms);
    }
    delay.ping_pong = cfg.ping_pong;
    delay.feedback = cfg.feedback;
    delay.feedback_lp_hz = cfg.lp_cutoff_hz;
    delay.saturation = cfg.saturation;
    delay.mix = mix;
    delay.bypassed = bypassed;
}

fn apply_sat_config(sat: &mut SoftSaturator, cfg: &SoftSatSnap, mix: f32, bypassed: bool) {
    sat.drive = cfg.drive;
    sat.tone = cfg.tone;
    sat.mix = mix;
    sat.bypassed = bypassed;
}

/// UI-facing handle controlling the real-time lock-free audio engine.
pub struct AudioEngineHandle {
    rt_command_tx: HeapProd<RtCommand>,
    meter_rx: HeapCons<MeterSnapshot>,
    garbage_rx: HeapCons<GarbageItem>,
    clip_path_ids: HashMap<String, usize>,
    _offline_cmd_rx: Option<HeapCons<RtCommand>>,
    _offline_meter_tx: Option<HeapProd<MeterSnapshot>>,
    _stream: Option<Stream>,
    device_name: Option<String>,
    live: bool,
    sample_rate: u32,
}

impl AudioEngineHandle {
    /// Probes the system audio API via `cpal`, launches a low-latency stream, and falls back gracefully to offline mode if no audio device is available.
    pub fn start_live(initial_project: &Project) -> (Self, Option<String>) {
        let host = audio_host();
        let Some(device) = host.default_output_device() else {
            return (Self::new_offline(), None);
        };
        let dev_name = device.name().ok();
        let default_cfg = match device.default_output_config() {
            Ok(c) => c,
            Err(err) => {
                let mut offline = Self::new_offline();
                offline.device_name = dev_name.clone();
                return (offline, Some(format!("Offline fallback: {err}")));
            }
        };

        let sample_rate = default_cfg.sample_rate().0.max(8_000);
        let preferred_fmt = pick_preferred_format(&device, &default_cfg);
        let channels = preferred_fmt.channels().max(1);
        let sample_format = preferred_fmt.sample_format();

        let try_open = |buf_size: BufferSize| -> Result<Self, String> {
            let cmd_rb = HeapRb::<RtCommand>::new(CMD_RING_CAPACITY);
            let (rt_command_tx, cmd_rx) = cmd_rb.split();
            let meter_rb = HeapRb::<MeterSnapshot>::new(METER_RING_CAPACITY);
            let (meter_tx, meter_rx) = meter_rb.split();
            let garbage_rb = HeapRb::<GarbageItem>::new(GARBAGE_RING_CAPACITY);
            let (garbage_tx, garbage_rx) = garbage_rb.split();

            let mut clip_path_ids = HashMap::new();
            let init_snap = AudioProjectSnapshot::from_project(initial_project, &mut clip_path_ids);
            let core = AudioEngineCore::new(
                sample_rate,
                init_snap,
                RT_DELAY_POOL_CAP,
                RT_REVERB_POOL_CAP,
                Some(cmd_rx),
                Some(meter_tx),
                Some(garbage_tx),
            );

            let cfg = StreamConfig {
                channels,
                sample_rate: cpal::SampleRate(sample_rate),
                buffer_size: buf_size,
            };
            let stream = build_cpal_stream(&device, &cfg, sample_format, core)?;
            stream
                .play()
                .map_err(|err| format!("stream start failed: {err}"))?;

            Ok(Self {
                rt_command_tx,
                meter_rx,
                garbage_rx,
                clip_path_ids,
                _offline_cmd_rx: None,
                _offline_meter_tx: None,
                _stream: Some(stream),
                device_name: dev_name.clone(),
                live: true,
                sample_rate,
            })
        };

        let handle_res = try_open(BufferSize::Fixed(512)).or_else(|first_err| {
            try_open(BufferSize::Default).map_err(|second_err| format!("{first_err}; {second_err}"))
        });

        match handle_res {
            Ok(handle) => {
                let status = dev_name.or_else(|| Some("WASAPI Output".to_string()));
                (handle, status)
            }
            Err(err) => {
                let mut offline = Self::new_offline();
                offline.device_name = dev_name;
                (offline, Some(format!("Offline fallback ({err})")))
            }
        }
    }

    /// Creates a disconnected/headless handle (useful for tests or machines without an audio device).
    pub fn new_offline() -> Self {
        let cmd_rb = HeapRb::<RtCommand>::new(CMD_RING_CAPACITY);
        let (rt_command_tx, cmd_rx) = cmd_rb.split();
        let meter_rb = HeapRb::<MeterSnapshot>::new(METER_RING_CAPACITY);
        let (meter_tx, meter_rx) = meter_rb.split();
        let garbage_rb = HeapRb::<GarbageItem>::new(GARBAGE_RING_CAPACITY);
        let (_garbage_tx, garbage_rx) = garbage_rb.split();
        Self {
            rt_command_tx,
            meter_rx,
            garbage_rx,
            clip_path_ids: HashMap::new(),
            _offline_cmd_rx: Some(cmd_rx),
            _offline_meter_tx: Some(meter_tx),
            _stream: None,
            device_name: None,
            live: false,
            sample_rate: 48_000,
        }
    }

    pub fn is_live(&self) -> bool {
        self.live
    }

    pub fn device_name(&self) -> Option<&str> {
        self.device_name.as_deref()
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Sends a command to the audio thread, performing any heavy `Project`/path conversion on the UI thread
    /// and draining any returned garbage allocations safely off the real-time thread.
    pub fn send_command(&mut self, cmd: EngineCommand) -> Result<(), EngineCommand> {
        self.drain_garbage();
        if self.rt_command_tx.is_full() {
            return Err(cmd);
        }
        let rt_cmd = match cmd {
            EngineCommand::Play => RtCommand::Play,
            EngineCommand::Pause => RtCommand::Pause,
            EngineCommand::Stop => RtCommand::Stop,
            EngineCommand::SeekTicks(t) => RtCommand::SeekTicks(t),
            EngineCommand::SetBpm(b) => RtCommand::SetBpm(b),
            EngineCommand::SetSwing(s) => RtCommand::SetSwing(s),
            EngineCommand::SetTransportMode(m) => RtCommand::SetTransportMode(m),
            EngineCommand::SetActivePattern(id) => RtCommand::SetActivePattern(id),
            EngineCommand::SetLoop {
                enabled,
                start_tick,
                end_tick,
            } => RtCommand::SetLoop {
                enabled,
                start_tick,
                end_tick,
            },
            EngineCommand::SetMetronome(e) => RtCommand::SetMetronome(e),
            EngineCommand::SyncProject(project) => {
                let snap = AudioProjectSnapshot::from_project(&project, &mut self.clip_path_ids);
                RtCommand::SyncProject(snap)
            }
            EngineCommand::SetSamplerAudio {
                channel_id,
                sample_rate,
                samples,
            } => RtCommand::SetSamplerAudio {
                channel_id,
                sample_rate,
                samples,
            },
            EngineCommand::SetDrumPadAudio {
                channel_id,
                pad_idx,
                sample_rate,
                samples,
            } => RtCommand::SetDrumPadAudio {
                channel_id,
                pad_idx,
                sample_rate,
                samples,
            },
            EngineCommand::SetAudioClip {
                path,
                sample_rate,
                samples,
            } => {
                let clip_id = resolve_or_assign_clip_id(&mut self.clip_path_ids, &path)
                    .unwrap_or(MAX_AUDIO_CLIPS);
                RtCommand::SetAudioClip {
                    clip_id,
                    sample_rate,
                    samples,
                }
            }
            EngineCommand::TriggerNote {
                channel_id,
                pitch,
                velocity,
                pan,
            } => RtCommand::TriggerNote {
                channel_id,
                pitch,
                velocity,
                pan,
            },
            EngineCommand::ReleaseNote { channel_id, pitch } => {
                RtCommand::ReleaseNote { channel_id, pitch }
            }
            EngineCommand::TriggerDrumPad {
                channel_id,
                pad_idx,
                velocity,
            } => RtCommand::TriggerDrumPad {
                channel_id,
                pad_idx,
                velocity,
            },
            EngineCommand::PreviewSample {
                sample_rate,
                samples,
            } => RtCommand::PreviewSample {
                sample_rate,
                samples,
            },
            EngineCommand::StopAllNotes => RtCommand::StopAllNotes,
        };

        let _ = self.rt_command_tx.try_push(rt_cmd);
        Ok(())
    }

    /// Returns the most recent metering snapshot and drains any garbage returned by the RT thread.
    pub fn latest_meter(&mut self) -> Option<MeterSnapshot> {
        self.drain_garbage();
        let mut latest = None;
        while let Some(snap) = self.meter_rx.try_pop() {
            latest = Some(snap);
        }
        latest
    }

    fn drain_garbage(&mut self) {
        while let Some(item) = self.garbage_rx.try_pop() {
            match item {
                GarbageItem::Snapshot(s) => drop(s),
                GarbageItem::Sample(s) => drop(s),
            }
        }
    }
}

impl Drop for AudioEngineHandle {
    fn drop(&mut self) {
        // Drop stream first so RT callback stops before ring consumers/producers drop.
        drop(self._stream.take());
        self.drain_garbage();
    }
}

/// The system audio API: WASAPI on Windows, Core Audio on macOS, ALSA (PipeWire and
/// PulseAudio through their ALSA plugins) on Linux.
fn audio_host() -> cpal::Host {
    #[cfg(windows)]
    {
        cpal::host_from_id(cpal::HostId::Wasapi).unwrap_or_else(|_| cpal::default_host())
    }
    #[cfg(not(windows))]
    {
        cpal::default_host()
    }
}

/// Probes the default output device via `cpal` without failing if no device is present.
pub fn probe_default_output_device() -> Option<String> {
    let host = audio_host();
    host.default_output_device().and_then(|d| d.name().ok())
}

fn pick_preferred_format(
    device: &cpal::Device,
    default_cfg: &cpal::SupportedStreamConfig,
) -> cpal::SupportedStreamConfig {
    let target_sr = default_cfg.sample_rate();
    if let Ok(ranges) = device.supported_output_configs() {
        for range in ranges {
            if range.sample_format() == SampleFormat::F32
                && range.channels() == 2
                && range.min_sample_rate() <= target_sr
                && range.max_sample_rate() >= target_sr
            {
                return range.with_sample_rate(target_sr);
            }
        }
    }
    default_cfg.clone()
}

fn build_cpal_stream(
    device: &cpal::Device,
    cfg: &StreamConfig,
    sample_format: SampleFormat,
    core: Box<AudioEngineCore>,
) -> Result<Stream, String> {
    match sample_format {
        SampleFormat::F32 => build_stream_typed::<f32>(device, cfg, core),
        SampleFormat::I16 => build_stream_typed::<i16>(device, cfg, core),
        SampleFormat::U16 => build_stream_typed::<u16>(device, cfg, core),
        other => Err(format!("Unsupported sample format: {other:?}")),
    }
}

fn build_stream_typed<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    mut core: Box<AudioEngineCore>,
) -> Result<Stream, String>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    let ch_count = usize::from(config.channels.max(1));
    let mut tmp_l = vec![0.0_f32; SCRATCH_FRAMES];
    let mut tmp_r = vec![0.0_f32; SCRATCH_FRAMES];

    device
        .build_output_stream(
            config,
            move |data: &mut [T], _| {
                let total_frames = data.len() / ch_count;
                let mut offset = 0;
                while offset < total_frames {
                    let chunk = (total_frames - offset).min(SCRATCH_FRAMES);
                    core.process_block(&mut tmp_l[..chunk], &mut tmp_r[..chunk]);
                    for i in 0..chunk {
                        let base = (offset + i) * ch_count;
                        let l = tmp_l[i].clamp(-1.0, 1.0);
                        let r = tmp_r[i].clamp(-1.0, 1.0);
                        if ch_count == 1 {
                            data[base] = T::from_sample(0.5 * (l + r));
                        } else {
                            data[base] = T::from_sample(l);
                            data[base + 1] = T::from_sample(r);
                            for c in 2..ch_count {
                                data[base + c] = T::from_sample(0.0);
                            }
                        }
                    }
                    offset += chunk;
                }
            },
            |_err| {},
            None,
        )
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use daw_core::{
        Channel, ColorRgba, CompressorLimiterConfig, FxConfig, FxSlot, InstrumentConfig, ThreeXOscConfig,
    };

    #[test]
    fn rt_garbage_return_keeps_arc_and_snapshot_drops_off_rt_thread() {
        let mut project = Project::new_empty();
        project.channels.push(Channel {
            id: 1,
            name: "Sampler".to_string(),
            color: ColorRgba::from_rgb(0x38, 0xbd, 0xf8),
            mixer_bus: 1,
            volume: 0.8,
            pan: 0.0,
            muted: false,
            solo: false,
            instrument: InstrumentConfig::ThreeXOsc(ThreeXOscConfig::default()),
        });

        let (mut cmd_tx, cmd_rx) = HeapRb::<RtCommand>::new(32).split();
        let (_meter_tx, _meter_rx) = HeapRb::<MeterSnapshot>::new(16).split();
        let (garbage_tx, mut garbage_rx) = HeapRb::<GarbageItem>::new(32).split();

        let mut clip_map = HashMap::new();
        let init_snap = AudioProjectSnapshot::from_project(&project, &mut clip_map);
        let mut core = AudioEngineCore::new(
            48_000,
            init_snap,
            4,
            4,
            Some(cmd_rx),
            None,
            Some(garbage_tx),
        );

        let sample_a: Arc<[[f32; 2]]> = Arc::from(vec![[0.25, -0.25]; 128].into_boxed_slice());
        let sample_a_weak = Arc::downgrade(&sample_a);
        let sample_b: Arc<[[f32; 2]]> = Arc::from(vec![[0.5, -0.5]; 128].into_boxed_slice());

        // Send initial sample A and AudioClip A.
        assert!(cmd_tx
            .try_push(RtCommand::SetSamplerAudio {
                channel_id: 1,
                sample_rate: 48_000,
                samples: Arc::clone(&sample_a),
            })
            .is_ok());
        assert!(cmd_tx
            .try_push(RtCommand::SetDrumPadAudio {
                channel_id: 1,
                pad_idx: 0,
                sample_rate: 48_000,
                samples: Arc::clone(&sample_a),
            })
            .is_ok());
        assert!(cmd_tx
            .try_push(RtCommand::SetAudioClip {
                clip_id: 0,
                sample_rate: 48_000,
                samples: Arc::clone(&sample_a),
            })
            .is_ok());

        // Drop UI local strong handle; only RT references remain inside core.
        drop(sample_a);
        let mut tmp_l = vec![0.0_f32; 64];
        let mut tmp_r = vec![0.0_f32; 64];
        core.process_block(&mut tmp_l, &mut tmp_r);
        assert!(sample_a_weak.upgrade().is_some());

        // Now replace all three and the project snapshot via RT commands.
        assert!(cmd_tx
            .try_push(RtCommand::SetSamplerAudio {
                channel_id: 1,
                sample_rate: 48_000,
                samples: Arc::clone(&sample_b),
            })
            .is_ok());
        assert!(cmd_tx
            .try_push(RtCommand::SetDrumPadAudio {
                channel_id: 1,
                pad_idx: 0,
                sample_rate: 48_000,
                samples: Arc::clone(&sample_b),
            })
            .is_ok());
        assert!(cmd_tx
            .try_push(RtCommand::SetAudioClip {
                clip_id: 0,
                sample_rate: 48_000,
                samples: sample_b,
            })
            .is_ok());
        let next_snap = AudioProjectSnapshot::from_project(&project, &mut clip_map);
        assert!(cmd_tx.try_push(RtCommand::SyncProject(next_snap)).is_ok());

        core.process_block(&mut tmp_l, &mut tmp_r);

        // Key RT guarantee: sample_a was NOT dropped inside RT `process_block`; it sits safely in garbage_rx.
        assert!(
            sample_a_weak.upgrade().is_some(),
            "old sample Arc must remain alive in garbage ring until drained off RT thread"
        );

        let mut popped = 0usize;
        while let Some(item) = garbage_rx.try_pop() {
            popped += 1;
            match item {
                GarbageItem::Snapshot(s) => drop(s),
                GarbageItem::Sample(s) => drop(s),
            }
        }
        assert_eq!(popped, 4, "3 sample Arcs + 1 snapshot returned via garbage ring");
        assert!(
            sample_a_weak.upgrade().is_none(),
            "sample_a must deallocate cleanly once drained off RT thread"
        );
    }

    #[test]
    fn metronome_clicks_only_when_enabled() {
        let project = Project::new_empty();
        let mut clip_map = HashMap::new();
        let snap = AudioProjectSnapshot::from_project(&project, &mut clip_map);
        let mut core = AudioEngineCore::new(48_000, snap, 2, 2, None, None, None);

        let mut out_l = vec![0.0_f32; 24_000];
        let mut out_r = vec![0.0_f32; 24_000];

        core.handle_command(RtCommand::SetMetronome(false));
        core.handle_command(RtCommand::Play);
        core.process_block(&mut out_l, &mut out_r);
        let dry_peak = out_l.iter().fold(0.0_f32, |m, &x| m.max(x.abs()));
        assert!(dry_peak < 1e-6, "disabled metronome must produce silence");

        core.handle_command(RtCommand::Stop);
        core.handle_command(RtCommand::SetMetronome(true));
        core.handle_command(RtCommand::Play);
        core.process_block(&mut out_l, &mut out_r);
        let click_peak = out_l.iter().fold(0.0_f32, |m, &x| m.max(x.abs()));
        assert!(click_peak > 0.05, "enabled metronome must produce audible clicks");
    }

    #[test]
    fn meter_snapshot_tracks_peaks_voices_and_compressor_gr() {
        let mut project = Project::new_empty();
        project.channels.push(Channel {
            id: 1,
            name: "Lead".to_string(),
            color: ColorRgba::from_rgb(0xef, 0x44, 0x44),
            mixer_bus: 1,
            volume: 1.0,
            pan: 0.0,
            muted: false,
            solo: false,
            instrument: InstrumentConfig::ThreeXOsc(ThreeXOscConfig::default()),
        });
        project.mixer_buses[1].fx_chain.push(FxSlot::new(
            1,
            FxConfig::CompressorLimiter(CompressorLimiterConfig {
                threshold_db: -36.0,
                ratio: 8.0,
                attack_ms: 0.5,
                release_ms: 60.0,
                ceiling_db: -0.5,
                makeup_db: 0.0,
                soft_clip: false,
            }),
        ));

        let (_cmd_tx, cmd_rx) = HeapRb::<RtCommand>::new(16).split();
        let (meter_tx, mut meter_rx) = HeapRb::<MeterSnapshot>::new(16).split();
        let (garbage_tx, _garbage_rx) = HeapRb::<GarbageItem>::new(16).split();
        let mut clip_map = HashMap::new();
        let snap = AudioProjectSnapshot::from_project(&project, &mut clip_map);
        let mut core = AudioEngineCore::new(
            48_000,
            snap,
            2,
            2,
            Some(cmd_rx),
            Some(meter_tx),
            Some(garbage_tx),
        );

        core.handle_command(RtCommand::TriggerNote {
            channel_id: 1,
            pitch: 60,
            velocity: 127,
            pan: 0.0,
        });

        let mut out_l = vec![0.0_f32; 1024];
        let mut out_r = vec![0.0_f32; 1024];
        core.process_block(&mut out_l, &mut out_r);
        core.process_block(&mut out_l, &mut out_r);

        let mut last = None;
        while let Some(m) = meter_rx.try_pop() {
            last = Some(m);
        }
        let meter = last.expect("meter snapshot emitted");
        assert!(meter.active_voices >= 1);
        assert!(meter.bus_peaks[1][0] > 0.01);
        assert!(meter.master_peak_l > 0.01);
        assert!(meter.bus_fx_gr_db[1] > 0.01 || meter.bus_fx_gr_db[1] < -0.01);
        assert_eq!(meter.sample_rate, 48_000);
    }

    #[test]
    fn start_live_handles_device_or_offline_gracefully() {
        let project = Project::new_empty();
        let (mut handle, _status) = AudioEngineHandle::start_live(&project);
        assert!(handle.sample_rate() >= 8_000);
        assert!(handle.send_command(EngineCommand::SetBpm(128.0)).is_ok());
        assert!(handle.send_command(EngineCommand::StopAllNotes).is_ok());
        let _ = handle.latest_meter();
    }
}

/// How long a bus must stay silent (input and output) before its FX chain is put to sleep.
/// Longer than any delay time / audible reverb tail so no echo is ever cut off.
const IDLE_TAIL_HOLD_SECS: f32 = 2.5;

#[inline]
fn is_silent_block(buf: &[f32]) -> bool {
    buf.iter().all(|s| s.abs() < 1.0e-7)
}

/// Enables the CPU's flush-to-zero + denormals-are-zero modes while alive and restores the
/// previous floating-point control state on drop (so the UI thread is unaffected when the
/// offline renderer runs on it).
struct DenormalGuard {
    #[cfg(target_arch = "x86_64")]
    saved_mxcsr: u32,
}

impl DenormalGuard {
    #[inline]
    fn new() -> Self {
        #[cfg(target_arch = "x86_64")]
        {
            const FTZ_DAZ: u32 = 0x8040;
            let mut saved: u32 = 0;
            let enabled: u32;
            // SAFETY: stmxcsr/ldmxcsr only read/write the SSE control register through a
            // valid 4-byte stack slot; SSE is always present on x86_64.
            unsafe {
                std::arch::asm!("stmxcsr [{}]", in(reg) &mut saved, options(nostack, preserves_flags));
                enabled = saved | FTZ_DAZ;
                std::arch::asm!("ldmxcsr [{}]", in(reg) &enabled, options(nostack, readonly, preserves_flags));
            }
            Self { saved_mxcsr: saved }
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            Self {}
        }
    }
}

impl Drop for DenormalGuard {
    #[inline]
    fn drop(&mut self) {
        #[cfg(target_arch = "x86_64")]
        // SAFETY: restores the control word captured in `new`.
        unsafe {
            std::arch::asm!("ldmxcsr [{}]", in(reg) &self.saved_mxcsr, options(nostack, readonly, preserves_flags));
        }
    }
}
