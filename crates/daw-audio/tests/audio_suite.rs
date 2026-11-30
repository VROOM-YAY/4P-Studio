//! Integration test suite for sequencer swing, Piano Roll notes, Song clips/automation, mixer FX/sends, and WAV export.

use daw_audio::{render_project_to_buffers, render_project_to_wav};
use daw_core::{
    read_wav_stereo, AlgorithmicReverbConfig, AutomationPoint, AutomationTarget, BusSend, Channel,
    ClipKind, ColorRgba, CompressorLimiterConfig, DahdsrConfig, DrumKitConfig, FmSynthConfig,
    FxConfig, FxSlot, InstrumentConfig, Note, ParametricEqConfig, Pattern, PlaylistClip, Project,
    SamplerConfig, SoftSaturatorConfig, Step, StereoDelayConfig, ThreeXOscConfig, Track,
    TransportMode, Waveform, WavExportConfig,
};
use std::collections::HashMap;
use std::sync::Arc;

fn rms(frames: &[[f32; 2]]) -> f32 {
    if frames.is_empty() {
        return 0.0;
    }
    let sum: f64 = frames
        .iter()
        .map(|&[l, r]| f64::from(l) * f64::from(l) + f64::from(r) * f64::from(r))
        .sum();
    ((sum / (frames.len() as f64 * 2.0)).sqrt()) as f32
}

fn channel_rms(frames: &[[f32; 2]]) -> (f32, f32) {
    if frames.is_empty() {
        return (0.0, 0.0);
    }
    let mut sl = 0.0_f64;
    let mut sr = 0.0_f64;
    for [l, r] in frames {
        sl += f64::from(*l) * f64::from(*l);
        sr += f64::from(*r) * f64::from(*r);
    }
    let n = frames.len() as f64;
    ((sl / n).sqrt() as f32, (sr / n).sqrt() as f32)
}

fn zero_crossing_rate(frames: &[[f32; 2]]) -> f32 {
    if frames.len() < 2 {
        return 0.0;
    }
    let mut zc = 0usize;
    let mut prev = 0.5 * (frames[0][0] + frames[0][1]);
    for &[l, r] in &frames[1..] {
        let cur = 0.5 * (l + r);
        if (prev < 0.0 && cur >= 0.0) || (prev >= 0.0 && cur < 0.0) {
            zc += 1;
        }
        prev = cur;
    }
    zc as f32 / frames.len() as f32
}

fn assert_all_finite_bounded(frames: &[[f32; 2]]) {
    for (idx, &[l, r]) in frames.iter().enumerate() {
        assert!(
            l.is_finite() && r.is_finite(),
            "non-finite sample at frame {idx}: [{l}, {r}]"
        );
        assert!(
            (-1.0..=1.0).contains(&l) && (-1.0..=1.0).contains(&r),
            "out-of-bounds sample at frame {idx}: [{l}, {r}]"
        );
    }
}

fn make_sine_sample(sample_rate: u32, freq_hz: f32, seconds: f32, amp: f32) -> Arc<[[f32; 2]]> {
    let n = (sample_rate as f32 * seconds).round().max(1.0) as usize;
    let mut v = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f32 / sample_rate as f32;
        let s = (std::f32::consts::TAU * freq_hz * t).sin() * amp;
        v.push([s, s]);
    }
    Arc::from(v.into_boxed_slice())
}

fn blank_project() -> Project {
    let mut p = Project::new_empty();
    p.channels.clear();
    p.patterns.clear();
    p.tracks.clear();
    p.clips.clear();
    p
}

