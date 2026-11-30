use daw_core::{
    arpeggiate_notes, db_to_linear, eval_automation, factory_presets, fl_note_name,
    generate_euclidean_steps, humanize_notes, import_flp_bytes, import_fsc_bytes, import_fst_bytes,
    linear_to_db, midi_note_name, parse_flp_events, parse_flstheme_ini, quantize_notes,
    read_wav_stereo, read_wav_stereo_from_reader, scale_pitches, snap_pitch_to_scale, stamp_chord,
    vol_to_db, vol_to_linear, write_interleaved_wav, ArpMode, AutomationPoint, Channel, ChordKind,
    ClipKind, ColorRgba, FlpError, InstrumentConfig, MixerBus, Note, ScaleKind, SnapMode, Step,
    UndoStack, WavExportConfig, CHANNEL_PALETTE, DEFAULT_CHANNEL_VOLUME, DEFAULT_PPQ,
};
use std::io::Cursor;

fn push_uleb128(buf: &mut Vec<u8>, mut val: usize) {
    loop {
        let mut byte = (val & 0x7F) as u8;
        val >>= 7;
        if val != 0 {
            byte |= 0x80;
        }
        buf.push(byte);
        if val == 0 {
            break;
        }
    }
}

fn build_fl_container(format: i16, channels: u16, ppq: u16, events: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let mut stream = Vec::new();
    for (id, payload) in events {
        stream.push(*id);
        match id {
            0..=63 => stream.push(payload[0]),
            64..=127 => stream.extend_from_slice(&payload[..2]),
            128..=191 => stream.extend_from_slice(&payload[..4]),
            192..=255 => {
                push_uleb128(&mut stream, payload.len());
                stream.extend_from_slice(payload);
            }
        }
    }

    let mut out = Vec::new();
    out.extend_from_slice(b"FLhd");
    out.extend_from_slice(&6_u32.to_le_bytes());
    out.extend_from_slice(&format.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&ppq.to_le_bytes());
    out.extend_from_slice(b"FLdt");
    out.extend_from_slice(&(stream.len() as u32).to_le_bytes());
    out.extend_from_slice(&stream);
    out
}

#[test]
fn constants_and_colors() {
    assert_eq!(DEFAULT_PPQ, 96);
    assert!((DEFAULT_CHANNEL_VOLUME - 0.78125).abs() < 1e-6);
    assert_eq!(CHANNEL_PALETTE.len(), 8);

    let c = ColorRgba::from_bbggrr(0x00_40_80_FF);
    assert_eq!(c, ColorRgba::from_rgb(0xFF, 0x80, 0x40));
    assert_eq!(c.to_bbggrr(), 0x00_40_80_FF);

    let neg = ColorRgba::from_argb_i32(-8_810_351); // 0xFF799091
    assert_eq!(neg, ColorRgba::from_rgba(0x79, 0x90, 0x91, 0xFF));

    let semi = ColorRgba::from_argb_i32(0x80_11_22_33_u32 as i32);
    assert_eq!(semi, ColorRgba::from_rgba(0x11, 0x22, 0x33, 0x80));

    let rgb24 = ColorRgba::from_argb_i32(0x00_12_34_56);
    assert_eq!(rgb24, ColorRgba::from_rgba(0x12, 0x34, 0x56, 0xFF));
}

#[test]
fn fader_and_db_math() {
    assert!(vol_to_db(0.0).is_infinite() && vol_to_db(0.0).is_sign_negative());
    assert!(vol_to_db(-0.5).is_infinite());
    assert!(vol_to_db(f32::NAN).is_infinite());
    assert!(vol_to_db(1.0).abs() < 1e-6);
    assert!((vol_to_db(0.8) - (-4.717)).abs() < 0.02);
    assert!((vol_to_db(0.78125) - (-5.176)).abs() < 0.02);
    assert!(vol_to_db(1.25) > 5.0);

    assert_eq!(vol_to_linear(0.0), 0.0);
    assert!((vol_to_linear(1.0) - 1.0).abs() < 1e-6);

    assert_eq!(db_to_linear(f32::NEG_INFINITY), 0.0);
    assert_eq!(db_to_linear(f32::NAN), 0.0);
    assert!((db_to_linear(0.0) - 1.0).abs() < 1e-6);
    assert!((db_to_linear(-20.0) - 0.1).abs() < 1e-6);
    assert!((linear_to_db(0.1) - (-20.0)).abs() < 1e-4);
    assert!(linear_to_db(0.0).is_infinite());

    for db in [-48.0_f32, -12.0, -3.0, 0.0, 4.5] {
        let rt = linear_to_db(db_to_linear(db));
        assert!((rt - db).abs() < 1e-4);
    }
}

