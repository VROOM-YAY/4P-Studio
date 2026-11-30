//! Core DAW domain model, music theory tools, FL Studio binary/theme import, WAV and MIDI I/O,
//! and unlimited compressed undo history.

pub mod flp;
pub mod midi;
pub mod model;
pub mod presets;
pub mod templates;
pub mod theory;
pub mod undo;
pub mod wav;

pub use flp::{
    import_flp_bytes, import_fsc_bytes, import_fst_bytes, parse_flp_events, parse_flstheme_ini,
    FlStudioTheme, FlpDocument, FlpError, FlpEvent, FlpHeader, FlpValue, FstPresetInfo,
};
pub use midi::{export_midi, import_midi_notes, MidiError, MidiExportScope};
pub use model::{
    db_to_linear, eval_automation, linear_to_db, vol_to_db, vol_to_linear, AlgorithmicReverbConfig,
    AutomationPoint, AutomationTarget, BassBoosterConfig, BitcrusherConfig, BusSend, Channel,
    ClipKind, ColorRgba, CompressorLimiterConfig, DahdsrConfig, DrumKitConfig, DrumPadConfig,
    DrumVoiceKind, EditTool, EqBandConfig, EqBandType, FilterType, FlangerConfig, FmSynthConfig,
    FxConfig, FxSlot, InstrumentConfig, Marker, MixerBus, Note, OscConfig, ParametricEqConfig,
    Pattern, PlaylistClip, Project, SamplerConfig, SnapMode, SoftSaturatorConfig, Step,
    StereoDelayConfig, StereoEnhancerConfig, ThreeXOscConfig, Track, TransportMode, Waveform,
    CHANNEL_PALETTE, DEFAULT_CHANNEL_VOLUME, DEFAULT_PPQ, MAX_CLIP_GAIN, MAX_INSERT_BUSES,
};
pub use presets::{factory_presets, FactoryPreset, PresetCategory, PresetPayload};
pub use templates::{drum_note, ProjectTemplate};
pub use theory::{
    arpeggiate_notes, fl_note_name, generate_euclidean_steps, humanize_notes, midi_note_name,
    quantize_notes, scale_pitches, snap_pitch_to_scale, stamp_chord, ArpMode, ChordKind,
    ScaleKind,
};
pub use undo::{UndoError, UndoStack};
pub use wav::{
    read_wav_stereo, read_wav_stereo_from_reader, write_interleaved_wav, WavBuffer, WavExportConfig,
};
