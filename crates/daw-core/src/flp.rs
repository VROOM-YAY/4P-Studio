//! Clean-room FL Studio binary container parser (`.flp`, `.fsc`, `.fst`) and `.flstheme` INI reader.
//!
//! Uses only the `FLhd` + `FLdt` TLV structure documented in `docs/re-ui-plugins-report.md` Section 5.
//! All parsing is strictly bounds-checked with zero panics on malformed or truncated bytes.

use crate::model::{
    Channel, ClipKind, ColorRgba, DrumKitConfig, FmSynthConfig, InstrumentConfig, Note, Pattern,
    PlaylistClip, Project, SamplerConfig, SnapMode, Step, ThreeXOscConfig, Track, TransportMode,
    CHANNEL_PALETTE, DEFAULT_CHANNEL_VOLUME, DEFAULT_PPQ, MAX_INSERT_BUSES,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// Errors returned while parsing `.flp`, `.fsc`, or `.fst` binary streams.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlpError {
    InvalidHeaderMagic,
    TruncatedHeader,
    InvalidHeaderLength(u32),
    InvalidDataMagic,
    TruncatedDataChunk,
    TruncatedEvent { offset: usize, id: u8 },
    MalformedVarint { offset: usize },
}

impl fmt::Display for FlpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FlpError::InvalidHeaderMagic => write!(f, "missing FLhd header chunk"),
            FlpError::TruncatedHeader => write!(f, "truncated FLhd header"),
            FlpError::InvalidHeaderLength(len) => write!(f, "invalid FLhd length {len}"),
            FlpError::InvalidDataMagic => write!(f, "missing FLdt data chunk"),
            FlpError::TruncatedDataChunk => write!(f, "truncated FLdt data chunk"),
            FlpError::TruncatedEvent { offset, id } => {
                write!(f, "truncated TLV event id={id} at offset {offset}")
            }
            FlpError::MalformedVarint { offset } => {
                write!(f, "malformed ULEB128 varint at offset {offset}")
            }
        }
    }
}

impl std::error::Error for FlpError {}

/// Parsed `FLhd` header fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlpHeader {
    /// Container format (`0` = `.flp`, `16` = `.fsc`, `32`/`48` = `.fst`).
    pub format: i16,
    pub channels: u16,
    pub ppq: u16,
}

/// Decoded payload of a single `FLdt` TLV event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlpValue {
    Byte(u8),
    Word(u16),
    Dword(u32),
    Bytes(Vec<u8>),
}

/// Single `FLdt` TLV event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlpEvent {
    pub id: u8,
    pub value: FlpValue,
}

/// Complete low-level representation of an `FLhd` + `FLdt` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlpDocument {
    pub header: FlpHeader,
    pub events: Vec<FlpEvent>,
}

/// Decoded metadata extracted from a `.fst` channel or plugin preset file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FstPresetInfo {
    pub format: i16,
    pub version: Option<String>,
    pub channel_name: Option<String>,
    pub plugin_name: Option<String>,
    pub channel_type: Option<u8>,
    pub color: Option<ColorRgba>,
    pub mixer_bus: Option<usize>,
    pub plugin_state_len: usize,
}