#[test]
fn pattern_mode_step_sequencer_swing_velocity_pan_pitch() {
    let sample_rate = 48_000;
    let build_step_project = |swing: f32, step1_vel: u8, step1_pan: u8, step1_pitch: i8| {
        let mut project = blank_project();
        project.bpm = 120.0;
        project.ppq = 96;
        project.swing = swing;
        project.transport_mode = TransportMode::Pattern;

        let mut osc = ThreeXOscConfig::default();
        osc.oscs[0].waveform = Waveform::Sine;
        osc.osc2_mix = 0.0;
        osc.osc3_mix = 0.0;
        osc.cutoff_hz = 16_000.0;
        osc.dahdsr = DahdsrConfig {
            delay_s: 0.0,
            attack_s: 0.001,
            hold_s: 0.0,
            decay_s: 0.04,
            sustain: 0.0,
            release_s: 0.01,
        };

        project.channels.push(Channel {
            id: 1,
            name: "Pluck".to_string(),
            color: ColorRgba::from_rgb(0xff, 0x77, 0x33),
            mixer_bus: 1,
            volume: 0.85,
            pan: 0.0,
            muted: false,
            solo: false,
            instrument: InstrumentConfig::ThreeXOsc(osc),
        });

        let mut pat = Pattern::new(1, "Pat 1", ColorRgba::from_rgb(0x44, 0x88, 0xff), 4);
        pat.ensure_channel_rows(1);
        let row = pat.steps_for_channel_mut(1).unwrap();
        row[0] = Step {
            active: true,
            velocity: 100,
            pan: 64,
            pitch_offset: 0,
            filter_cutoff_offset: 0,
        };
        row[1] = Step {
            active: true,
            velocity: step1_vel,
            pan: step1_pan,
            pitch_offset: step1_pitch,
            filter_cutoff_offset: 0,
        };
        project.patterns.push(pat);
        project
    };

    // At 120 BPM, 96 PPQ, 48kHz: step 1 straight = 24 ticks = 6000 samples.
    // With swing = 0.6, step 1 = (1 + 0.3) * 24 = 31.2 ticks = 7800 samples.
    let straight_buf = render_project_to_buffers(&build_step_project(0.0, 110, 64, 0), sample_rate, &HashMap::new());
    let swung_buf = render_project_to_buffers(&build_step_project(0.6, 110, 64, 0), sample_rate, &HashMap::new());
    assert_all_finite_bounded(&straight_buf);
    assert_all_finite_bounded(&swung_buf);

    let first_above_after = |buf: &[[f32; 2]], start: usize, end: usize| -> Option<usize> {
        (start..end.min(buf.len())).find(|&i| buf[i][0].abs().max(buf[i][1].abs()) > 0.02)
    };
    let straight_onset = first_above_after(&straight_buf, 5_500, 9_500).expect("straight step 1 onset");
    let swung_onset = first_above_after(&swung_buf, 5_500, 9_500).expect("swung step 1 onset");

    assert!(
        (straight_onset as isize - 6_000).abs() <= 150,
        "expected straight step 1 onset ~6000, got {straight_onset}"
    );
    assert!(
        (swung_onset as isize - 7_800).abs() <= 150,
        "expected swung step 1 onset ~7800, got {swung_onset}"
    );
    assert!(swung_onset > straight_onset + 1_500);

    // Check per-step velocity, pan, and pitch_offset.
    let quiet_left = render_project_to_buffers(&build_step_project(0.0, 28, 0, 0), sample_rate, &HashMap::new());
    let loud_right_oct = render_project_to_buffers(&build_step_project(0.0, 127, 127, 12), sample_rate, &HashMap::new());
    let win = 6_050..9_000;
    let (ql_l, ql_r) = channel_rms(&quiet_left[win.clone()]);
    let (lr_l, lr_r) = channel_rms(&loud_right_oct[win.clone()]);
    assert!(ql_l > ql_r * 3.0, "step pan=0 must pan strongly left");
    assert!(lr_r > lr_l * 3.0, "step pan=127 must pan strongly right");
    assert!(
        rms(&loud_right_oct[win.clone()]) > rms(&quiet_left[win.clone()]) * 2.5,
        "higher step velocity must produce larger signal"
    );
    assert!(
        zero_crossing_rate(&loud_right_oct[win.clone()]) > zero_crossing_rate(&quiet_left[win]) * 1.4,
        "pitch_offset +12 must raise step frequency significantly"
    );
}