#[test]
fn snap_modes_and_automation_eval() {
    assert_eq!(SnapMode::Bar.ticks_per_snap(96), 384);
    assert_eq!(SnapMode::Beat.ticks_per_snap(96), 96);
    assert_eq!(SnapMode::Cell.ticks_per_snap(96), 96);
    assert_eq!(SnapMode::Step.ticks_per_snap(96), 24);
    assert_eq!(SnapMode::Line.ticks_per_snap(96), 24);
    assert_eq!(SnapMode::HalfStep.ticks_per_snap(96), 12);
    assert_eq!(SnapMode::None.ticks_per_snap(96), 1);
    assert_eq!(SnapMode::Step.snap_tick(29, 96), 24);
    assert_eq!(SnapMode::Step.snap_tick(40, 96), 48);

    assert_eq!(eval_automation(&[], 50), 0.0);
    let single = [AutomationPoint::new(100, 0.42)];
    assert_eq!(eval_automation(&single, 0), 0.42);
    assert_eq!(eval_automation(&single, 500), 0.42);

    let curve = [
        AutomationPoint::new(0, 0.0),
        AutomationPoint::new(100, 1.0),
        AutomationPoint::new(100, 0.25),
        AutomationPoint::new(200, 0.75),
    ];
    assert!((eval_automation(&curve, 50) - 0.5).abs() < 1e-5);
    assert!((eval_automation(&curve, 100) - 1.0).abs() < 1e-5);
    assert!((eval_automation(&curve, 150) - 0.5).abs() < 1e-5);
    assert!((eval_automation(&curve, 999) - 0.75).abs() < 1e-5);

    let unsorted = [
        AutomationPoint::new(200, 1.0),
        AutomationPoint::new(0, 0.0),
        AutomationPoint::new(100, 0.5),
    ];
    assert!((eval_automation(&unsorted, 50) - 0.25).abs() < 1e-5);
    assert!((eval_automation(&unsorted, 150) - 0.75).abs() < 1e-5);
}

#[test]
fn backward_compatible_serde_defaults() {
    let legacy_note_json = r#"{
        "start_tick": 24,
        "duration_ticks": 48,
        "pitch": 60,
        "velocity": 100,
        "pan": 64,
        "mod_x": 128,
        "mod_y": 80,
        "release": 64
    }"#;
    let note: Note = serde_json::from_str(legacy_note_json).expect("legacy note deserializes");
    assert!(!note.slide);
    assert_eq!(note.color_group, 0);

    let legacy_step_json = r#"{"active":true,"velocity":110,"pan":64,"pitch_offset":-2}"#;
    let step: Step = serde_json::from_str(legacy_step_json).expect("legacy step deserializes");
    assert_eq!(step.filter_cutoff_offset, 0);

    let legacy_channel_json = r#"{
        "id": 1,
        "name": "Legacy",
        "color": {"r": 255, "g": 0, "b": 0, "a": 255},
        "mixer_bus": 1,
        "volume": 0.78125,
        "pan": 0.0,
        "muted": false,
        "solo": false
    }"#;
    let ch: Channel = serde_json::from_str(legacy_channel_json).expect("legacy channel deserializes");
    assert!(matches!(ch.instrument, InstrumentConfig::ThreeXOsc(_)));

    let legacy_bus_json = r#"{
        "name": "Insert 1",
        "volume": 1.0,
        "pan": 0.0,
        "stereo_separation": 0.0,
        "muted": false,
        "solo": false
    }"#;
    let bus: MixerBus = serde_json::from_str(legacy_bus_json).expect("legacy bus deserializes");
    assert!(bus.sends.is_empty());
    assert!(bus.fx_chain.is_empty());
}