/// Parses an `FLhd` + `FLdt` byte stream into its header and TLV event list.
pub fn parse_flp_events(bytes: &[u8]) -> Result<FlpDocument, FlpError> {
    if bytes.len() < 14 {
        return Err(FlpError::TruncatedHeader);
    }
    if &bytes[0..4] != b"FLhd" {
        return Err(FlpError::InvalidHeaderMagic);
    }
    let hdr_len = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if hdr_len < 6 {
        return Err(FlpError::InvalidHeaderLength(hdr_len));
    }

    let hdr_end = 8usize
        .checked_add(hdr_len as usize)
        .ok_or(FlpError::TruncatedHeader)?;
    if hdr_end + 8 > bytes.len() {
        return Err(FlpError::TruncatedHeader);
    }

    let format = i16::from_le_bytes([bytes[8], bytes[9]]);
    let channels = u16::from_le_bytes([bytes[10], bytes[11]]);
    let raw_ppq = u16::from_le_bytes([bytes[12], bytes[13]]);
    let ppq = if raw_ppq == 0 { DEFAULT_PPQ } else { raw_ppq };

    let dt_magic_slice = bytes
        .get(hdr_end..hdr_end + 4)
        .ok_or(FlpError::TruncatedDataChunk)?;
    if dt_magic_slice != b"FLdt" {
        return Err(FlpError::InvalidDataMagic);
    }
    let dt_len_bytes = bytes
        .get(hdr_end + 4..hdr_end + 8)
        .ok_or(FlpError::TruncatedDataChunk)?;
    let dt_len = u32::from_le_bytes([
        dt_len_bytes[0],
        dt_len_bytes[1],
        dt_len_bytes[2],
        dt_len_bytes[3],
    ]) as usize;

    let stream_start = hdr_end + 8;
    let stream_end = stream_start
        .checked_add(dt_len)
        .ok_or(FlpError::TruncatedDataChunk)?;
    if stream_end > bytes.len() {
        return Err(FlpError::TruncatedDataChunk);
    }

    let stream = &bytes[stream_start..stream_end];
    let mut cursor = 0usize;
    let mut events = Vec::new();

    while cursor < stream.len() {
        let offset = cursor;
        let id = stream[cursor];
        cursor += 1;

        let value = match id {
            0..=63 => {
                let b = *stream
                    .get(cursor)
                    .ok_or(FlpError::TruncatedEvent { offset, id })?;
                cursor += 1;
                FlpValue::Byte(b)
            }
            64..=127 => {
                let s = stream
                    .get(cursor..cursor + 2)
                    .ok_or(FlpError::TruncatedEvent { offset, id })?;
                cursor += 2;
                FlpValue::Word(u16::from_le_bytes([s[0], s[1]]))
            }
            128..=191 => {
                let s = stream
                    .get(cursor..cursor + 4)
                    .ok_or(FlpError::TruncatedEvent { offset, id })?;
                cursor += 4;
                FlpValue::Dword(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
            }
            192..=255 => {
                let (len, read_bytes) = decode_uleb128(&stream[cursor..], offset)?;
                cursor += read_bytes;
                let end = cursor
                    .checked_add(len)
                    .ok_or(FlpError::TruncatedEvent { offset, id })?;
                let payload = stream
                    .get(cursor..end)
                    .ok_or(FlpError::TruncatedEvent { offset, id })?;
                cursor = end;
                FlpValue::Bytes(payload.to_vec())
            }
        };

        events.push(FlpEvent { id, value });
    }

    Ok(FlpDocument {
        header: FlpHeader {
            format,
            channels,
            ppq,
        },
        events,
    })
}

fn decode_uleb128(slice: &[u8], event_offset: usize) -> Result<(usize, usize), FlpError> {
    let mut result = 0usize;
    let mut shift = 0u32;

    for (idx, &byte) in slice.iter().enumerate() {
        if idx >= 5 {
            return Err(FlpError::MalformedVarint {
                offset: event_offset,
            });
        }
        let low = usize::from(byte & 0x7F);
        let shifted = low
            .checked_shl(shift)
            .ok_or(FlpError::MalformedVarint {
                offset: event_offset,
            })?;
        result |= shifted;
        if (byte & 0x80) == 0 {
            return Ok((result, idx + 1));
        }
        shift += 7;
    }

    Err(FlpError::MalformedVarint {
        offset: event_offset,
    })
}

/// Decodes Piano Roll `id=224` notes from `.fsc` (20-byte records) or `.flp` (24-byte records).
pub fn import_fsc_bytes(bytes: &[u8]) -> Result<Vec<Note>, FlpError> {
    let doc = parse_flp_events(bytes)?;
    let mut notes = Vec::new();
    for event in &doc.events {
        if event.id == 224 {
            if let FlpValue::Bytes(payload) = &event.value {
                for (_, note) in decode_note_records(payload, doc.header.format) {
                    notes.push(note);
                }
            }
        }
    }
    Ok(notes)
}

/// Imports a `.flp` (or `.fsc`/`.fst`) byte stream into a `Project` safely.
pub fn import_flp_bytes(bytes: &[u8]) -> Result<Project, FlpError> {
    let doc = parse_flp_events(bytes)?;
    let ppq = doc.header.ppq;
    let bar_ticks = u32::from(ppq) * 4;

    let mut title: Option<String> = None;
    let mut version: Option<String> = None;
    let mut bpm: f32 = 140.0;
    let mut current_chan_idx: Option<usize> = None;
    let mut in_channel_section = true;
    let mut current_pattern_id: u32 = 1;

    #[derive(Default)]
    struct FlpChannelAcc {
        name: Option<String>,
        plugin_name: Option<String>,
        color: Option<ColorRgba>,
        mixer_bus: usize,
        muted: bool,
        pan: f32,
        channel_type: Option<u8>,
    }

    let mut channel_map: BTreeMap<usize, FlpChannelAcc> = BTreeMap::new();
    let mut pattern_notes: BTreeMap<u32, BTreeMap<usize, Vec<Note>>> = BTreeMap::new();
    let mut pattern_names: BTreeMap<u32, String> = BTreeMap::new();

    for event in &doc.events {
        match (event.id, &event.value) {
            (64, FlpValue::Word(idx)) => {
                let idx = usize::from(*idx);
                current_chan_idx = Some(idx);
                in_channel_section = true;
                channel_map.entry(idx).or_default();
            }
            (225 | 233 | 235 | 236, _) => {
                // Playlist/mixer/automation blocks follow channel definitions and reuse
                // tags like 128/155/201/203; exit channel scope so the last channel isn't clobbered.
                in_channel_section = false;
            }
            (65, FlpValue::Word(pat_idx)) => {
                current_pattern_id = u32::from(*pat_idx).max(1);
                pattern_notes.entry(current_pattern_id).or_default();
            }
            (66, FlpValue::Word(raw_bpm)) if *raw_bpm > 0 => {
                bpm = f32::from(*raw_bpm).clamp(20.0, 400.0);
            }
            (156, FlpValue::Dword(mbpm)) if *mbpm > 0 => {
                bpm = (*mbpm as f32 / 1000.0).clamp(20.0, 400.0);
            }
            (194, FlpValue::Bytes(raw)) => {
                let s = decode_fl_string(raw);
                if !s.is_empty() {
                    title = Some(s);
                }
            }
            (193, FlpValue::Bytes(raw)) => {
                let s = decode_fl_string(raw);
                if !s.is_empty() {
                    pattern_names.insert(current_pattern_id, s);
                }
            }
            (199, FlpValue::Bytes(raw)) => {
                let s = decode_fl_string(raw);
                if !s.is_empty() {
                    version = Some(s);
                }
            }
            (0, FlpValue::Byte(enabled)) if in_channel_section && current_chan_idx.is_some() => {
                if let Some(idx) = current_chan_idx {
                    channel_map.entry(idx).or_default().muted = *enabled == 0;
                }
            }
            (21, FlpValue::Byte(ct)) if in_channel_section => {
                let idx = *current_chan_idx.get_or_insert(0);
                channel_map.entry(idx).or_default().channel_type = Some(*ct);
            }
            (69, FlpValue::Word(raw_pan)) if in_channel_section => {
                let idx = *current_chan_idx.get_or_insert(0);
                let pan = ((f32::from(*raw_pan) - 128.0) / 128.0).clamp(-1.0, 1.0);
                channel_map.entry(idx).or_default().pan = pan;
            }
            (70, FlpValue::Word(bus)) if in_channel_section => {
                let idx = *current_chan_idx.get_or_insert(0);
                channel_map.entry(idx).or_default().mixer_bus =
                    usize::from(*bus).min(MAX_INSERT_BUSES);
            }
            (155, FlpValue::Dword(bus)) if in_channel_section => {
                let idx = *current_chan_idx.get_or_insert(0);
                if (*bus as usize) <= MAX_INSERT_BUSES {
                    channel_map.entry(idx).or_default().mixer_bus = *bus as usize;
                }
            }
            (128, FlpValue::Dword(bbggrr)) if in_channel_section => {
                let idx = *current_chan_idx.get_or_insert(0);
                channel_map.entry(idx).or_default().color = Some(ColorRgba::from_bbggrr(*bbggrr));
            }
            (192, FlpValue::Bytes(raw)) if in_channel_section => {
                let idx = *current_chan_idx.get_or_insert(0);
                let name = decode_fl_string(raw);
                if !name.is_empty() {
                    let acc = channel_map.entry(idx).or_default();
                    if acc.name.is_none() {
                        acc.name = Some(name);
                    }
                }
            }
            (203, FlpValue::Bytes(raw)) if in_channel_section => {
                let idx = *current_chan_idx.get_or_insert(0);
                let name = decode_fl_string(raw);
                if !name.is_empty() {
                    channel_map.entry(idx).or_default().name = Some(name);
                }
            }
            (201, FlpValue::Bytes(raw)) if in_channel_section => {
                let idx = *current_chan_idx.get_or_insert(0);
                let plug = decode_fl_string(raw);
                if !plug.is_empty() {
                    channel_map.entry(idx).or_default().plugin_name = Some(plug);
                }
            }
            (224, FlpValue::Bytes(raw)) => {
                let pat_map = pattern_notes.entry(current_pattern_id).or_default();
                for (chan_idx, note) in decode_note_records(raw, doc.header.format) {
                    channel_map.entry(chan_idx).or_default();
                    pat_map.entry(chan_idx).or_default().push(note);
                }
            }
            _ => {}
        }
    }

    if channel_map.is_empty() {
        channel_map.insert(0, FlpChannelAcc::default());
    }

    let channels: Vec<Channel> = channel_map
        .into_iter()
        .map(|(idx, acc)| {
            let color = acc
                .color
                .unwrap_or_else(|| CHANNEL_PALETTE[idx % CHANNEL_PALETTE.len()]);
            let name = acc
                .name
                .or_else(|| acc.plugin_name.clone())
                .unwrap_or_else(|| format!("Channel {}", idx + 1));
            let instrument = infer_instrument(acc.plugin_name.as_deref(), acc.channel_type);
            Channel {
                id: idx as u32 + 1,
                name,
                color,
                mixer_bus: acc.mixer_bus.min(MAX_INSERT_BUSES),
                volume: DEFAULT_CHANNEL_VOLUME,
                pan: acc.pan,
                muted: acc.muted,
                solo: false,
                instrument,
            }
        })
        .collect();

    if pattern_notes.is_empty() {
        pattern_notes.insert(1, BTreeMap::new());
    }

    let patterns: Vec<Pattern> = pattern_notes
        .into_iter()
        .enumerate()
        .map(|(p_idx, (pat_id, chan_notes))| {
            let name = pattern_names
                .get(&pat_id)
                .cloned()
                .unwrap_or_else(|| format!("Pattern {pat_id}"));
            let mut pat = Pattern::new(
                pat_id,
                name,
                CHANNEL_PALETTE[p_idx % CHANNEL_PALETTE.len()],
                16,
            );
            for ch in &channels {
                pat.steps.push((ch.id, vec![Step::default(); 16]));
                let chan_idx = (ch.id - 1) as usize;
                let notes = chan_notes.get(&chan_idx).cloned().unwrap_or_default();
                pat.notes.push((ch.id, notes));
            }
            pat
        })
        .collect();

    let tracks: Vec<Track> = channels
        .iter()
        .map(|ch| Track {
            name: ch.name.clone(),
            color: ch.color,
            mixer_bus: ch.mixer_bus,
            muted: false,
            solo: false,
            armed: false,
        })
        .collect();

    let clips: Vec<PlaylistClip> = patterns
        .iter()
        .enumerate()
        .map(|(i, pat)| PlaylistClip {
            id: i as u32 + 1,
            track_index: 0,
            start_tick: (i as u32) * bar_ticks,
            length_ticks: pat.length_ticks(ppq).max(bar_ticks),
            kind: ClipKind::Pattern { pattern_id: pat.id },
            muted: false,
        })
        .collect();

    let resolved_title = title
        .or(version)
        .unwrap_or_else(|| "Imported Project".to_string());

    Ok(Project {
        title: resolved_title,
        bpm,
        ppq,
        swing: 0.0,
        transport_mode: if clips.is_empty() {
            TransportMode::Pattern
        } else {
            TransportMode::Song
        },
        snap: SnapMode::Step,
        channels,
        patterns,
        tracks,
        clips,
        mixer_buses: Project::default_mixer_buses(),
        markers: Vec::new(),
        notes: String::new(),
    })
}

/// Extracts metadata and state summary from a `.fst` preset byte stream.
pub fn import_fst_bytes(bytes: &[u8]) -> Result<FstPresetInfo, FlpError> {
    let doc = parse_flp_events(bytes)?;
    let mut info = FstPresetInfo {
        format: doc.header.format,
        version: None,
        channel_name: None,
        plugin_name: None,
        channel_type: None,
        color: None,
        mixer_bus: None,
        plugin_state_len: 0,
    };

    for event in &doc.events {
        match (event.id, &event.value) {
            (21, FlpValue::Byte(ct)) => info.channel_type = Some(*ct),
            (70, FlpValue::Word(bus)) => {
                info.mixer_bus = Some(usize::from(*bus).min(MAX_INSERT_BUSES));
            }
            (155, FlpValue::Dword(bus)) => {
                if (*bus as usize) <= MAX_INSERT_BUSES {
                    info.mixer_bus = Some(*bus as usize);
                }
            }
            (128, FlpValue::Dword(bbggrr)) => info.color = Some(ColorRgba::from_bbggrr(*bbggrr)),
            (192, FlpValue::Bytes(raw)) => {
                let s = decode_fl_string(raw);
                if !s.is_empty() && info.channel_name.is_none() {
                    info.channel_name = Some(s);
                }
            }
            (203, FlpValue::Bytes(raw)) => {
                let s = decode_fl_string(raw);
                if !s.is_empty() {
                    info.channel_name = Some(s);
                }
            }
            (199, FlpValue::Bytes(raw)) => {
                let s = decode_fl_string(raw);
                if !s.is_empty() {
                    info.version = Some(s);
                }
            }
            (201, FlpValue::Bytes(raw)) => {
                let s = decode_fl_string(raw);
                if !s.is_empty() {
                    info.plugin_name = Some(s);
                }
            }
            (213, FlpValue::Bytes(raw)) => {
                info.plugin_state_len = raw.len();
            }
            _ => {}
        }
    }

    Ok(info)
}

fn decode_note_records(payload: &[u8], header_format: i16) -> Vec<(usize, Note)> {
    let record_size = if header_format == 16 {
        if payload.len().is_multiple_of(20) || !payload.len().is_multiple_of(24) {
            20
        } else {
            24
        }
    } else if payload.len().is_multiple_of(24) {
        24
    } else if payload.len().is_multiple_of(20) {
        20
    } else {
        24
    };

    let mut out = Vec::with_capacity(payload.len() / record_size);
    for rec in payload.chunks_exact(record_size) {
        let start_tick = u32::from_le_bytes([rec[0], rec[1], rec[2], rec[3]]);
        let flags = u16::from_le_bytes([rec[4], rec[5]]);
        let chan = usize::from(u16::from_le_bytes([rec[6], rec[7]]));
        let duration_ticks = u32::from_le_bytes([rec[8], rec[9], rec[10], rec[11]]);
        let raw_pitch = u32::from_le_bytes([rec[12], rec[13], rec[14], rec[15]]);
        let pitch = raw_pitch.min(127) as u8;
        let pan = rec[16];
        let velocity = rec[17].min(127);
        let mod_x = rec[18];
        let mod_y = rec[19];

        let (color_group, release) = if record_size == 24 {
            let group = u16::from_le_bytes([rec[20], rec[21]]);
            ((group & 0x0F) as u8, rec[23])
        } else {
            (0, 64)
        };

        let slide = (flags & 0x0010) != 0;

        out.push((
            chan,
            Note {
                start_tick,
                duration_ticks,
                pitch,
                velocity,
                pan,
                mod_x,
                mod_y,
                release,
                slide,
                color_group,
            },
        ));
    }
    out
}

fn infer_instrument(plugin_name: Option<&str>, channel_type: Option<u8>) -> InstrumentConfig {
    if let Some(name) = plugin_name {
        let lower = name.to_ascii_lowercase();
        if lower.contains("fpc") || lower.contains("drum") {
            return InstrumentConfig::DrumKit(DrumKitConfig::default());
        }
        if lower.contains("sytrus") || lower.contains("dx10") || lower.contains("fm") {
            return InstrumentConfig::FmSynth(FmSynthConfig::default());
        }
        if lower.contains("sampler") || lower.contains("directwave") {
            return InstrumentConfig::Sampler(SamplerConfig::default());
        }
    }
    match channel_type {
        Some(0) | Some(4) => InstrumentConfig::Sampler(SamplerConfig::default()),
        _ => InstrumentConfig::ThreeXOsc(ThreeXOscConfig::default()),
    }
}

fn decode_fl_string(raw: &[u8]) -> String {
    let is_utf16le = raw.len() >= 4
        && raw.len().is_multiple_of(2)
        && raw[0] != 0
        && raw[1] == 0
        && {
            let pairs = raw.len() / 2;
            let odd_zeros = raw
                .as_chunks::<2>()
                .0
                .iter()
                .filter(|pair| pair[1] == 0 && pair[0] != 0)
                .count();
            odd_zeros * 2 > pairs
        };

    if is_utf16le {
        let units: Vec<u16> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .take_while(|&u| u != 0)
            .collect();
        return String::from_utf16_lossy(&units).trim().to_string();
    }

    let trimmed = raw
        .iter()
        .copied()
        .take_while(|&b| b != 0)
        .collect::<Vec<u8>>();
    String::from_utf8_lossy(&trimmed).trim().to_string()
}

/// Color palette extracted from an FL Studio `.flstheme` INI file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlStudioTheme {
    pub text: ColorRgba,
    pub text_color: ColorRgba,
    pub selected: ColorRgba,
    pub highlight: ColorRgba,
    pub mute: ColorRgba,
    pub option: ColorRgba,
    pub back_color: ColorRgba,
    pub step_even: ColorRgba,
    pub step_odd: ColorRgba,
    pub pr_grid_back: ColorRgba,
    pub pl_grid_back: ColorRgba,
    pub ee_grid_back: ColorRgba,
    pub meter: [ColorRgba; 6],
    pub wave_colors: [ColorRgba; 6],
    pub note_colors: [ColorRgba; 16],
    pub light_mode: bool,
    pub raw_colors: Vec<(String, ColorRgba)>,
}