#[test]
fn pattern_mode_piano_roll_notes_drumkit_choke_and_synth_release() {
    let sample_rate = 48_000;

    // 1) DrumKit Open Hat (note 46, choke_group 1) choked cleanly by Closed Hat (note 42, choke_group 1)
    let make_hat_project = |include_choke: bool| {
        let mut project = blank_project();
        project.bpm = 120.0;
        project.ppq = 96;
        project.transport_mode = TransportMode::Pattern;
        project.channels.push(Channel {
            id: 1,
            name: "Kit".to_string(),
            color: ColorRgba::from_rgb(0xff, 0xaa, 0x22),
            mixer_bus: 1,
            volume: 1.0,
            pan: 0.0,
            muted: false,
            solo: false,
            instrument: InstrumentConfig::DrumKit(DrumKitConfig::default()),
        });
        let mut pat = Pattern::new(1, "Hats", ColorRgba::from_rgb(0x44, 0xdd, 0x88), 16);
        pat.ensure_channel_rows(1);
        let notes = pat.notes_for_channel_mut(1).unwrap();
        notes.push(Note::with_velocity(0, 96, 46, 120)); // Open hat at tick 0
        if include_choke {
            notes.push(Note::with_velocity(24, 12, 42, 110)); // Closed hat at tick 24 (125ms = 6000 samples)
        }
        project.patterns.push(pat);
        project
    };

    let open_only = render_project_to_buffers(&make_hat_project(false), sample_rate, &HashMap::new());
    let choked = render_project_to_buffers(&make_hat_project(true), sample_rate, &HashMap::new());
    // Well after Closed Hat's short decay (e.g. 22000..36000 = 458ms..750ms), choked open hat should be much quieter.
    assert!(
        rms(&choked[22_000..36_000]) < rms(&open_only[22_000..36_000]) * 0.45,
        "closed hat on same choke group must silence open hat"
    );

    // 2) FM Synth note start_tick & duration_ticks release check
    let mut fm_project = blank_project();
    fm_project.bpm = 120.0;
    fm_project.ppq = 96;
    fm_project.transport_mode = TransportMode::Pattern;
    let fm = FmSynthConfig {
        dahdsr: DahdsrConfig {
            delay_s: 0.0,
            attack_s: 0.002,
            hold_s: 0.0,
            decay_s: 0.02,
            sustain: 0.85,
            release_s: 0.03,
        },
        ..FmSynthConfig::default()
    };
    fm_project.channels.push(Channel {
        id: 1,
        name: "FM".to_string(),
        color: ColorRgba::from_rgb(0x22, 0xcc, 0xff),
        mixer_bus: 2,
        volume: 0.9,
        pan: 0.0,
        muted: false,
        solo: false,
        instrument: InstrumentConfig::FmSynth(fm),
    });
    let mut pat = Pattern::new(1, "Note", ColorRgba::from_rgb(0xaa, 0x55, 0xff), 16);
    pat.ensure_channel_rows(1);
    pat.notes_for_channel_mut(1)
        .unwrap()
        .push(Note::with_velocity(96, 48, 60, 120)); // Starts at tick 96 (0.5s = 24000), ends tick 144 (0.75s = 36000)
    fm_project.patterns.push(pat);

    let fm_buf = render_project_to_buffers(&fm_project, sample_rate, &HashMap::new());
    assert_all_finite_bounded(&fm_buf);
    assert!(rms(&fm_buf[..23_500]) < 1e-4, "note must remain silent before start_tick");
    assert!(rms(&fm_buf[24_200..35_500]) > 0.02, "FM note must sustain between start and end tick");
    assert!(
        rms(&fm_buf[42_000..48_000]) < rms(&fm_buf[24_200..35_500]) * 0.05,
        "FM note must release cleanly after duration_ticks"
    );
}

