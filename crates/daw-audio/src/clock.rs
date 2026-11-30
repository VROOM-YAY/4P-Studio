//! Sample-accurate transport clock supporting Pattern loop length, Song loop regions, and FL-style swing.

use daw_core::TransportMode;

/// Sample-accurate transport clock tracking tick/step/swing timing across Pattern and Song modes.
#[derive(Debug, Clone, Copy)]
pub struct TransportClock {
    pub sample_rate: u32,
    pub bpm: f32,
    pub ppq: u16,
    pub swing: f32,
    pub mode: TransportMode,
    pub pattern_length_ticks: u32,
    pub song_length_ticks: u32,
    pub loop_enabled: bool,
    pub loop_start_tick: u32,
    pub loop_end_tick: u32,
    pub sample_pos: u64,
    pub playing: bool,
    pub(crate) single_pass: bool,
    tick_pos: f64,
    continuous_ticks: f64,
    tracked_sample_pos: u64,
    wrapped_just_now: bool,
}

/// Output of advancing the transport clock over a contiguous loop-free sample segment.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SegmentAdvance {
    pub frames: usize,
    /// Start of tick window to scan for triggers (equals `loop_start` on a wrap sample).
    pub scan_start: f64,
    /// Playhead tick at sample 0 of this segment (normally `== scan_start`, slightly above after a wrap).
    pub t0: f64,
    /// End of tick window (`t0 + frames * dt`, clamped to loop/song end).
    pub scan_end: f64,
    /// Continuous monotonic tick at sample 0 of this segment.
    pub cont_start: f64,
    /// Ticks per sample for this segment.
    pub dt: f64,
    pub stopped_at_end: bool,
}

impl TransportClock {
    pub fn new(sample_rate: u32, bpm: f32, ppq: u16) -> Self {
        let ppq = ppq.max(1);
        let default_pat_len = u32::from(ppq) * 4;
        Self {
            sample_rate: sample_rate.max(1),
            bpm: sanitize_bpm(bpm),
            ppq,
            swing: 0.0,
            mode: TransportMode::Pattern,
            pattern_length_ticks: default_pat_len,
            song_length_ticks: default_pat_len * 4,
            loop_enabled: true,
            loop_start_tick: 0,
            loop_end_tick: 0,
            sample_pos: 0,
            playing: false,
            single_pass: false,
            tick_pos: 0.0,
            continuous_ticks: 0.0,
            tracked_sample_pos: 0,
            wrapped_just_now: false,
        }
    }

    #[inline]
    pub fn set_bpm(&mut self, bpm: f32) {
        self.bpm = sanitize_bpm(bpm);
    }

    #[inline]
    pub fn set_swing(&mut self, swing: f32) {
        self.swing = if swing.is_finite() {
            swing.clamp(0.0, 1.0)
        } else {
            0.0
        };
    }

    #[inline]
    pub fn ticks_per_sample(&self) -> f64 {
        (f64::from(sanitize_bpm(self.bpm)) / 60.0) * f64::from(self.ppq.max(1))
            / f64::from(self.sample_rate.max(1))
    }

    /// Number of ticks per 16th-note step (`ppq / 4`, minimum 1).
    #[inline]
    pub fn step_ticks(&self) -> f64 {
        (f64::from(self.ppq.max(1)) / 4.0).max(1.0)
    }

    /// Computes the exact tick position of `step_idx`, applying FL-style swing delay to odd 16th steps.
    #[inline]
    pub fn swing_step_tick(&self, step_idx: usize) -> f64 {
        let step_ticks = self.step_ticks();
        if step_idx % 2 == 1 {
            let swing = if self.swing.is_finite() {
                self.swing.clamp(0.0, 1.0)
            } else {
                0.0
            };
            (step_idx as f64 + 0.5 * f64::from(swing)) * step_ticks
        } else {
            (step_idx as f64) * step_ticks
        }
    }

    /// Active `(start_tick, end_tick)` loop boundaries for the current `TransportMode`.
    #[inline]
    pub fn active_loop_bounds(&self) -> (f64, f64) {
        match self.mode {
            TransportMode::Pattern => {
                let end = f64::from(self.pattern_length_ticks.max(1));
                (0.0, end)
            }
            TransportMode::Song => {
                if self.loop_end_tick > self.loop_start_tick {
                    (
                        f64::from(self.loop_start_tick),
                        f64::from(self.loop_end_tick),
                    )
                } else {
                    (0.0, f64::from(self.song_length_ticks.max(1)))
                }
            }
        }
    }

    /// Current playhead position in ticks.
    #[inline]
    pub fn playhead_ticks(&self) -> f64 {
        if self.sample_pos != self.tracked_sample_pos {
            self.sample_pos as f64 * self.ticks_per_sample()
        } else {
            self.tick_pos
        }
    }

    #[inline]
    pub fn continuous_ticks(&self) -> f64 {
        self.continuous_ticks
    }