impl Default for FlStudioTheme {
    fn default() -> Self {
        Self {
            text: ColorRgba::from_rgb(0xF5, 0xF0, 0xF6),
            text_color: ColorRgba::from_rgb(0xF5, 0xF0, 0xF6),
            selected: ColorRgba::from_rgb(0xCE, 0x79, 0xFF),
            highlight: ColorRgba::from_rgb(0xCE, 0x79, 0xFF),
            mute: ColorRgba::from_rgb(0xA0, 0x98, 0xB2),
            option: ColorRgba::from_rgb(0xFF, 0xE2, 0xD0),
            back_color: ColorRgba::from_rgb(0x13, 0x12, 0x1A),
            step_even: ColorRgba::from_rgb(0x1C, 0x1A, 0x26),
            step_odd: ColorRgba::from_rgb(0x26, 0x23, 0x33),
            pr_grid_back: ColorRgba::from_rgb(0x0B, 0x0A, 0x10),
            pl_grid_back: ColorRgba::from_rgb(0x0B, 0x0A, 0x10),
            ee_grid_back: ColorRgba::from_rgb(0x0B, 0x0A, 0x10),
            meter: [
                ColorRgba::from_rgb(0x4A, 0xDE, 0x9C),
                ColorRgba::from_rgb(0x8B, 0xE0, 0x6E),
                ColorRgba::from_rgb(0xD4, 0xD8, 0x4A),
                ColorRgba::from_rgb(0xF5, 0xB4, 0x3C),
                ColorRgba::from_rgb(0xFF, 0x86, 0x4A),
                ColorRgba::from_rgb(0xFF, 0x4D, 0x6D),
            ],
            wave_colors: [CHANNEL_PALETTE[0]; 6],
            note_colors: [
                CHANNEL_PALETTE[2],
                CHANNEL_PALETTE[4],
                CHANNEL_PALETTE[1],
                CHANNEL_PALETTE[5],
                CHANNEL_PALETTE[0],
                CHANNEL_PALETTE[3],
                CHANNEL_PALETTE[6],
                CHANNEL_PALETTE[7],
                CHANNEL_PALETTE[2],
                CHANNEL_PALETTE[4],
                CHANNEL_PALETTE[1],
                CHANNEL_PALETTE[5],
                CHANNEL_PALETTE[0],
                CHANNEL_PALETTE[3],
                CHANNEL_PALETTE[6],
                CHANNEL_PALETTE[7],
            ],
            light_mode: false,
            raw_colors: Vec::new(),
        }
    }
}