#[test]
fn song_mode_demo_studio_beat_is_non_silent_and_bounded() {
    let project = Project::demo_studio_beat();
    let sample_rate = 48_000;
    let rendered = render_project_to_buffers(&project, sample_rate, &HashMap::new());

    assert!(rendered.len() >= sample_rate as usize * 3, "demo song should render multiple bars");
    assert_all_finite_bounded(&rendered);
    let peak = rendered
        .iter()
        .fold(0.0_f32, |m, [l, r]| m.max(l.abs()).max(r.abs()));
    assert!(peak > 0.08 && peak <= 1.0, "demo peak out of expected range: {peak}");
    assert!(rms(&rendered) > 0.01, "demo song RMS unexpectedly quiet");
}

#[test]
fn song_mode_audio_clip_and_sampler_pitch_rendering() {
    let sample_rate = 48_000;
    let mut loaded_samples = HashMap::new();
    let sine_440 = make_sine_sample(sample_rate, 440.0, 1.0, 0.5);
    loaded_samples.insert("tone.wav".to_string(), (sample_rate, sine_440));

    // Audio clip placed at bar 2 (tick 384)
    let mut song_proj = blank_project();
    song_proj.bpm = 120.0;
    song_proj.ppq = 96;
    song_proj.transport_mode = TransportMode::Song;
    song_proj.tracks.push(Track {
        name: "Audio".to_string(),
        color: ColorRgba::from_rgb(0x44, 0x99, 0xee),
        mixer_bus: 1,
        muted: false,
        solo: false,
        armed: false,
    });
    song_proj.clips.push(PlaylistClip {
        id: 1,
        track_index: 0,
        start_tick: 384, // 2.0 seconds = 96,000 samples
        length_ticks: 96,
        kind: audio_kind("tone.wav", 0.9, |_| {}),
        muted: false,
    });

    let song_buf = render_project_to_buffers(&song_proj, sample_rate, &loaded_samples);
    assert_all_finite_bounded(&song_buf);
    assert!(rms(&song_buf[..90_000]) < 1e-5, "song must be silent before Audio clip starts");
    assert!(rms(&song_buf[96_500..118_000]) > 0.1, "Audio clip must play at start_tick");

    // Sampler channel triggered at pitch 60 vs pitch 72
    let render_sampler_at_pitch = |pitch: u8| {
        let mut p = blank_project();
        p.bpm = 120.0;
        p.ppq = 96;
        p.transport_mode = TransportMode::Pattern;
        p.channels.push(Channel {
            id: 1,
            name: "Samp".to_string(),
            color: ColorRgba::from_rgb(0xee, 0x66, 0x99),
            mixer_bus: 1,
            volume: 1.0,
            pan: 0.0,
            muted: false,
            solo: false,
            instrument: InstrumentConfig::Sampler(SamplerConfig {
                sample_path: Some("tone.wav".to_string()),
                root_note: 60,
                trim_start: 0.0,
                trim_end: 1.0,
                loop_enabled: false,
                gain: 1.0,
                cutoff_hz: 18_000.0,
                resonance: 0.1,
                dahdsr: DahdsrConfig {
                    attack_s: 0.001,
                    release_s: 0.02,
                    ..DahdsrConfig::default()
                },
            }),
        });
        let mut pat = Pattern::new(1, "Samp", ColorRgba::from_rgb(0x44, 0x88, 0xff), 16);
        pat.ensure_channel_rows(1);
        pat.notes_for_channel_mut(1)
            .unwrap()
            .push(Note::with_velocity(0, 96, pitch, 120));
        p.patterns.push(pat);
        render_project_to_buffers(&p, sample_rate, &loaded_samples)
    };

    let base_buf = render_sampler_at_pitch(60);
    let oct_buf = render_sampler_at_pitch(72);
    assert_all_finite_bounded(&base_buf);
    assert_all_finite_bounded(&oct_buf);
    let zc_base = zero_crossing_rate(&base_buf[2_000..22_000]);
    let zc_oct = zero_crossing_rate(&oct_buf[2_000..22_000]);
    assert!(zc_oct > zc_base * 1.7, "octave-up sampler note must double pitch");
}