#[test]
fn demo_and_empty_projects_and_presets() {
    let demo = daw_core::Project::default();
    let json = demo.to_json_pretty().expect("serialize demo project");
    let parsed = daw_core::Project::from_json(&json).expect("deserialize demo project");
    assert_eq!(parsed, demo);
    assert_eq!(demo.ppq, 96);
    assert_eq!(demo.mixer_buses.len(), 17);
    assert!(demo.channels.len() >= 4);
    assert!(demo.clips.iter().any(|c| matches!(c.kind, ClipKind::Pattern { .. })));
    assert!(demo.clips.iter().any(|c| matches!(c.kind, ClipKind::Automation { .. })));

    if let InstrumentConfig::DrumKit(kit) = &demo.channels[0].instrument {
        assert_eq!(kit.pads.len(), 16);
        assert_eq!(kit.pads[0].midi_note, 36);
        assert_eq!(kit.pads[15].midi_note, 51);
    } else {
        panic!("expected channel 0 to be DrumKit");
    }

    let empty = daw_core::Project::new_empty();
    assert_eq!(empty.channels.len(), 1);
    assert_eq!(empty.mixer_buses.len(), 17);
    assert!(empty.clips.is_empty());

    let presets = factory_presets();
    assert!(presets.len() >= 10);
}

#[test]
fn theory_scales_chords_euclidean_arp_humanize_quantize() {
    assert_eq!(midi_note_name(60), "C4");
    assert_eq!(fl_note_name(60), "C5");

    let c_major = scale_pitches(60, ScaleKind::Major, 1);
    assert_eq!(c_major, vec![60, 62, 64, 65, 67, 69, 71]);
    assert_eq!(snap_pitch_to_scale(61, 0, ScaleKind::Major), 62);

    for kind in ChordKind::ALL {
        let chord = stamp_chord(0, 96, 60, kind, 100);
        assert_eq!(chord.len(), kind.intervals().len());
        assert_eq!(chord[0].pitch, 60);
    }
    let high_chord = stamp_chord(0, 96, 124, ChordKind::Major, 100);
    assert_eq!(high_chord.len(), 1); // 128 and 131 filtered out safely

    assert!(generate_euclidean_steps(0, 0, 0).is_empty());
    assert_eq!(generate_euclidean_steps(0, 4, 0), vec![false; 4]);
    assert_eq!(generate_euclidean_steps(8, 4, 0), vec![true; 4]);
    assert_eq!(
        generate_euclidean_steps(4, 16, 0),
        vec![
            true, false, false, false, true, false, false, false, true, false, false, false,
            true, false, false, false
        ]
    );
    assert_eq!(
        generate_euclidean_steps(3, 8, 0),
        vec![true, false, false, true, false, false, true, false]
    );
    assert_eq!(
        generate_euclidean_steps(5, 8, 0),
        vec![true, false, true, true, false, true, true, false]
    );
    assert_eq!(
        generate_euclidean_steps(3, 8, 1),
        vec![false, true, false, false, true, false, false, true]
    );

    let triad = stamp_chord(0, 192, 60, ChordKind::Major, 96);
    let arp_up = arpeggiate_notes(&triad, 48, 1, ArpMode::Up);
    assert_eq!(
        arp_up.iter().map(|n| n.pitch).collect::<Vec<_>>(),
        vec![60, 64, 67, 60]
    );
    let arp_down = arpeggiate_notes(&triad, 48, 1, ArpMode::Down);
    assert_eq!(
        arp_down.iter().map(|n| n.pitch).collect::<Vec<_>>(),
        vec![67, 64, 60, 67]
    );
    let arp_ud = arpeggiate_notes(&triad, 48, 1, ArpMode::UpDown);
    assert_eq!(
        arp_ud.iter().map(|n| n.pitch).collect::<Vec<_>>(),
        vec![60, 64, 67, 64]
    );
    let arp_rand_a = arpeggiate_notes(&triad, 48, 2, ArpMode::Random);
    let arp_rand_b = arpeggiate_notes(&triad, 48, 2, ArpMode::Random);
    assert_eq!(arp_rand_a, arp_rand_b);
    assert!(arpeggiate_notes(&triad, 0, 1, ArpMode::Up).is_empty());

    let mut h1 = vec![Note::new(96, 48, 60), Note::new(192, 48, 64)];
    let mut h2 = h1.clone();
    humanize_notes(&mut h1, 6, 12, 42);
    humanize_notes(&mut h2, 6, 12, 42);
    assert_eq!(h1, h2);
    for n in &h1 {
        assert!((1..=127).contains(&n.velocity));
    }

    let mut q = vec![Note::new(29, 24, 60), Note::new(43, 24, 62)];
    quantize_notes(&mut q, 24, 1.0);
    assert_eq!(q[0].start_tick, 24);
    assert_eq!(q[1].start_tick, 48);

    let mut q_half = vec![Note::new(34, 24, 60)];
    quantize_notes(&mut q_half, 24, 0.5);
    assert_eq!(q_half[0].start_tick, 29);
}