/// Parses an FL Studio `.flstheme` INI file safely, converting signed `int32` colors
/// via `ColorRgba::from_argb_i32`. Non-integer / metadata lines are ignored without panics.
pub fn parse_flstheme_ini(ini: &str) -> FlStudioTheme {
    let mut theme = FlStudioTheme::default();

    for raw_line in ini.lines() {
        let line = raw_line.trim();
        if line.is_empty()
            || line.starts_with(';')
            || line.starts_with('#')
            || line.starts_with('[')
        {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();

        let Ok(int_val) = val.parse::<i32>() else {
            continue;
        };

        if key.eq_ignore_ascii_case("Lightmode") {
            theme.light_mode = int_val != 0;
            continue;
        }
        if matches_non_color_key(key) {
            continue;
        }

        let color = ColorRgba::from_argb_i32(int_val);
        theme.raw_colors.push((key.to_string(), color));

        match key {
            "TextColor" => theme.text_color = color,
            "Selected" => theme.selected = color,
            "Highlight" => theme.highlight = color,
            "Mute" => theme.mute = color,
            "Option" => theme.option = color,
            "BackColor" => theme.back_color = color,
            "StepEven" => theme.step_even = color,
            "StepOdd" => theme.step_odd = color,
            "PRGridback" => theme.pr_grid_back = color,
            "PLGridback" => theme.pl_grid_back = color,
            "EEGridback" => theme.ee_grid_back = color,
            _ => {
                if let Some(rest) = key.strip_prefix("Meter") {
                    if let Ok(idx) = rest.parse::<usize>() {
                        if idx < theme.meter.len() {
                            theme.meter[idx] = color;
                        }
                    }
                } else if let Some(rest) = key.strip_prefix("WaveClr") {
                    if let Ok(idx) = rest.parse::<usize>() {
                        if idx < theme.wave_colors.len() {
                            theme.wave_colors[idx] = color;
                        }
                    }
                } else if let Some(rest) = key.strip_prefix("NoteColor") {
                    if let Ok(idx) = rest.parse::<usize>() {
                        if idx < theme.note_colors.len() {
                            theme.note_colors[idx] = color;
                        }
                    }
                }
            }
        }
    }

    theme.text = theme.text_color;
    theme
}

fn matches_non_color_key(key: &str) -> bool {
    matches!(
        key,
        "Hue"
            | "Saturation"
            | "Lightness"
            | "Contrast"
            | "Text"
            | "OverrideClips"
            | "PRGridCustom"
            | "PRGridContrast"
            | "PLGridCustom"
            | "PLGridContrast"
            | "EEGridCustom"
            | "EEGridContrast"
            | "BackMode"
    ) || key.starts_with("WaveSpc")
}