#[test]
fn mixer_sends_fx_chains_bypass_mute_solo_and_stereo_separation() {
    let sample_rate = 48_000;
    let build_mixer_project = |enable_fx: bool, send_amt: f32, mute_b1: bool, solo_b2: bool, sep_b1: f32| {
        let mut project = blank_project();
        project.bpm = 120.0;
        project.ppq = 96;
        project.transport_mode = TransportMode::Pattern;

        let mut osc = ThreeXOscConfig::default();
        osc.oscs[0].waveform = Waveform::Saw;
        osc.cutoff_hz = 12_000.0;
        osc.dahdsr = DahdsrConfig {
            delay_s: 0.0,
            attack_s: 0.002,
            hold_s: 0.0,
            decay_s: 0.05,
            sustain: 0.7,
            release_s: 0.02,
        };
        project.channels.push(Channel {
            id: 1,
            name: "Lead".to_string(),
            color: ColorRgba::from_rgb(0x44, 0xaa, 0xff),
            mixer_bus: 1,
            volume: 0.85,
            pan: -0.75, // Strongly panned left so stereo_separation=-1.0 proves mono collapse
            muted: false,
            solo: false,
            instrument: InstrumentConfig::ThreeXOsc(osc),
        });
        // Add second quiet synth routed to Bus 2 to test soloing Bus 2
        project.channels.push(Channel {
            id: 2,
            name: "Aux".to_string(),
            color: ColorRgba::from_rgb(0xaa, 0xaa, 0x44),
            mixer_bus: 2,
            volume: 0.85,
            pan: 0.5,
            muted: false,
            solo: false,
            instrument: InstrumentConfig::ThreeXOsc(ThreeXOscConfig::default()),
        });

        // Bus 1 FX chain: EQ + Saturator + Compressor + post-fader send to Bus 3 (Delay+Reverb Return)
        let mut eq_cfg = ParametricEqConfig::default();
        eq_cfg.bands[2].gain_db = -12.0;
        let mut eq_slot = FxSlot::new(1, FxConfig::ParametricEq(eq_cfg));
        eq_slot.enabled = enable_fx;
        let mut sat_slot = FxSlot::new(2, FxConfig::SoftSaturator(SoftSaturatorConfig { drive: 3.5, tone: 0.0 }));
        sat_slot.enabled = enable_fx;
        let mut comp_slot = FxSlot::new(3, FxConfig::CompressorLimiter(CompressorLimiterConfig::default()));
        comp_slot.enabled = enable_fx;

        project.mixer_buses[1].fx_chain = vec![eq_slot, sat_slot, comp_slot];
        project.mixer_buses[1].muted = mute_b1;
        project.mixer_buses[1].stereo_separation = sep_b1;
        if send_amt > 0.0 {
            project.mixer_buses[1].sends.push(BusSend {
                target_bus: 3,
                amount: send_amt,
                pre_fader: false,
            });
        }
        project.mixer_buses[2].solo = solo_b2;

        // Bus 3 return has StereoDelay + AlgorithmicReverb
        project.mixer_buses[3].fx_chain = vec![
            FxSlot::new(
                10,
                FxConfig::StereoDelay(StereoDelayConfig {
                    time_ms: 140.0,
                    tempo_sync_16ths: None,
                    ping_pong: true,
                    feedback: 0.45,
                    lp_cutoff_hz: 6_000.0,
                    saturation: 0.1,
                }),
            ),
            FxSlot::new(11, FxConfig::AlgorithmicReverb(AlgorithmicReverbConfig::default())),
        ];

        let mut pat = Pattern::new(1, "Mix", ColorRgba::from_rgb(0xff, 0x44, 0xaa), 16);
        pat.ensure_channel_rows(1);
        pat.ensure_channel_rows(2);
        pat.notes_for_channel_mut(1)
            .unwrap()
            .push(Note::with_velocity(0, 48, 60, 110)); // 0.0..0.25s note on Bus 1
        pat.notes_for_channel_mut(2)
            .unwrap()
            .push(Note::with_velocity(96, 48, 67, 110)); // 0.5..0.75s note on Bus 2
        project.patterns.push(pat);
        project
    };

    // 1) Dry vs Wet Aux Send tail check
    let dry_no_send = render_project_to_buffers(&build_mixer_project(false, 0.0, false, false, 0.0), sample_rate, &HashMap::new());
    let wet_with_send = render_project_to_buffers(&build_mixer_project(true, 0.85, false, false, 0.0), sample_rate, &HashMap::new());
    assert_all_finite_bounded(&dry_no_send);
    assert_all_finite_bounded(&wet_with_send);
    // Between 0.30s..0.48s (14_400..23_000), Ch1 has stopped and Ch2 hasn't started: delay/reverb send produces clear tail!
    assert!(rms(&dry_no_send[15_000..23_000]) < 1e-4);
    assert!(
        rms(&wet_with_send[15_000..23_000]) > 0.005,
        "aux send to Reverb/Delay bus must create audible FX tail"
    );

    // 2) Stereo separation = -1.0 collapses panned signal to mono (L == R)
    let mono_bus1 = render_project_to_buffers(&build_mixer_project(false, 0.0, false, false, -1.0), sample_rate, &HashMap::new());
    let max_lr_diff = mono_bus1[..12_000]
        .iter()
        .fold(0.0_f32, |m, [l, r]| m.max((l - r).abs()));
    assert!(max_lr_diff < 1e-5, "stereo_separation=-1.0 must collapse L/R identically: diff={max_lr_diff}");

    // 3) Mute Bus 1 silences first 0.25s
    let muted_b1 = render_project_to_buffers(&build_mixer_project(false, 0.85, true, false, 0.0), sample_rate, &HashMap::new());
    assert!(rms(&muted_b1[..22_000]) < 1e-6, "muted Bus 1 (and its sends) must be silent");

    // 4) Solo Bus 2 mutes Bus 1 first note while letting Bus 2 note pass
    let solo_b2 = render_project_to_buffers(&build_mixer_project(false, 0.0, false, true, 0.0), sample_rate, &HashMap::new());
    assert!(rms(&solo_b2[..22_000]) < 1e-6, "non-soloed Bus 1 must be silenced when Bus 2 is soloed");
    assert!(rms(&solo_b2[24_500..35_000]) > 0.02, "soloed Bus 2 must play normally");
}