#[test]
fn flp_fsc_fst_binary_and_flstheme_parsing() {
    // 1. Build a 20-byte .fsc score (4 notes)
    let mut fsc_notes = Vec::new();
    for i in 0..4_u32 {
        fsc_notes.extend_from_slice(&(i * 96).to_le_bytes()); // start_tick
        fsc_notes.extend_from_slice(&0x4000_u16.to_le_bytes()); // flags
        fsc_notes.extend_from_slice(&0_u16.to_le_bytes()); // chan
        fsc_notes.extend_from_slice(&96_u32.to_le_bytes()); // dur
        fsc_notes.extend_from_slice(&(48 + i * 2).to_le_bytes()); // pitch
        fsc_notes.push(64); // pan
        fsc_notes.push(100); // vel
        fsc_notes.push(128); // modX
        fsc_notes.push(80); // modY
    }
    let fsc = build_fl_container(16, 1, 96, &[(224, fsc_notes)]);
    let decoded_fsc = import_fsc_bytes(&fsc).expect("parse valid fsc");
    assert_eq!(decoded_fsc.len(), 4);
    assert_eq!(decoded_fsc[2].start_tick, 192);
    assert_eq!(decoded_fsc[2].pitch, 52);

    // 2. Build a multi-channel .flp (24-byte note records + UTF-16LE & ASCII strings + mBPM)
    let mut flp_notes = Vec::new();
    // 6 records * 24 = 144 bytes -> exercises multi-byte ULEB128 varint (144 = 0x90 0x01)!
    for i in 0..6_u32 {
        flp_notes.extend_from_slice(&(i * 48).to_le_bytes());
        flp_notes.extend_from_slice(&0x4000_u16.to_le_bytes());
        flp_notes.extend_from_slice(&((i % 2) as u16).to_le_bytes());
        flp_notes.extend_from_slice(&48_u32.to_le_bytes());
        flp_notes.extend_from_slice(&(60 + i).to_le_bytes());
        flp_notes.push(64);
        flp_notes.push(110);
        flp_notes.push(128);
        flp_notes.push(80);
        flp_notes.extend_from_slice(&3_u16.to_le_bytes()); // group 3
        flp_notes.push(128); // fine pitch
        flp_notes.push(72); // release
    }
    let utf16_name: Vec<u8> = "Lead Synth\0"
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();

    let flp = build_fl_container(
        0,
        2,
        96,
        &[
            (199, b"21.2.99.4033\0".to_vec()),
            (156, 132_500_u32.to_le_bytes().to_vec()),
            (64, 0_u16.to_le_bytes().to_vec()),
            (192, b"FPC Kit\0".to_vec()),
            (201, b"FPC\0".to_vec()),
            (128, 0x00_33_66_99_u32.to_le_bytes().to_vec()),
            (155, 2_u32.to_le_bytes().to_vec()),
            (64, 1_u16.to_le_bytes().to_vec()),
            (192, utf16_name),
            (70, 3_u16.to_le_bytes().to_vec()),
            (224, flp_notes),
        ],
    );

    let project = import_flp_bytes(&flp).expect("parse valid flp");
    assert_eq!(project.title, "21.2.99.4033");
    assert!((project.bpm - 132.5).abs() < 1e-3);
    assert_eq!(project.channels.len(), 2);
    assert_eq!(project.channels[0].name, "FPC Kit");
    assert_eq!(project.channels[0].mixer_bus, 2);
    assert_eq!(
        project.channels[0].color,
        ColorRgba::from_bbggrr(0x00_33_66_99)
    );
    assert!(matches!(
        project.channels[0].instrument,
        InstrumentConfig::DrumKit(_)
    ));
    assert_eq!(project.channels[1].name, "Lead Synth");
    assert_eq!(project.channels[1].mixer_bus, 3);
    assert_eq!(project.patterns[0].notes_for_channel(1).unwrap().len(), 3);
    assert_eq!(project.patterns[0].notes_for_channel(2).unwrap().len(), 3);
    assert_eq!(
        project.patterns[0].notes_for_channel(1).unwrap()[0].color_group,
        3
    );
    assert_eq!(
        project.patterns[0].notes_for_channel(1).unwrap()[0].release,
        72
    );

    // 2b. Legacy u16 BPM (id=66) and odd/short strings
    let flp_u16_bpm = build_fl_container(
        0,
        1,
        96,
        &[
            (66, 128_u16.to_le_bytes().to_vec()),
            (199, b"20.8.4.2576\0".to_vec()),
            (
                192,
                "FM\0"
                    .encode_utf16()
                    .flat_map(|u| u.to_le_bytes())
                    .collect(),
            ),
            (201, b"Sytrus\0".to_vec()),
        ],
    );
    let legacy_proj = import_flp_bytes(&flp_u16_bpm).expect("parse u16 bpm flp");
    assert_eq!(legacy_proj.bpm, 128.0);
    assert_eq!(legacy_proj.channels[0].name, "FM");
    assert!(matches!(
        legacy_proj.channels[0].instrument,
        InstrumentConfig::FmSynth(_)
    ));

    // 2c. Real-FL2026 layout: pre-channel id=0, id=203 UTF-16LE name, id=69 pan centered at 128,
    // and post-channel mixer/playlist blocks (225/233/235/236) that must NOT clobber last channel.
    let utf16 = |s: &str| -> Vec<u8> {
        format!("{s}\0")
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect()
    };
    let fl2026_flp = build_fl_container(
        0,
        2,
        96,
        &[
            (0, vec![0]), // pre-channel global byte must not mute ch 0
            (64, 0_u16.to_le_bytes().to_vec()),
            (21, vec![0]), // Sampler
            (0, vec![1]),  // enabled
            (69, 128_u16.to_le_bytes().to_vec()),
            (192, b"Legacy Fallback\0".to_vec()),
            (203, utf16("Grv Kick 27")),
            (155, 4_u32.to_le_bytes().to_vec()),
            (64, 1_u16.to_le_bytes().to_vec()),
            (21, vec![2]), // GenPlug
            (69, 175_u16.to_le_bytes().to_vec()),
            (201, utf16("Tri Osc")),
            (203, utf16("Synth Bass")),
            (155, 5_u32.to_le_bytes().to_vec()),
            (128, 0x00_11_22_33_u32.to_le_bytes().to_vec()),
            // Mixer / playlist sections reusing 201, 203, 155, 128, 0
            (236, vec![0, 0, 0, 0]),
            (201, utf16("Fruity Parametric EQ 2")),
            (203, utf16("Master EQ")),
            (155, 0_u32.to_le_bytes().to_vec()),
            (128, 0x00_FF_FF_FF_u32.to_le_bytes().to_vec()),
            (0, vec![0]),
            (235, vec![1, 2]),
            (233, vec![3, 4]),
            (225, vec![5, 6]),
            (203, utf16("Playlist Track 1")),
        ],
    );
    let fl2026_proj = import_flp_bytes(&fl2026_flp).expect("parse FL 2026 style flp");
    assert_eq!(fl2026_proj.channels.len(), 2);
    assert!(!fl2026_proj.channels[0].muted);
    assert_eq!(fl2026_proj.channels[0].name, "Grv Kick 27");
    assert!((fl2026_proj.channels[0].pan - 0.0).abs() < 1e-6);
    assert_eq!(fl2026_proj.channels[0].mixer_bus, 4);
    assert_eq!(fl2026_proj.channels[1].name, "Synth Bass");
    assert_eq!(fl2026_proj.channels[1].mixer_bus, 5);
    assert!(!fl2026_proj.channels[1].muted);
    assert_eq!(
        fl2026_proj.channels[1].color,
        ColorRgba::from_bbggrr(0x00_11_22_33)
    );
    assert!((fl2026_proj.channels[1].pan - (47.0 / 128.0)).abs() < 1e-5);

    // 3. FST preset test
    let fst = build_fl_container(
        48,
        1,
        96,
        &[
            (199, b"21.2.99.4033\0".to_vec()),
            (201, b"Tri Osc\0".to_vec()),
            (213, vec![1, 2, 3, 4, 5]),
        ],
    );
    let fst_info = import_fst_bytes(&fst).expect("parse valid fst");
    assert_eq!(fst_info.format, 48);
    assert_eq!(fst_info.plugin_name.as_deref(), Some("Tri Osc"));
    assert_eq!(fst_info.plugin_state_len, 5);

    // 4. Adversarial malformed byte safety (zero panics)
    assert_eq!(parse_flp_events(b""), Err(FlpError::TruncatedHeader));
    assert_eq!(
        parse_flp_events(b"NOPE\x06\0\0\0\0\0\0\0\x60\0FLdt\0\0\0\0"),
        Err(FlpError::InvalidHeaderMagic)
    );
    let bad_varint = build_fl_container(0, 1, 96, &[]);
    let mut corrupt_varint = bad_varint.clone();
    corrupt_varint[18..22].copy_from_slice(&7_u32.to_le_bytes());
    corrupt_varint.extend_from_slice(&[200, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
    assert!(matches!(
        parse_flp_events(&corrupt_varint),
        Err(FlpError::MalformedVarint { .. })
    ));
    let mut truncated_dt = bad_varint;
    truncated_dt[18..22].copy_from_slice(&999_999_u32.to_le_bytes());
    assert_eq!(parse_flp_events(&truncated_dt), Err(FlpError::TruncatedDataChunk));

    // 5. .flstheme INI test ("Text" scalar must be ignored; theme.text mirrors TextColor)
    let sample_ini = "\
Hue=141
Text=255
TextColor=12943185
Lightmode=1
Highlight=3838893
Meter0=-8810351
WaveSpc1=0.25714287
NoteColor0=10022655
BackPicFilename=DEDZII\\dedzii.jpg
BackColor=-13172861
";
    let theme = parse_flstheme_ini(sample_ini);
    assert!(theme.light_mode);
    assert_eq!(theme.text_color, ColorRgba::from_argb_i32(12_943_185));
    assert_eq!(theme.text, theme.text_color);
    assert!(!theme.raw_colors.iter().any(|(k, _)| k == "Text"));
    assert_eq!(theme.highlight, ColorRgba::from_argb_i32(3_838_893));
    assert_eq!(theme.meter[0], ColorRgba::from_argb_i32(-8_810_351));
    assert_eq!(theme.note_colors[0], ColorRgba::from_argb_i32(10_022_655));
    assert_eq!(theme.back_color, ColorRgba::from_argb_i32(-13_172_861));
}

#[test]
fn wav_read_write_int_and_float_mono_stereo() {
    let tmp_dir = std::env::temp_dir();
    let wav_24 = tmp_dir.join("daw_core_test_24bit_stereo.wav");
    let wav_16_mono = tmp_dir.join("daw_core_test_16bit_mono.wav");

    let src_stereo = [0.5_f32, -0.5, 0.25, -0.25, 0.0, 0.75];
    write_interleaved_wav(
        &wav_24,
        &src_stereo,
        WavExportConfig {
            sample_rate: 44_100,
            channels: 2,
            bits_per_sample: 24,
        },
    )
    .expect("write 24-bit stereo wav");

    let decoded = read_wav_stereo(&wav_24).expect("read 24-bit stereo wav");
    assert_eq!(decoded.sample_rate, 44_100);
    assert_eq!(decoded.samples.len(), 3);
    assert!((decoded.samples[0][0] - 0.5).abs() < 1e-4);
    assert!((decoded.samples[0][1] - (-0.5)).abs() < 1e-4);
    assert!((decoded.samples[2][1] - 0.75).abs() < 1e-4);

    let src_mono = [0.5_f32, -0.25, 0.0, 0.8];
    write_interleaved_wav(
        &wav_16_mono,
        &src_mono,
        WavExportConfig {
            sample_rate: 48_000,
            channels: 1,
            bits_per_sample: 16,
        },
    )
    .expect("write 16-bit mono wav");

    let decoded_mono = read_wav_stereo(&wav_16_mono).expect("read 16-bit mono wav");
    assert_eq!(decoded_mono.sample_rate, 48_000);
    assert_eq!(decoded_mono.samples.len(), 4);
    assert!((decoded_mono.samples[0][0] - 0.5).abs() < 1e-3);
    assert_eq!(decoded_mono.samples[0][0], decoded_mono.samples[0][1]);

    // 32-bit float WAV via in-memory Cursor
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = hound::WavWriter::new(
            &mut cursor,
            hound::WavSpec {
                channels: 2,
                sample_rate: 48_000,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )
        .unwrap();
        for s in [0.125_f32, -0.625, 0.9, -0.1] {
            writer.write_sample(s).unwrap();
        }
        writer.finalize().unwrap();
    }
    cursor.set_position(0);
    let float_buf = read_wav_stereo_from_reader(cursor).expect("read 32-bit float wav");
    assert_eq!(float_buf.samples.len(), 2);
    assert!((float_buf.samples[0][0] - 0.125).abs() < 1e-6);
    assert!((float_buf.samples[0][1] - (-0.625)).abs() < 1e-6);

    // 32-bit int WAV via in-memory Cursor
    let mut int32_cursor = Cursor::new(Vec::new());
    {
        let mut writer = hound::WavWriter::new(
            &mut int32_cursor,
            hound::WavSpec {
                channels: 2,
                sample_rate: 96_000,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        let half = i32::MAX / 2;
        writer.write_sample(half).unwrap();
        writer.write_sample(-half).unwrap();
        writer.finalize().unwrap();
    }
    int32_cursor.set_position(0);
    let int32_buf = read_wav_stereo_from_reader(int32_cursor).expect("read 32-bit int wav");
    assert_eq!(int32_buf.sample_rate, 96_000);
    assert_eq!(int32_buf.samples.len(), 1);
    assert!((int32_buf.samples[0][0] - 0.5).abs() < 1e-5);
    assert!((int32_buf.samples[0][1] - (-0.5)).abs() < 1e-5);

    let _ = std::fs::remove_file(wav_24);
    let _ = std::fs::remove_file(wav_16_mono);
}

#[test]
fn undo_stack_is_unlimited_compressed_and_lockable() {
    let mut stack = UndoStack::new();
    assert!(!stack.can_undo());
    assert!(!stack.can_redo());

    let mut proj = daw_core::Project::new_empty();
    for i in 0..500_u32 {
        proj.bpm = 100.0 + i as f32 * 0.1;
        stack.push_snapshot(&proj).unwrap();
    }
    // No cap: every one of the 500 edits is kept.
    assert_eq!(stack.undo_len(), 500);
    // Compressed snapshots stay far smaller than the raw JSON.
    let raw = serde_json::to_vec(&proj).unwrap().len();
    assert!(stack.memory_bytes() < raw * 500 / 3, "snapshots should be compressed");

    // Pushing the same state twice in a row is stored once.
    stack.push_snapshot(&proj).unwrap();
    assert_eq!(stack.undo_len(), 500);

    // Locked (playback running): nothing is recorded, undone or redone.
    stack.set_locked(true);
    proj.bpm = 300.0;
    stack.push_snapshot(&proj).unwrap();
    assert_eq!(stack.undo_len(), 500);
    assert!(!stack.can_undo());
    assert!(stack.undo(&proj).unwrap().is_none());
    stack.set_locked(false);

    proj.bpm = 200.0;
    let prev = stack.undo(&proj).unwrap().expect("undo returns latest");
    assert!((prev.bpm - (100.0 + 499.0 * 0.1)).abs() < 1e-3);
    assert!(stack.can_redo());
    let redone = stack.redo(&prev).unwrap().expect("redo restores 200.0");
    assert_eq!(redone.bpm, 200.0);

    // Every entry can be undone back to the very first edit.
    let mut current = redone;
    let mut count = 0;
    while let Some(p) = stack.undo(&current).unwrap() {
        count += 1;
        current = p;
    }
    assert_eq!(count, 500);
    assert!((current.bpm - 100.0).abs() < 1e-3);
    assert_eq!(stack.redo_len(), 500);

    stack.clear();
    assert!(!stack.can_undo());
    assert!(!stack.can_redo());
}