    /// Seeks the transport to `ticks` and keeps `sample_pos` synchronized.
    pub fn seek_ticks(&mut self, ticks: f64) {
        let clamped = if ticks.is_finite() {
            ticks.max(0.0)
        } else {
            0.0
        };
        self.tick_pos = clamped;
        let tps = self.ticks_per_sample();
        let sample = if tps > 0.0 {
            (clamped / tps).round().max(0.0) as u64
        } else {
            0
        };
        self.sample_pos = sample;
        self.tracked_sample_pos = sample;
        self.wrapped_just_now = false;
    }

    pub fn sync_lengths(&mut self, pattern_length_ticks: u32, song_length_ticks: u32) {
        self.pattern_length_ticks = pattern_length_ticks.max(1);
        self.song_length_ticks = song_length_ticks.max(1);
        if self.mode == TransportMode::Pattern && self.tick_pos >= f64::from(self.pattern_length_ticks) {
            self.tick_pos = self.tick_pos.rem_euclid(f64::from(self.pattern_length_ticks));
            self.wrapped_just_now = false;
        }
    }

    /// Advances the clock over up to `max_frames` without crossing a loop or song-end boundary.
    pub(crate) fn advance_segment(&mut self, max_frames: usize) -> Option<SegmentAdvance> {
        if !self.playing || max_frames == 0 {
            return None;
        }
        // Reconcile if caller mutated `sample_pos` directly.
        if self.sample_pos != self.tracked_sample_pos {
            self.tick_pos = self.sample_pos as f64 * self.ticks_per_sample();
            self.tracked_sample_pos = self.sample_pos;
            self.wrapped_just_now = false;
        }

        let dt = self.ticks_per_sample();
        if dt <= 0.0 || !dt.is_finite() {
            return None;
        }

        let cont_start = self.continuous_ticks;

        if self.single_pass || (self.mode == TransportMode::Song && !self.loop_enabled) {
            let pass_end = match self.mode {
                TransportMode::Pattern => f64::from(self.pattern_length_ticks.max(1)),
                TransportMode::Song => f64::from(self.song_length_ticks.max(1)),
            };
            if self.tick_pos >= pass_end {
                self.playing = false;
                return None;
            }
            let samples_left = (((pass_end - self.tick_pos) / dt).ceil() as usize).max(1);
            let frames = max_frames.min(samples_left);
            let t0 = self.tick_pos;
            let t_end = (t0 + frames as f64 * dt).min(pass_end);
            self.tick_pos = t_end;
            self.continuous_ticks += frames as f64 * dt;
            self.sample_pos = self.sample_pos.wrapping_add(frames as u64);
            self.tracked_sample_pos = self.sample_pos;
            self.wrapped_just_now = false;
            let stopped_at_end = self.tick_pos >= pass_end - 1e-9;
            if stopped_at_end {
                self.playing = false;
            }
            return Some(SegmentAdvance {
                frames,
                scan_start: t0,
                t0,
                scan_end: t_end,
                cont_start,
                dt,
                stopped_at_end,
            });
        }

        let (loop_start, loop_end) = self.active_loop_bounds();
        let loop_span = (loop_end - loop_start).max(1.0);

        let mut scan_start = if self.wrapped_just_now {
            self.wrapped_just_now = false;
            loop_start
        } else {
            self.tick_pos
        };

        if self.tick_pos >= loop_end {
            let overshoot = (self.tick_pos - loop_end).rem_euclid(loop_span);
            self.tick_pos = loop_start + overshoot;
            scan_start = loop_start;
        }

        let t0 = self.tick_pos;
        let samples_until_wrap = ((loop_end - t0) / dt).floor() as usize;

        if samples_until_wrap >= 1 {
            let frames = max_frames.min(samples_until_wrap);
            let t_end = (t0 + frames as f64 * dt).min(loop_end);
            self.tick_pos = t_end;
            self.continuous_ticks += frames as f64 * dt;
            self.sample_pos = self.sample_pos.wrapping_add(frames as u64);
            self.tracked_sample_pos = self.sample_pos;
            Some(SegmentAdvance {
                frames,
                scan_start,
                t0,
                scan_end: t_end,
                cont_start,
                dt,
                stopped_at_end: false,
            })
        } else {
            // This 1 sample crosses `loop_end` and wraps into the next loop pass.
            let next_t = t0 + dt;
            let overshoot = (next_t - loop_end).max(0.0).rem_euclid(loop_span);
            self.tick_pos = loop_start + overshoot;
            self.wrapped_just_now = true;
            self.continuous_ticks += dt;
            self.sample_pos = self.sample_pos.wrapping_add(1);
            self.tracked_sample_pos = self.sample_pos;
            Some(SegmentAdvance {
                frames: 1,
                scan_start,
                t0,
                scan_end: loop_end,
                cont_start,
                dt,
                stopped_at_end: false,
            })
        }
    }
}

#[inline]
pub(crate) fn sanitize_bpm(bpm: f32) -> f32 {
    if bpm.is_finite() {
        bpm.clamp(20.0, 400.0)
    } else {
        120.0
    }
}