#[test]
fn song_mode_automation_curves_control_volume_pan_and_cutoff() {
    let sample_rate = 48_000;

    let make_auto_project = |target: AutomationTarget, points: Vec<AutomationPoint>, ch_pan: f32| {
        let mut p = blank_project();
        p.bpm = 120.0;
        p.ppq = 96;
        p.transport_mode = TransportMode::Song;

        let mut osc = ThreeXOscConfig::default();
        osc.oscs[0].waveform = Waveform::Saw;
        osc.cutoff_hz = 16_000.0;
        p.channels.push(Channel {
            id: 1,
            name: "AutoSaw".to_string(),
            color: ColorRgba::from_rgb(0x44, 0xff, 0xaa),
            mixer_bus: 1,
            volume: 0.85,
            pan: ch_pan,
            muted: false,
            solo: false,
            instrument: InstrumentConfig::ThreeXOsc(osc),
        });

        let mut pat = Pattern::new(1, "Hold", ColorRgba::from_rgb(0x44, 0x88, 0xff), 64);
        pat.ensure_channel_rows(1);
        pat.notes_for_channel_mut(1)
            .unwrap()
            .push(Note::with_velocity(0, 768, 48, 120)); // 2 bars = 4.0 seconds
        p.patterns.push(pat);

        p.tracks.push(Track {
            name: "Synth".to_string(),
            color: ColorRgba::from_rgb(0x44, 0x88, 0xff),
            mixer_bus: 1,
            muted: false,
            solo: false,
            armed: false,
        });
        p.tracks.push(Track {
            name: "Auto".to_string(),
            color: ColorRgba::from_rgb(0xff, 0x88, 0x44),
            mixer_bus: 0,
            muted: false,
            solo: false,
            armed: false,
        });

        p.clips.push(PlaylistClip {
            id: 1,
            track_index: 0,
            start_tick: 0,
            length_ticks: 768,
            kind: ClipKind::Pattern { pattern_id: 1 },
            muted: false,
        });
        p.clips.push(PlaylistClip {
            id: 2,
            track_index: 1,
            start_tick: 0,
            length_ticks: 768,
            kind: ClipKind::Automation { target, points },
            muted: false,
        });
        p
    };

    // 1) Volume automation: 0.05 in bar 1, jump to 1.0 in bar 2
    let vol_proj = make_auto_project(
        AutomationTarget::ChannelVolume { channel_id: 1 },
        vec![
            AutomationPoint { tick: 0, value: 0.05 },
            AutomationPoint { tick: 380, value: 0.05 },
            AutomationPoint { tick: 384, value: 1.0 },
            AutomationPoint { tick: 768, value: 1.0 },
        ],
        0.0,
    );
    let vol_buf = render_project_to_buffers(&vol_proj, sample_rate, &HashMap::new());
    assert!(rms(&vol_buf[100_000..180_000]) > rms(&vol_buf[4_000..85_000]) * 5.0);

    // 2) Pan automation: hard left (0.0 -> -1.0) in bar 1, hard right (1.0 -> +1.0) in bar 2
    let pan_proj = make_auto_project(
        AutomationTarget::ChannelPan { channel_id: 1 },
        vec![
            AutomationPoint { tick: 0, value: 0.0 },
            AutomationPoint { tick: 380, value: 0.0 },
            AutomationPoint { tick: 384, value: 1.0 },
            AutomationPoint { tick: 768, value: 1.0 },
        ],
        0.0,
    );
    let pan_buf = render_project_to_buffers(&pan_proj, sample_rate, &HashMap::new());
    let (b1_l, b1_r) = channel_rms(&pan_buf[4_000..85_000]);
    let (b2_l, b2_r) = channel_rms(&pan_buf[100_000..180_000]);
    assert!(b1_l > b1_r * 5.0, "bar 1 pan=0.0 must be hard left");
    assert!(b2_r > b2_l * 5.0, "bar 2 pan=1.0 must be hard right");

    // 3) Cutoff automation: dark (0.05 -> ~105Hz) in bar 1, bright (0.95 -> ~13.7kHz) in bar 2
    let cut_proj = make_auto_project(
        AutomationTarget::ChannelCutoff { channel_id: 1 },
        vec![
            AutomationPoint { tick: 0, value: 0.05 },
            AutomationPoint { tick: 380, value: 0.05 },
            AutomationPoint { tick: 384, value: 0.95 },
            AutomationPoint { tick: 768, value: 0.95 },
        ],
        0.0,
    );
    let cut_buf = render_project_to_buffers(&cut_proj, sample_rate, &HashMap::new());
    let zc_dark = zero_crossing_rate(&cut_buf[10_000..85_000]);
    let zc_bright = zero_crossing_rate(&cut_buf[100_000..180_000]);
    assert!(
        zc_bright > zc_dark * 2.0,
        "opening filter cutoff via automation must increase high-frequency content"
    );
}

#[test]
fn offline_wav_render_writes_valid_24bit_stereo_wav() {
    let mut project = Project::demo_studio_beat();
    project.transport_mode = TransportMode::Pattern;

    let out_path = std::env::temp_dir().join("daw_audio_integration_export_test.wav");
    let _ = std::fs::remove_file(&out_path);

    let cfg = WavExportConfig::default();
    render_project_to_wav(&project, &out_path, cfg, &HashMap::new())
        .expect("WAV export must succeed");

    let wav = read_wav_stereo(&out_path).expect("exported WAV must decode cleanly");
    let _ = std::fs::remove_file(&out_path);

    assert_eq!(wav.sample_rate, cfg.sample_rate);
    assert!(
        wav.samples.len() >= wav.sample_rate as usize,
        "rendered WAV unexpectedly short"
    );
    assert_all_finite_bounded(&wav.samples);
    let peak = wav
        .samples
        .iter()
        .fold(0.0_f32, |m, [l, r]| m.max(l.abs()).max(r.abs()));
    assert!(peak > 0.08 && peak <= 1.0, "WAV peak out of bounds: {peak}");
}

/// Audio clip kind with `gain`, after `edit` adjusts the remaining fields.
fn audio_kind(path: &str, gain: f32, edit: impl FnOnce(&mut ClipKind)) -> ClipKind {
    let mut kind = ClipKind::audio(path);
    if let ClipKind::Audio { gain: g, .. } = &mut kind {
        *g = gain;
    }
    edit(&mut kind);
    kind
}

/// Renders one 0.5 s audio clip (96 ticks at 120 BPM / 96 PPQ) of `sample` with `edit` applied.
fn render_clip(sample: Arc<[[f32; 2]]>, edit: impl FnOnce(&mut ClipKind)) -> Vec<[f32; 2]> {
    let sample_rate = 48_000;
    let mut loaded = HashMap::new();
    loaded.insert("src.wav".to_string(), (sample_rate, sample));
    let mut p = blank_project();
    p.bpm = 120.0;
    p.ppq = 96;
    p.transport_mode = TransportMode::Song;
    p.tracks.push(Track {
        name: "Audio".to_string(),
        color: ColorRgba::from_rgb(0x44, 0x99, 0xee),
        mixer_bus: 1,
        muted: false,
        solo: false,
        armed: false,
    });
    p.clips.push(PlaylistClip {
        id: 1,
        track_index: 0,
        start_tick: 0,
        length_ticks: 96,
        kind: audio_kind("src.wav", 0.5, edit),
        muted: false,
    });
    render_project_to_buffers(&p, sample_rate, &loaded)
}

#[test]
fn audio_clip_reverse_invert_and_fades() {
    // Rising ramp 0 -> 0.5 over one second.
    let ramp: Vec<[f32; 2]> = (0..48_000).map(|i| { let v = i as f32 / 96_000.0; [v, v] }).collect();
    let ramp: Arc<[[f32; 2]]> = Arc::from(ramp.into_boxed_slice());

    let fwd = render_clip(Arc::clone(&ramp), |_| {});
    let rev = render_clip(Arc::clone(&ramp), |k| {
        if let ClipKind::Audio { reversed, .. } = k {
            *reversed = true;
        }
    });
    let inv = render_clip(Arc::clone(&ramp), |k| {
        if let ClipKind::Audio { inverted, .. } = k {
            *inverted = true;
        }
    });
    assert_all_finite_bounded(&fwd);
    assert_all_finite_bounded(&rev);

    // Forward rises through the 0.5 s region; reversed falls.
    assert!(fwd[22_000][0] > fwd[2_000][0] + 0.01, "forward clip should rise");
    assert!(rev[2_000][0] > rev[22_000][0] + 0.01, "reversed clip should fall");
    // Reversed start mirrors forward end.
    assert!((rev[200][0] - fwd[23_800][0]).abs() < 0.01);
    // Inverted is the polarity flip of forward.
    for i in (500..23_000).step_by(997) {
        assert!((inv[i][0] + fwd[i][0]).abs() < 1e-4, "frame {i} not inverted");
    }

    // Fades: constant input, 48-tick (0.25 s) fade-in and fade-out.
    let dc: Arc<[[f32; 2]]> = Arc::from(vec![[0.4_f32, 0.4]; 48_000].into_boxed_slice());
    let plain = render_clip(Arc::clone(&dc), |_| {});
    let faded = render_clip(dc, |k| {
        if let ClipKind::Audio { fade_in_ticks, fade_out_ticks, .. } = k {
            *fade_in_ticks = 48;
            *fade_out_ticks = 48;
        }
    });
    let mid = plain[12_000][0];
    assert!(mid > 0.05);
    assert!(faded[240][0] < mid * 0.05, "fade-in should start near silence");
    assert!((faded[6_000][0] - mid * 0.5).abs() < mid * 0.05, "fade-in should be halfway at 0.125 s");
    assert!(faded[23_900][0] < mid * 0.05, "fade-out should end near silence");
}
