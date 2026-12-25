//! The sync algorithm: continuous offset+drift tracking.
//!
//! Two recordings of one room differ by an unknown offset (different
//! ingest pipelines) and a slow drift (different encoder clocks). A
//! single static shift — the `MAutoAlign` model — aligns them at one
//! instant and nowhere else. Instead, this tracks the alignment as a
//! clock problem (the ACES/Kalman offset-and-skew formulation):
//!
//! 1. **Acquire.** On a 30 s buffer from each feed (what the daemon
//!    keeps in RAM), GCC-PHAT over the speech band searches ±30 s around
//!    the PDT-predicted lag (0 in wall coordinates). If that fails, a
//!    full-length envelope correlation supplies the prediction and the
//!    search repeats around it. SCOT weighting is the consensus check.
//! 2. **Track.** Every hop, the state `[offset, skew]` is predicted to
//!    the window centre, a GCC-PHAT measurement is taken in a narrow
//!    gate around the prediction (sub-sample by sinc refinement of the
//!    continuous correlation), and a Kalman update weighted by the
//!    measurement's plain correlation folds it in. Outliers are gated;
//!    six rejects in a row trigger re-acquisition. The plain correlation
//!    at the tracked lag doubles as the same-feed detector: ~1.0 while
//!    both broadcasts carry the identical feed, dropping when each
//!    streamer switches to their own mic while the lag line continues.
//! 3. **Report.** A robust line fit over accepted measurements gives
//!    offset-at-0 and drift for humans; the per-window filtered state
//!    gives `offset(t)` for machines. To *play* B synced onto A, warp
//!    B by that offset(t) — a time-varying delay plus resampling by the
//!    skew ([`warp_pcm`]) — indefinitely, which a static shift cannot do.
//!
//! Cost: one window's measurement is a few FFTs of ≤262144 points plus
//! the refinement search — milliseconds, against hop intervals of
//! seconds. The tracker runs orders of magnitude faster than real time,
//! which is what makes it seamless on a live 30 s ring buffer: between
//! measurements the *prediction* carries the current offset.

use std::borrow::Cow;
use std::sync::LazyLock;

use serde::Deserialize;
use serde::Serialize;

use crate::capture::SAMPLE_RATE;
use crate::capture::load_manifest;
use crate::dsp;
use crate::dsp::Weighting;
use crate::playlist::StreamManifest;

const SR: f64 = SAMPLE_RATE as f64;

/// Tunables for [`analyze_pair`].
#[derive(Clone, Copy, Debug)]
pub struct Params {
    /// Tracking window length, seconds.
    pub window_secs: f64,
    /// Hop between window centres, seconds.
    pub hop_secs: f64,
    /// Tracking search half-width around the prediction, seconds.
    pub search_secs: f64,
    /// Acquisition buffer length, seconds (the daemon's RAM ring: 30 s).
    pub acquisition_secs: f64,
    /// Acquisition search half-width around the PDT prediction, seconds.
    pub range_secs: f64,
    /// GCC band limits, Hz.
    pub band_lo_hz: f64,
    pub band_hi_hz: f64,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            window_secs: 8.0,
            hop_secs: 4.0,
            search_secs: 0.75,
            acquisition_secs: 30.0,
            range_secs: 30.0,
            band_lo_hz: 100.0,
            band_hi_hz: 7_000.0,
        }
    }
}

/// One decoded stream plus the manifest that anchors it in time.
pub struct CapturedAudio {
    pub manifest: StreamManifest,
    /// Mono f32le PCM at [`SAMPLE_RATE`], sample 0 = first captured
    /// audio segment's first sample.
    pub pcm: Vec<f64>,
}

impl CapturedAudio {
    /// Load `<login_dir>/audio.pcm` + `manifest.json`.
    pub fn load(login_dir: &std::path::Path) -> Result<Self, String> {
        let manifest = load_manifest(login_dir)?;
        let bytes = std::fs::read(login_dir.join("audio.pcm"))
            .map_err(|error| format!("{}: {error}", login_dir.display()))?;
        let mut pcm = Vec::with_capacity(bytes.len() / 4);
        for chunk in bytes.as_chunks::<4>().0 {
            pcm.push(f64::from(f32::from_le_bytes(*chunk)));
        }
        Ok(Self { manifest, pcm })
    }

    /// Wall-clock sample offset of sample 0: `(pdt - first_start)` in
    /// samples, or the broadcast-relative start when no PDT exists
    /// (see [`Self::pdt_aligned`]).
    fn wall_offset_samples(&self) -> i64 {
        let first_start_ms = i64::try_from(self.manifest.audio_first_start_ms()).unwrap_or(0);
        let anchor_ms = self.manifest.audio_pdt_ms().map_or(first_start_ms, |pdt| {
            i64::try_from(pdt).unwrap_or(0) - first_start_ms
        });
        (anchor_ms * i64::from(SAMPLE_RATE)) / 1000
    }

    fn pdt_aligned(&self) -> bool {
        self.manifest.audio_pdt_ms().is_some()
    }

    /// Broadcast-relative time (seconds) of PCM sample `index`.
    fn rel_secs(&self, index: i64) -> f64 {
        let first_start_ms = i64::try_from(self.manifest.audio_first_start_ms()).unwrap_or(0);
        (first_start_ms + index * 1000 / i64::from(SAMPLE_RATE)) as f64 / 1000.0
    }

    /// Slice `len` samples starting at wall-sample `wall_start` (in the
    /// pair-normalised wall coordinates of [`analyze_pair`], where
    /// `offset_norm` has already been applied), zero-padding outside.
    /// Borrows when the slice lies inside the capture, which is nearly always.
    fn wall_slice(&self, offset_norm: i64, wall_start: i64, len: usize) -> Cow<'_, [f64]> {
        let start = wall_start - offset_norm;
        let clamp = |at: i64| at.clamp(0, self.pcm.len() as i64) as usize;
        let inside = &self.pcm[clamp(start)..clamp(start + len as i64)];
        if inside.len() == len {
            return Cow::Borrowed(inside);
        }
        let mut out = vec![0.0; len];
        if !inside.is_empty() {
            let at = (clamp(start) as i64 - start) as usize;
            out[at..at + inside.len()].copy_from_slice(inside);
        }
        Cow::Owned(out)
    }
}

/// One tracked window.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct WindowRow {
    /// Window centre, seconds into A's broadcast-relative timeline.
    pub t_rel_s: f64,
    /// Measured lag at this window (B wall time − A wall time of the
    /// same event), seconds, sub-sample refined.
    pub lag_s: f64,
    /// Plain waveform correlation at the measured lag. ~1.0 on a shared
    /// feed; the room-mix value on split feeds.
    pub corr: f64,
    /// GCC-PHAT peak height (dimensionless).
    pub phat: f64,
    pub rms_a: f64,
    pub rms_b: f64,
    /// Either window overlaps an ad segment: in the timeline, but the
    /// content is not the room, so the window is not fused.
    pub has_ad: bool,
    /// Measurement accepted by the tracker gates (energy, correlation,
    /// innovation) and not an ad window.
    pub usable: bool,
    /// Accepted via the envelope fallback (waveform correlation too low
    /// to fuse — split mics), at ~10 ms precision instead of GCC's
    /// sub-sample.
    pub via_envelope: bool,
    /// Tracker prediction at this centre, seconds.
    pub predicted_lag_s: f64,
    /// Tracker offset after this window's update, seconds: the
    /// continuous `offset(t)` a player applies to B.
    pub filtered_offset_s: f64,
}

/// The result of aligning one pair.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PairReport {
    pub a: String,
    pub b: String,
    /// Both first segments carried a PDT, so wall coordinates are real.
    pub pdt_aligned: bool,
    /// Acquisition lag (B − A) in wall coordinates, seconds.
    pub acquisition_lag_s: f64,
    /// Full-length envelope coarse lag, seconds (fallback sanity check).
    pub coarse_lag_s: f64,
    /// Envelope cosine at the coarse lag.
    pub envelope_corr: f64,
    /// Robust line-fit lag at A broadcast-relative t = 0, seconds.
    pub offset_s: f64,
    /// Robust line-fit drift, parts per million (positive: B runs fast).
    pub drift_ppm: f64,
    /// Median absolute residual of fitted windows, milliseconds.
    pub fit_residual_ms: f64,
    pub inlier_windows: usize,
    pub total_windows: usize,
    /// Median correlation over the first band of usable windows
    /// (first min(120 s, span/4)).
    pub early_corr: f64,
    /// Median correlation over the last band.
    pub late_corr: f64,
    /// First sustained collapse of the rolling-median correlation from
    /// its plateau — the shared-feed → own-feed switch, in A-relative
    /// seconds. `None` when no collapse was found.
    pub transition_t_s: Option<f64>,
    pub windows: Vec<WindowRow>,
}

/// Align `b` onto `a` with the continuous tracker. See module docs.
#[must_use]
pub fn analyze_pair(a: &CapturedAudio, b: &CapturedAudio, params: &Params) -> PairReport {
    let pdt_aligned = a.pdt_aligned() && b.pdt_aligned();
    // Pair-normalised wall offsets: the earlier stream sits at 0.
    let raw_a = a.wall_offset_samples();
    let raw_b = b.wall_offset_samples();
    let base = raw_a.min(raw_b);
    let (off_a, off_b) = (raw_a - base, raw_b - base);

    let (env_a, env_b) = placed_envelopes(a, b, off_a, off_b);
    let (coarse_lag_samples, envelope_corr) = coarse_envelope_lag(&env_a, &env_b);

    // Earliest wall centre where a full acquisition buffer fits in A.
    let acq_len = (params.acquisition_secs * SR).round() as i64;
    let first_centre = off_a.max(off_b) + acq_len / 2;
    let mut acquisition: Option<(i64, f64)> = None; // (centre, lag samples)
    for (attempt, pred_lag) in [0.0f64, coarse_lag_samples as f64].iter().enumerate() {
        // The global envelope peak can be spurious (periodic content
        // aligning at the file edge, hundreds of seconds out). Only
        // trust it as a prediction when it leaves a substantial
        // overlap, and demand stronger waveform evidence for it.
        if attempt == 1 && pred_lag.abs() > 600.0 * SR {
            continue;
        }
        let corr_needed = if attempt == 0 { 0.12 } else { 0.25 };
        let tries_end =
            (first_centre + (120.0 * SR) as i64).min(off_a + a.pcm.len() as i64 - acq_len / 2);
        let centres: Vec<i64> = (first_centre..=tries_end)
            .step_by((10.0 * SR) as usize)
            .collect();
        // The earliest centre that locks wins. The first one usually does, so
        // it runs alone; only after it fails are the others tried side by side.
        let (first, rest) = centres.split_at(centres.len().min(1));
        acquisition = std::iter::once(first)
            .chain(rest.chunks(crate::worker_count()))
            .find_map(|batch| {
                let lags = crate::parallel_map(batch, |&centre| {
                    acquire_at(a, b, off_a, off_b, centre, *pred_lag, corr_needed, params)
                });
                batch
                    .iter()
                    .zip(lags)
                    .find_map(|(&centre, lag)| Some((centre, lag?)))
            });
        if acquisition.is_some() {
            break;
        }
    }
    // No acquisition: start the tracker at the PDT prior (lag 0 in
    // wall coords) and let re-acquisition hunt — never at a spurious
    // global envelope peak hundreds of seconds out.
    let (acq_centre, acq_lag) = acquisition.unwrap_or((first_centre, 0.0));

    let mut tracker = Tracker::new(acq_centre as f64, acq_lag);
    let windows = track_windows(
        a,
        b,
        off_a,
        off_b,
        &env_a,
        &env_b,
        &mut tracker,
        acq_centre,
        params,
    );

    // The reporting line fit uses GCC points only when there are
    // enough of them: sub-sample precise, and immune to envelope
    // reacquisition jumps (a lag step at a feed switch is a second
    // segment, not drift). Envelope points still maintain lock.
    let mut points: Vec<(f64, f64)> = windows
        .iter()
        .filter(|window| window.usable && !window.via_envelope)
        .map(|window| (window.t_rel_s, window.lag_s))
        .collect();
    if points.len() < 10 {
        points = windows
            .iter()
            .filter(|window| window.usable)
            .map(|window| (window.t_rel_s, window.lag_s))
            .collect();
    }
    let (offset_s, slope_s_per_s, residual_ms, inliers) = robust_line_fit(&points);

    let series: Vec<(f64, f64)> = windows
        .iter()
        .filter(|window| window.usable)
        .map(|window| (window.t_rel_s, window.corr))
        .collect();
    let (early_corr, late_corr, transition_t_s) = correlation_bands(&series);

    PairReport {
        a: a.manifest.login.clone(),
        b: b.manifest.login.clone(),
        pdt_aligned,
        acquisition_lag_s: acq_lag / SR,
        coarse_lag_s: coarse_lag_samples as f64 / SR,
        envelope_corr,
        offset_s,
        drift_ppm: slope_s_per_s * 1e6,
        fit_residual_ms: residual_ms,
        inlier_windows: inliers,
        total_windows: windows.len(),
        early_corr,
        late_corr,
        transition_t_s,
        windows,
    }
}

/// Continuous `[offset, skew]` Kalman state, offset in samples at time
/// `t` (wall samples), skew in samples per sample (≈ ppm · 1e-6).
struct Tracker {
    t: f64,
    offset: f64,
    skew: f64,
    /// Covariance [[p00, p01], [p01, p11]].
    p00: f64,
    p01: f64,
    p11: f64,
}

impl Tracker {
    fn new(t: f64, offset: f64) -> Self {
        Self {
            t,
            offset,
            skew: 0.0,
            // ±3 samples on acquisition, ±30 ppm on skew: honest doubt.
            p00: 9.0,
            p01: 0.0,
            p11: (30e-6) * (30e-6),
        }
    }

    /// Advance the state to time `t` (forward in the tracking loop).
    fn predict_to(&mut self, t: f64) {
        // White acceleration noise density (skew random walk) for Q.
        const QA: f64 = 1e-18;
        let dt = t - self.t;
        if dt == 0.0 {
            return;
        }
        self.offset += self.skew * dt;
        // F = [[1, dt], [0, 1]]; P = F P Fᵀ + Q.
        let adt = dt.abs();
        let q00 = QA * adt * adt * adt / 3.0;
        let q01 = QA * adt * adt / 2.0 * dt.signum();
        let q11 = QA * adt;
        let p00 = self.p00 + 2.0 * dt * self.p01 + dt * dt * self.p11 + q00;
        let p01 = self.p01 + dt * self.p11 + q01;
        self.p00 = p00;
        self.p01 = p01;
        self.p11 += q11;
        self.t = t;
    }

    /// Fuse a lag measurement (samples) with variance `var`.
    /// Returns the innovation.
    fn update(&mut self, measurement: f64, var: f64) -> f64 {
        let innovation = measurement - self.offset;
        let gain = self.p00 / (self.p00 + var);
        let gain_skew = self.p01 / (self.p00 + var);
        self.offset += gain * innovation;
        self.skew += gain_skew * innovation;
        let (old_p00, old_p01) = (self.p00, self.p01);
        self.p00 = (1.0 - gain) * old_p00;
        self.p01 = (1.0 - gain) * old_p01;
        self.p11 -= gain_skew * old_p01;
        self.p11 = self.p11.max(0.0);
        innovation
    }

    /// Innovation standard deviation for gating: sqrt(P00 + var).
    fn innovation_sd(&self, var: f64) -> f64 {
        (self.p00.max(0.0) + var).sqrt()
    }
}

/// One acquisition attempt: GCC-PHAT on an `acquisition_secs` A-slice
/// against a B-slice centred at the same wall time plus `pred_lag`,
/// searching ±`range_secs`. Returns the wall lag in samples when the plain
/// correlation there exceeds `min_corr`.
#[allow(clippy::too_many_arguments)] // signals + offsets + search + gate
fn acquire_at(
    a: &CapturedAudio,
    b: &CapturedAudio,
    off_a: i64,
    off_b: i64,
    centre: i64,
    pred_lag: f64,
    min_corr: f64,
    params: &Params,
) -> Option<f64> {
    let acq_len = (params.acquisition_secs * SR).round() as usize;
    let range = (params.range_secs * SR).round() as i64;
    let a_start = centre - (acq_len as i64) / 2;
    let slice_a = a.wall_slice(off_a, a_start, acq_len);
    if dsp::rms(&slice_a) <= 2e-4 {
        return None;
    }
    let b_start = a_start + pred_lag.round() as i64 - range;
    let slice_b = b.wall_slice(off_b, b_start, acq_len + 2 * range as usize);
    if dsp::rms(&slice_b) <= 2e-4 {
        return None;
    }
    // SCOT consensus: a second weighting must land near the PHAT lag,
    // or the acquisition is treated as unproven (caller retries).
    let slice_lag = dsp::gcc_consensus(
        &slice_a,
        &slice_b,
        range,
        range,
        (params.band_lo_hz, params.band_hi_hz),
        SR,
        32.0,
        |lag| dsp::normalized_corr_at(&slice_a, &slice_b, lag.round() as i64) > min_corr,
    )?;
    Some(pred_lag + (slice_lag - range as f64))
}

/// Stage 2: sequential GCC-PHAT measurements fused by the tracker.
#[allow(clippy::too_many_arguments)]
fn track_windows(
    a: &CapturedAudio,
    b: &CapturedAudio,
    off_a: i64,
    off_b: i64,
    env_a: &[f64],
    env_b: &[f64],
    tracker: &mut Tracker,
    acq_centre: i64,
    params: &Params,
) -> Vec<WindowRow> {
    let window_len = (params.window_secs * SR).round().max(1.0) as usize;
    let hop = (params.hop_secs * SR).round().max(1.0) as i64;
    let search = (params.search_secs * SR).round() as i64;
    let a_end_wall = off_a + a.pcm.len() as i64;

    // First centre on the hop grid at or after acquisition.
    let mut centre = off_a + (window_len as i64) / 2;
    while centre < acq_centre {
        centre += hop;
    }

    let mut windows = Vec::new();
    let (mut decimate_a, mut decimate_b) = (Decimator::default(), Decimator::default());
    let mut rejects = 0usize;
    let mut windows_since_reacquire = usize::MAX;
    while centre + (window_len as i64) / 2 <= a_end_wall {
        windows_since_reacquire = windows_since_reacquire.saturating_add(1);
        tracker.predict_to(centre as f64);
        let predicted = tracker.offset;
        let start_wall = centre - (window_len as i64) / 2;
        let slice_a = a.wall_slice(off_a, start_wall, window_len);
        let base_b_start = start_wall + predicted.round() as i64;
        let slice_b = b.wall_slice(off_b, base_b_start, window_len);
        let rms_a = dsp::rms(&slice_a);
        let rms_b = dsp::rms(&slice_b);

        let rel_a_start_ms = (a.rel_secs(start_wall - off_a) * 1000.0) as u64;
        let rel_a_end_ms = (a.rel_secs(start_wall - off_a + window_len as i64) * 1000.0) as u64;
        let other_start_ms = (b.rel_secs(base_b_start - off_b) * 1000.0) as u64;
        let other_end_ms = (b.rel_secs(base_b_start - off_b + window_len as i64) * 1000.0) as u64;
        let has_ad = a.manifest.audio_covers_ad(rel_a_start_ms, rel_a_end_ms)
            || b.manifest.audio_covers_ad(other_start_ms, other_end_ms);

        let loud_enough = rms_a > 2e-4 && rms_b > 2e-4;
        let (mut lag_s, mut corr, mut phat) = (predicted / SR, 0.0, 0.0);
        let mut accepted = false;
        let mut via_envelope = false;
        if loud_enough {
            // Measure at 8 kHz: decimated slices halve the FFT size
            // (~4x less correlation work) with no relevant precision
            // loss — the sinc refinement still lands at microseconds,
            // and speech/music sync lives below 3.8 kHz anyway. The
            // 16 kHz path remains for acquisition.
            let (offset_frac8, peak) = dsp::gcc_weighted(
                decimate_a.run(&slice_a),
                decimate_b.run(&slice_b),
                0,
                search / 2,
                Weighting::PhAT,
                Some((params.band_lo_hz, params.band_hi_hz.min(3_800.0))),
                SR / 2.0,
                true,
            );
            let total_lag = predicted.round() + offset_frac8 * 2.0;
            let b_slice = b.wall_slice(off_b, start_wall + total_lag.round() as i64, window_len);
            corr = dsp::normalized_corr_at(&slice_a, &b_slice, 0);
            lag_s = total_lag / SR;
            phat = peak;
            // Measurement sigma: a clean shared feed pins the lag to a
            // fraction of a sample; a low-correlation room mix is
            // honestly less certain (but still sub-millisecond).
            let sigma = 0.3 + 3.0 * (1.0 - corr.clamp(0.0, 1.0));
            let var = sigma * sigma;
            let innovation = total_lag - predicted;
            let gate = (6.0 * tracker.innovation_sd(var)).max(0.05 * SR);
            if !has_ad && corr > 0.08 && innovation.abs() <= gate {
                tracker.update(total_lag, var);
                accepted = true;
                rejects = 0;
            } else if !has_ad {
                rejects += 1;
            }
        }
        // Envelope fallback: split mics decorrelate the waveform but
        // not the room rhythm. A trailing 30 s envelope window (ending
        // at this window's end — causal, no lookahead) still measures
        // the lag to ~10 ms, fused with honest variance. This is what
        // keeps lock through a same-feed → own-feed split.
        if !accepted && loud_enough && !has_ad {
            let end_wall = centre + (window_len as i64) / 2;
            if let Some((lag_env, env_corr, env_margin)) =
                envelope_lag(env_a, env_b, end_wall, predicted, (2.0 * SR) as i64)
                && env_margin > 0.08
                && env_corr > 0.45
            {
                // Honest variance: 10 ms at full correlation, worse as
                // the envelope peak weakens.
                let sigma_env = ENV_BLOCK as f64 * (0.6 / env_corr.max(0.2));
                let var_env = sigma_env * sigma_env;
                let innovation = lag_env - predicted;
                let gate = (6.0 * tracker.innovation_sd(var_env)).max(SR);
                if innovation.abs() <= gate {
                    tracker.update(lag_env, var_env);
                    accepted = true;
                    via_envelope = true;
                    rejects = 0;
                    lag_s = lag_env / SR;
                    let b_slice =
                        b.wall_slice(off_b, start_wall + lag_env.round() as i64, window_len);
                    corr = dsp::normalized_corr_at(&slice_a, &b_slice, 0);
                }
            }
        }
        if rejects >= 6 && loud_enough && !has_ad && windows_since_reacquire >= 10 {
            // Lost lock (a jump, a long ad stretch in one feed, a
            // restart): re-acquire widely around the prediction —
            // envelope first (works post-split where waveform
            // correlation is ~0), waveform GCC second. Cooldown of
            // 10 windows between attempts: a wide search that keeps
            // failing must not be retried every window.
            windows_since_reacquire = 0;
            let end_wall = centre + (window_len as i64) / 2;
            let range_samples = (params.range_secs * SR).round() as i64;
            if let Some((lag_env, env_corr, env_margin)) =
                envelope_lag(env_a, env_b, end_wall, predicted, range_samples)
                && env_corr > 0.55
                && env_margin > 0.15
                && ((lag_env - predicted).abs() <= 2.0 * SR || env_corr > 0.65)
            {
                *tracker = Tracker::new(centre as f64, lag_env);
                // Envelope precision is ~10 ms: seed the covariance
                // honestly so following envelope measurements gain.
                tracker.p00 = (ENV_BLOCK as f64) * (ENV_BLOCK as f64);
                accepted = true;
                via_envelope = true;
                lag_s = lag_env / SR;
                rejects = 0;
                let b_slice = b.wall_slice(off_b, start_wall + lag_env.round() as i64, window_len);
                corr = dsp::normalized_corr_at(&slice_a, &b_slice, 0);
            } else if let Some(lag) =
                acquire_at(a, b, off_a, off_b, centre, predicted, 0.35, params)
            {
                *tracker = Tracker::new(centre as f64, lag);
                lag_s = lag / SR;
                rejects = 0;
            }
        }
        windows.push(WindowRow {
            t_rel_s: a.rel_secs(centre - off_a),
            lag_s,
            corr,
            phat,
            rms_a,
            rms_b,
            has_ad,
            usable: accepted,
            via_envelope,
            predicted_lag_s: predicted / SR,
            filtered_offset_s: tracker.offset / SR,
        });
        centre += hop;
    }
    windows
}

/// Envelope block size shared by the coarse search and the fallback
/// measurements: 160 samples = 10 ms at 16 kHz.
const ENV_BLOCK: usize = 160;

/// Demeaned log-RMS envelopes of both streams placed on the common
/// (pair-normalised) wall timeline, zero outside each stream's support.
fn placed_envelopes(
    a: &CapturedAudio,
    b: &CapturedAudio,
    off_a: i64,
    off_b: i64,
) -> (Vec<f64>, Vec<f64>) {
    let env_a = dsp::envelope(&a.pcm, ENV_BLOCK);
    let env_b = dsp::envelope(&b.pcm, ENV_BLOCK);
    let start_a = (off_a / ENV_BLOCK as i64).max(0) as usize;
    let start_b = (off_b / ENV_BLOCK as i64).max(0) as usize;
    let total = (start_a + env_a.len()).max(start_b + env_b.len());
    let mut wall_a = vec![0.0f64; total];
    let mut wall_b = vec![0.0f64; total];
    let demeaned_a = dsp::demeaned(&env_a);
    let demeaned_b = dsp::demeaned(&env_b);
    wall_a[start_a..start_a + demeaned_a.len()].copy_from_slice(&demeaned_a);
    wall_b[start_b..start_b + demeaned_b.len()].copy_from_slice(&demeaned_b);
    (wall_a, wall_b)
}

/// Envelope coarse lag over the full overlap (acquisition fallback and
/// PDT sanity check), in wall-coordinate samples, plus its cosine.
fn coarse_envelope_lag(wall_a: &[f64], wall_b: &[f64]) -> (i64, f64) {
    let (first, values) = dsp::xcorr(wall_a, wall_b);
    let (lag_blocks, _) = dsp::peak_in_range(&values, first, 0, i64::MAX / 2);
    let lag_blocks = lag_blocks.round() as i64;
    let corr = dsp::normalized_corr_at(wall_a, wall_b, lag_blocks);
    (lag_blocks * ENV_BLOCK as i64, corr)
}

const DECIMATE_RADIUS: usize = 8;
const DECIMATE_TAPS: usize = 2 * DECIMATE_RADIUS;

/// Kaiser lowpass for [`decimate2`]: cutoff at half the input Nyquist,
/// DC-normalised.
static DECIMATE_KERNEL: LazyLock<[f64; DECIMATE_TAPS]> = LazyLock::new(|| {
    const BETA: f64 = 8.0;
    let mut kernel = [0.0f64; DECIMATE_TAPS];
    for (slot, weight) in kernel.iter_mut().enumerate() {
        let d = slot as f64 - DECIMATE_RADIUS as f64;
        *weight = dsp::sinc(d / 2.0) * dsp::kaiser(d / DECIMATE_RADIUS as f64, BETA);
    }
    let sum: f64 = kernel.iter().sum();
    kernel.map(|weight| weight / sum)
});

/// Decimate-by-2 through [`DECIMATE_KERNEL`], reading zeros outside the
/// slice: the tracking GCC measurement runs at 8 kHz instead of 16 kHz for
/// ~4x less FFT work. Owns its buffers, so a track allocates them once.
///
/// Output `i` is `sum_j kernel[j] * slice[2i + j - RADIUS]`. Splitting the
/// input into its even and odd samples makes every tap a contiguous run over
/// `i`, so the loop computes several outputs per instruction.
#[derive(Default)]
struct Decimator {
    even: Vec<f64>,
    odd: Vec<f64>,
    out: Vec<f64>,
}

impl Decimator {
    fn run(&mut self, slice: &[f64]) -> &[f64] {
        const PAD: usize = DECIMATE_RADIUS / 2;
        const PHASE_TAPS: usize = DECIMATE_TAPS / 2;
        let len = slice.len().div_ceil(2);
        let end = PAD + len;
        for phase in [&mut self.even, &mut self.odd] {
            phase.resize(end + PAD, 0.0);
            phase[..PAD].fill(0.0);
            phase[end..].fill(0.0);
        }
        let (pairs, last) = slice.as_chunks::<2>();
        let phases = self.even[PAD..].iter_mut().zip(&mut self.odd[PAD..]);
        for ((even, odd), pair) in phases.zip(pairs) {
            *even = pair[0];
            *odd = pair[1];
        }
        if let [last] = last {
            self.even[end - 1] = *last;
            self.odd[end - 1] = 0.0;
        }
        let kernel = &*DECIMATE_KERNEL;
        self.out.resize(len, 0.0);
        for ((slot, even), odd) in self
            .out
            .iter_mut()
            .zip(self.even.array_windows::<PHASE_TAPS>())
            .zip(self.odd.array_windows::<PHASE_TAPS>())
        {
            let mut sum = 0.0;
            for tap in 0..PHASE_TAPS {
                sum += kernel[2 * tap] * even[tap] + kernel[2 * tap + 1] * odd[tap];
            }
            *slot = sum;
        }
        &self.out
    }
}

/// Envelope lag measurement around a prediction: trailing 30 s
/// log-RMS envelope segments ending at `end_wall` (causal — no
/// lookahead past the current window end), B searched
/// ±`search_samples` around `pred_lag_samples`. Returns
/// `(lag_samples, env_corr, sidelobe_margin)` with parabolic
/// sub-block refinement.
/// This is the fallback measurement for split feeds, where waveform
/// correlation is ~0 but the shared room rhythm still correlates
/// (0.4–0.8 measured on the real split).
fn envelope_lag(
    env_a: &[f64],
    env_b: &[f64],
    end_wall: i64,
    pred_lag_samples: f64,
    search_samples: i64,
) -> Option<(f64, f64, f64)> {
    const HALF: i64 = 150; // half of the 30 s window at 10 ms blocks
    let block = ENV_BLOCK as i64;
    let end_block = end_wall.div_euclid(block);
    let a_start = end_block - 2 * HALF;
    let pred_blocks = (pred_lag_samples / block as f64).round() as i64;
    let search_blocks = (search_samples / block).max(1);
    let b_start = end_block + pred_blocks - 2 * HALF - search_blocks;
    let take = |env: &[f64], start: i64, len: usize| -> Vec<f64> {
        let mut out = vec![0.0f64; len];
        for (slot, value) in out.iter_mut().enumerate() {
            if let Ok(index) = usize::try_from(start + slot as i64)
                && let Some(&sample) = env.get(index)
            {
                *value = sample;
            }
        }
        out
    };
    let seg_a = take(env_a, a_start, (2 * HALF) as usize);
    let seg_b = take(env_b, b_start, (2 * HALF + 2 * search_blocks) as usize);
    if dsp::rms(&seg_a) == 0.0 || dsp::rms(&seg_b) == 0.0 {
        return None;
    }
    let mut corrs: Vec<f64> = Vec::with_capacity((2 * search_blocks + 1) as usize);
    for lag_block in -search_blocks..=search_blocks {
        corrs.push(dsp::normalized_corr_at(
            &seg_a,
            &seg_b,
            search_blocks + lag_block,
        ));
    }
    let (frac_blocks, peak) = dsp::peak_in_range(&corrs, -search_blocks, 0, search_blocks);
    // Sidelobe margin: best correlation outside ±0.5 s of the peak.
    // Spurious envelope peaks (feeds in different places) score
    // ~0.35-0.45 with no margin over their neighbours; a real shared
    // rhythm stands clear. Callers gate on this.
    let best_index = corrs
        .iter()
        .enumerate()
        .max_by(|(_, x), (_, y)| x.total_cmp(y))
        .map_or(0, |(index, _)| index);
    let best_block = best_index as i64 - search_blocks;
    let second = corrs
        .iter()
        .enumerate()
        .filter(|(index, _)| (*index as i64 - search_blocks - best_block).abs() > 50)
        .map(|(_, value)| *value)
        .fold(f64::NEG_INFINITY, f64::max);
    let margin = peak - second;
    // Peak lag in block units relative to the segment starts, converted
    // back to wall samples: lag = (b_start - a_start + peak) * block,
    // with peak measured from seg_b's start (search offset included).
    let peak_from_b_start = frac_blocks + search_blocks as f64;
    let lag_samples = (b_start - a_start) as f64 * block as f64 + peak_from_b_start * block as f64;
    Some((lag_samples, peak, margin))
}

/// Warp `source` onto reference timeline sample `i`: output sample `i`
/// is `source[i + lag_fn(i)]`, evaluated by a Kaiser-windowed sinc
/// interpolator — the variable-ratio resampler Chrome/WebRTC ship as
/// `SincResampler` (32-tap Kaiser kernel, precomputed sub-sample
/// kernels) and `FFmpeg` ships as libsoxr. This is the right tool for
/// clock-drift correction: the rate change is ~ppm, so pitch moves
/// *with* the rate back to truth, transparently. (WSOLA/OLA tempo
/// stretching — `FFmpeg` `atempo`, `Rubber Band`, `mpv`'s optional
/// rubberband filter — is for perceptible tempo changes without
/// pitch shift; at ppm ratios it only adds comb artifacts.)
/// This is the continuous sync a player applies: time-varying delay
/// plus resampling by the tracked skew, however long the stream runs.
///
/// Discontinuities are the exception: when `lag_fn` jumps (a feed
/// switch repeat/skip), there is no splice at all. The warp servo
/// steers the playback rate (clamped 0.8x-2x, 4 s time constant)
/// until the offset error is absorbed — WSOLA-rendered tempo-stretched
/// catch-up segments — then settles back to sinc micro-correction.
#[must_use]
pub fn warp_pcm(source: &[f64], out_len: usize, lag_fn: impl Fn(f64) -> f64) -> Vec<f64> {
    const RADIUS: i64 = 16; // 32 taps, Chrome's kKernelSize
    const BETA: f64 = 9.0;
    const TAU: f64 = 4.0 * SR; // catch-up servo time constant, samples
    const EXPAND: usize = 512; // WSOLA segment edge expansion, samples
    const PHASES: usize = 1024; // sub-sample kernel table resolution
    // Precompute one normalized kernel per sub-sample phase: tap j
    // reads source[base + j - RADIUS], distance d = frac - (j - RADIUS).
    let mut kernels = vec![[0.0f64; 2 * RADIUS as usize]; PHASES];
    for (phase, kernel) in kernels.iter_mut().enumerate() {
        let frac = phase as f64 / PHASES as f64;
        let mut sum = 0.0f64;
        for (slot, weight) in kernel.iter_mut().enumerate() {
            let d = frac - (slot as i64 - RADIUS) as f64;
            if d.abs() >= RADIUS as f64 {
                *weight = 0.0;
                continue;
            }
            *weight = dsp::sinc(d) * dsp::kaiser(d / RADIUS as f64, BETA);
            sum += *weight;
        }
        if sum.abs() > 1e-12 {
            for weight in kernel.iter_mut() {
                *weight /= sum;
            }
        }
    }
    let sinc_at = |at: f64| -> f64 {
        let base = at.floor() as i64;
        let frac = at - base as f64;
        let phase = ((frac * PHASES as f64) as usize).min(PHASES - 1);
        let kernel = &kernels[phase];
        // Interior: every tap is in range and the kernel is normalised.
        if let Some(taps) = usize::try_from(base - RADIUS)
            .ok()
            .and_then(|first| source.get(first..first + kernel.len()))
        {
            return dsp::dot(kernel, taps);
        }
        let mut sum = 0.0f64;
        let mut weight_sum = 0.0f64;
        for (slot, &weight) in kernel.iter().enumerate() {
            let k = base + slot as i64 - RADIUS;
            if k < 0 || (k as usize) >= source.len() {
                continue;
            }
            sum += weight * source[k as usize];
            weight_sum += weight;
        }
        if weight_sum.abs() > 1e-12 {
            sum / weight_sum
        } else {
            0.0
        }
    };
    // Servo trajectory: the actual source position tracks the desired
    // one (i + lag) with rate steering, never a jump. Rate is clamped
    // to [0.8, 2.0]; the error decays with a 4 s time constant, so a
    // 2 s feed-switch jump starts at 1.5x and settles smoothly, and
    // ppm drift rides at rate ~1 - drift with a few samples of
    // steady-state error. Where |rate - 1| is more than a whisper,
    // the segment is WSOLA-rendered (tempo without pitch shift);
    // elsewhere the Kaiser sinc above is exact and transparent.
    let mut pos: Vec<f64> = Vec::with_capacity(out_len);
    let mut rate: Vec<f64> = Vec::with_capacity(out_len);
    let mut p = lag_fn(0.0);
    for index in 0..out_len {
        let desired = index as f64 + lag_fn(index as f64);
        if index == 0 {
            p = desired;
        }
        let err = desired - p;
        let r = (1.0 + err / TAU).clamp(0.8, 2.0);
        pos.push(p);
        rate.push(r);
        p += r;
    }
    // Base render: Kaiser sinc everywhere.
    let mut out = vec![0.0f64; out_len];
    let chunk = out_len.div_ceil(crate::worker_count()).max(1);
    std::thread::scope(|scope| {
        for (out, pos) in out.chunks_mut(chunk).zip(pos.chunks(chunk)) {
            let sinc_at = &sinc_at;
            scope.spawn(move || {
                for (slot, &at) in out.iter_mut().zip(pos) {
                    *slot = sinc_at(at);
                }
            });
        }
    });
    // Catch-up segments (|rate-1| > 0.2%): WSOLA-render, expanded by
    // 512 samples each side and equal-power crossfaded with the sinc
    // render at both edges so the mode switch itself is inaudible.
    let mut index = 0usize;
    while index < out_len {
        if (rate[index] - 1.0).abs() <= 0.002 {
            index += 1;
            continue;
        }
        let mut end = index + 1;
        while end < out_len && (rate[end] - 1.0).abs() > 0.002 {
            end += 1;
        }
        let a = index.saturating_sub(EXPAND);
        let b = (end + EXPAND).min(out_len);
        let rendered = render_wsola(source, &pos, a, b);
        for j in a..b {
            let blend = if j < index {
                // fade in over [a, index + EXPAND]
                ((j - a) as f64 + 0.5) / (index + EXPAND - a) as f64
            } else if j >= end {
                1.0 - ((j - end) as f64 + 0.5) / (b - end) as f64
            } else {
                1.0
            }
            .clamp(0.0, 1.0);
            if blend <= 0.0 {
                continue;
            }
            let angle = blend * std::f64::consts::FRAC_PI_2;
            out[j] = angle.cos() * out[j] + angle.sin() * rendered[j - a];
        }
        index = end;
    }
    out
}

/// WSOLA time-stretch render of `source` over output `[start, end)`,
/// following the servo positions `pos` (source position per output
/// sample). Parameters follow Chromium's `AudioRendererAlgorithm`
/// (as ported in mpv's `scaletempo2`): 16 ms Hann window, 50%
/// overlap, ±20 ms similarity search against the previous frame's
/// overlap content, overlap-added and normalised by the accumulated
/// window weight. (`FFmpeg`'s `atempo` was the alternative: same
/// family, but a 64 ms window, FFT-based alignment per fragment,
/// and LGPL — heavier and license-encumbered for this tree.)
fn render_wsola(source: &[f64], pos: &[f64], start: usize, end: usize) -> Vec<f64> {
    const WINDOW: usize = 256; // 16 ms at 16 kHz (Chrome/mpv: 12 ms)
    const HOP: usize = 128; // 50% overlap, as in scaletempo2
    const CORR_LEN: usize = 128; // overlap region length
    const SEARCH: i64 = 320; // ±20 ms search interval
    let seg_len = end - start;
    let mut accum = vec![0.0f64; seg_len + WINDOW];
    let mut weight = vec![0.0f64; seg_len + WINDOW];
    let hann: Vec<f64> = (0..WINDOW)
        .map(|i| 0.5 * (1.0 - (2.0 * std::f64::consts::PI * i as f64 / WINDOW as f64).cos()))
        .collect();
    let mut prev_src: Option<i64> = None;
    let mut frame = 0usize;
    while frame * HOP < seg_len {
        let out_at = start + frame * HOP;
        let nominal = pos[out_at].round() as i64;
        let chosen = prev_src.map_or(nominal, |prev| {
            // Best continuation of the previous frame's overlap:
            // candidate's first CORR_LEN samples should resemble
            // the previous frame's samples at +HOP.
            let overlap = |at: i64| -> Option<&[f64]> {
                let at = usize::try_from(at).ok()?;
                source.get(at..at + CORR_LEN)
            };
            let previous = overlap(prev + HOP as i64);
            let e_prev = previous.map_or(0.0, |previous| dsp::dot(previous, previous));
            let score = |cand: i64| -> f64 {
                let (Some(previous), Some(candidate)) = (previous, overlap(cand)) else {
                    return f64::NEG_INFINITY;
                };
                let e_cand = dsp::dot(candidate, candidate);
                if e_prev == 0.0 || e_cand == 0.0 {
                    f64::NEG_INFINITY
                } else {
                    dsp::dot(previous, candidate) / (e_prev * e_cand).sqrt()
                }
            };
            let (mut best, mut best_score) = (nominal, f64::NEG_INFINITY);
            for delta in (-SEARCH..=SEARCH).step_by(4) {
                let value = score(nominal + delta);
                if value > best_score {
                    best_score = value;
                    best = nominal + delta;
                }
            }
            for delta in -4..=4 {
                let value = score(best + delta);
                if value > best_score {
                    best_score = value;
                    best += delta;
                }
            }
            best
        });
        for (slot, &window) in hann.iter().enumerate() {
            let src = chosen + slot as i64;
            if let Ok(src_index) = usize::try_from(src)
                && let Some(&sample) = source.get(src_index)
            {
                accum[frame * HOP + slot] += window * sample;
                weight[frame * HOP + slot] += window;
            }
        }
        prev_src = Some(chosen);
        frame += 1;
    }
    (0..seg_len)
        .map(|i| {
            if weight[i].abs() > 1e-9 {
                accum[i] / weight[i]
            } else {
                0.0
            }
        })
        .collect()
}

/// Early/late correlation medians and the transition time.
fn correlation_bands(series: &[(f64, f64)]) -> (f64, f64, Option<f64>) {
    if series.is_empty() {
        return (0.0, 0.0, None);
    }
    let first_t = series.first().map_or(0.0, |row| row.0);
    let last_t = series.last().map_or(0.0, |row| row.0);
    let band = (120.0f64).min(((last_t - first_t) / 4.0).max(0.0));
    let early = median_of_band(series, f64::NEG_INFINITY, first_t + band);
    let late = median_of_band(series, last_t - band, f64::INFINITY);
    (early, late, detect_transition(series))
}

fn median_of_band(rows: &[(f64, f64)], lo: f64, hi: f64) -> f64 {
    let mut values: Vec<f64> = rows
        .iter()
        .filter(|row| row.0 >= lo && row.0 < hi)
        .map(|row| row.1)
        .collect();
    median(&mut values)
}

fn median(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f64::total_cmp);
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        values[mid]
    } else {
        values[mid - 1].midpoint(values[mid])
    }
}

/// Segmented robust line fit for the human summary. A feed switch
/// steps the lag (a second segment, same slope, new intercept), so a
/// single global line is the wrong model. Drift comes from the median
/// of *local* slopes (pairs 20-120 s apart; jump-crossing pairs are
/// rare outliers), the offset from the earliest points, then least
/// squares refines over inliers of that first segment. Returns
/// `(offset_at_t0, slope, median_abs_residual_ms, inliers)` describing
/// the first segment; later segments are lag steps the tracker and
/// warp servo handle, not drift.
fn robust_line_fit(points: &[(f64, f64)]) -> (f64, f64, f64, usize) {
    if points.is_empty() {
        return (0.0, 0.0, 0.0, 0);
    }
    if points.len() < 3 {
        let offset = median(&mut points.iter().map(|point| point.1).collect::<Vec<_>>());
        return (offset, 0.0, 0.0, points.len());
    }
    let mut pts: Vec<(f64, f64)> = points.to_vec();
    pts.sort_by(|x, y| x.0.total_cmp(&y.0));
    // Local slopes: pairs 20-120 s apart (hop is 4 s, so these are
    // 5-30 windows apart — long enough to average GCC jitter, short
    // enough to stay inside a segment except at the jump itself).
    let mut slopes: Vec<f64> = Vec::new();
    for (index, left) in pts.iter().enumerate() {
        for right in &pts[index + 1..] {
            let dt = right.0 - left.0;
            if dt > 120.0 {
                break;
            }
            if dt >= 20.0 {
                slopes.push((right.1 - left.1) / dt);
            }
        }
    }
    if slopes.is_empty() {
        for (index, left) in pts.iter().enumerate() {
            for right in &pts[index + 1..] {
                let dt = right.0 - left.0;
                if dt != 0.0 {
                    slopes.push((right.1 - left.1) / dt);
                }
            }
        }
    }
    let drift_seed = median(&mut slopes);
    // Offset seed from the earliest points (the first segment).
    let first_n = (pts.len() / 6).clamp(5, pts.len());
    let intercept_seed = median(
        &mut pts[..first_n]
            .iter()
            .map(|point| point.1 - drift_seed * point.0)
            .collect::<Vec<_>>(),
    );
    // Inliers of the first-segment line, least-squares refined twice.
    let (mut offset, mut slope) = (intercept_seed, drift_seed);
    let mut inliers: Vec<(f64, f64)> = Vec::new();
    for _ in 0..2 {
        inliers = pts
            .iter()
            .filter(|point| (point.1 - (offset + slope * point.0)).abs() <= 0.02)
            .copied()
            .collect();
        if inliers.len() < 3 {
            break;
        }
        (offset, slope) = least_squares(&inliers);
    }
    if inliers.len() < 3 {
        // No coherent first segment: fall back to the global median line.
        let offset = median(
            &mut pts
                .iter()
                .map(|point| point.1 - drift_seed * point.0)
                .collect::<Vec<_>>(),
        );
        let mut residuals: Vec<f64> = pts
            .iter()
            .map(|point| (point.1 - (offset + drift_seed * point.0)).abs())
            .collect();
        return (offset, drift_seed, median(&mut residuals) * 1000.0, 0);
    }
    let mut residuals: Vec<f64> = inliers
        .iter()
        .map(|point| (point.1 - (offset + slope * point.0)).abs())
        .collect();
    let residual_ms = median(&mut residuals) * 1000.0;
    (offset, slope, residual_ms, inliers.len())
}

fn least_squares(points: &[(f64, f64)]) -> (f64, f64) {
    let n = points.len() as f64;
    let mean_t = points.iter().map(|point| point.0).sum::<f64>() / n;
    let mean_y = points.iter().map(|point| point.1).sum::<f64>() / n;
    let mut cov = 0.0;
    let mut var_t = 0.0;
    for &(t, y) in points {
        cov += (t - mean_t) * (y - mean_y);
        var_t += (t - mean_t) * (t - mean_t);
    }
    let slope = if var_t == 0.0 { 0.0 } else { cov / var_t };
    (mean_y - slope * mean_t, slope)
}

/// First sustained collapse of rolling-median correlation below its
/// plateau (shared feed → own feeds). Plateau = highest rolling
/// median; collapse = below `plateau - max(12% of plateau, 0.12)` for
/// 3 consecutive values. A plateau under 0.5 never was a shared feed,
/// so no transition is reported for always-split pairs.
fn detect_transition(rows: &[(f64, f64)]) -> Option<f64> {
    const SMOOTH: usize = 5;
    const SUSTAIN: usize = 3;
    if rows.len() < SMOOTH + SUSTAIN {
        return None;
    }
    let mut rolling: Vec<f64> = Vec::with_capacity(rows.len());
    for index in 0..rows.len() {
        let lo = index + 1 - SMOOTH.min(index + 1);
        let mut values: Vec<f64> = rows[lo..=index].iter().map(|row| row.1).collect();
        rolling.push(median(&mut values));
    }
    let plateau = rolling.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if !plateau.is_finite() || plateau < 0.5 {
        return None;
    }
    let threshold = plateau - (0.18 * plateau).max(0.12);
    for (index, &value) in rolling.iter().enumerate().skip(SMOOTH) {
        if value < threshold
            && rolling
                .iter()
                .skip(index)
                .take(SUSTAIN)
                .all(|next| *next < threshold)
        {
            return Some(rows[index].0);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playlist::Segment;
    use crate::playlist::TrackManifest;

    fn manifest(login: &str, pdt_ms: u64) -> StreamManifest {
        StreamManifest {
            login: login.to_owned(),
            user_id: "1".to_owned(),
            stream_id: "2".to_owned(),
            created_at: "2026-12-14T19:57:24Z".to_owned(),
            created_ms: crate::playlist::parse_iso8601_millis("2026-12-14T19:57:24Z").unwrap_or(0),
            captured_at_ms: 0,
            audio: Some(TrackManifest {
                variant: "audio_only".to_owned(),
                playlist_url: "https://example/index-dvr.m3u8".to_owned(),
                segments: vec![Segment {
                    sequence: 0,
                    start_ms: 0,
                    duration_ms: 900_000,
                    pdt_ms: Some(pdt_ms),
                    uri: "https://example/0.ts".to_owned(),
                    file: None,
                    map_uri: None,
                    map_file: None,
                    is_ad: false,
                    discontinuity_before: false,
                }],
            }),
            video: None,
        }
    }

    /// Band-limited, amplitude-modulated noise: fractional-sample shifts
    /// stay correlated (raw white noise does not) and the envelope
    /// carries burst rhythm for the coarse stage.
    fn noise(len: usize, seed: u64) -> Vec<f64> {
        fn step(state: &mut u64) -> f64 {
            *state ^= *state << 13;
            *state ^= *state >> 7;
            *state ^= *state << 17;
            (*state % 20001) as f64 / 10000.0 - 1.0
        }
        let mut state = seed.max(1);
        let mut signal: Vec<f64> = (0..len).map(|_| step(&mut state)).collect();
        for _ in 0..8 {
            let mut smoothed = signal.clone();
            for index in 1..len.saturating_sub(1) {
                smoothed[index] =
                    0.25 * signal[index - 1] + 0.5 * signal[index] + 0.25 * signal[index + 1];
            }
            signal = smoothed;
        }
        let block = (SAMPLE_RATE / 4) as usize;
        let mut level = 1.0f64;
        for (index, value) in signal.iter_mut().enumerate() {
            if index % block == 0 {
                let pick = (step(&mut state) * 10000.0) as i64 % 4;
                level = [0.15, 0.5, 1.0, 0.75][pick.unsigned_abs() as usize % 4];
            }
            *value *= level;
        }
        signal
    }

    /// `b[n] = a[n - lag(n)]` by linear interpolation; `lag_fn` in
    /// samples as a function of seconds.
    fn drifted(a: &[f64], lag_fn: impl Fn(f64) -> f64) -> Vec<f64> {
        (0..a.len())
            .map(|index| {
                let source = index as f64 - lag_fn(index as f64 / SR);
                let base = source.floor();
                let frac = source - base;
                let at = |i: f64| -> f64 {
                    if i < 0.0 || i >= a.len() as f64 {
                        0.0
                    } else {
                        a[i as usize]
                    }
                };
                at(base) * (1.0 - frac) + at(base + 1.0) * frac
            })
            .collect()
    }

    fn params() -> Params {
        Params {
            window_secs: 8.0,
            hop_secs: 4.0,
            search_secs: 2.0,
            ..Params::default()
        }
    }

    #[test]
    fn decimation_matches_its_definition() {
        // One instance throughout: a longer slice must leave nothing behind.
        let mut decimator = Decimator::default();
        for len in [101usize, 100, 17, 16, 7, 2, 1, 0, 33] {
            let signal = noise(len, 5);
            let got = decimator.run(&signal);
            assert_eq!(got.len(), len.div_ceil(2));
            for (index, value) in got.iter().enumerate() {
                let want: f64 = DECIMATE_KERNEL
                    .iter()
                    .enumerate()
                    .filter_map(|(tap, weight)| {
                        let at = (2 * index + tap).checked_sub(DECIMATE_RADIUS)?;
                        Some(weight * signal.get(at)?)
                    })
                    .sum();
                assert!((value - want).abs() < 1e-12, "len {len} index {index}");
            }
        }
    }

    #[test]
    fn wall_slices_are_zero_padded_outside_the_capture() {
        let audio = CapturedAudio {
            manifest: manifest("a", 0),
            pcm: vec![1.0, 2.0, 3.0],
        };
        assert_eq!(&*audio.wall_slice(10, 10, 2), &[1.0, 2.0]);
        assert_eq!(&*audio.wall_slice(10, 9, 5), &[0.0, 1.0, 2.0, 3.0, 0.0]);
        assert_eq!(&*audio.wall_slice(10, 0, 2), &[0.0, 0.0]);
        assert_eq!(&*audio.wall_slice(10, 20, 2), &[0.0, 0.0]);
    }

    #[test]
    fn tracker_recovers_offset_and_continuous_drift() {
        // 150 s shared room. B's PDT is 10 s after A's (broadcasts
        // started 10 s apart); B's content additionally lags 2.5 s in
        // wall time and drifts +20 ppm. Wall lag = 12.5 s at t=0.
        let a_pcm = noise(150 * SAMPLE_RATE as usize, 97);
        let b_pcm = drifted(&a_pcm, |t| 2.5 * SR + t * 20e-6 * SR);
        let base = 1_797_278_244_000u64;
        let a = CapturedAudio {
            manifest: manifest("a", base),
            pcm: a_pcm,
        };
        let b = CapturedAudio {
            manifest: manifest("b", base + 10_000),
            pcm: b_pcm,
        };
        let report = analyze_pair(&a, &b, &params());
        assert!(
            (report.offset_s - 12.5).abs() < 0.05,
            "offset {} acq {} coarse {}",
            report.offset_s,
            report.acquisition_lag_s,
            report.coarse_lag_s
        );
        assert!(
            (report.drift_ppm - 20.0).abs() < 8.0,
            "line drift {} ppm",
            report.drift_ppm
        );
        assert!(
            report.fit_residual_ms < 5.0,
            "residual {}",
            report.fit_residual_ms
        );
        assert!(
            report.transition_t_s.is_none(),
            "identical feeds never transition"
        );
        assert!(report.early_corr > 0.5, "early corr {}", report.early_corr);
        // Continuous filtered offset at the end reflects the drift:
        // ~12.5 s + 20 ppm · 146 s ≈ +2.9 ms over the start.
        let first = report.windows.first().expect("windows");
        let last = report.windows.last().expect("windows");
        assert!(
            (last.filtered_offset_s - first.filtered_offset_s - 0.0029).abs() < 0.002,
            "filtered drift {} -> {}",
            first.filtered_offset_s,
            last.filtered_offset_s
        );
    }

    #[test]
    fn tracker_detects_the_shared_to_split_transition() {
        // 240 s. First 120 s: identical feed (lag +0.3 s). After: B's
        // own mic — same bursts lowpassed, plus an independent signal.
        let len = 240 * SAMPLE_RATE as usize;
        let a_pcm = noise(len, 101);
        let shared = drifted(&a_pcm, |_| 0.3 * SR);
        let other = noise(len, 103);
        let mut lowpassed = 0.0f64;
        let b_pcm: Vec<f64> = (0..len)
            .map(|index| {
                let t = index as f64 / SR;
                if t < 120.0 {
                    shared[index]
                } else {
                    lowpassed += 0.2 * (shared[index] - lowpassed);
                    lowpassed * 2.0 + other[index] * 0.8
                }
            })
            .collect();
        let base = 1_797_278_244_000u64;
        let a = CapturedAudio {
            manifest: manifest("a", base),
            pcm: a_pcm,
        };
        let b = CapturedAudio {
            manifest: manifest("b", base),
            pcm: b_pcm,
        };
        let report = analyze_pair(&a, &b, &params());
        assert!(
            (report.offset_s - 0.3).abs() < 0.05,
            "offset {}",
            report.offset_s
        );
        let transition = report.transition_t_s.expect("transition");
        assert!(
            (110.0..145.0).contains(&transition),
            "transition at {transition} s"
        );
        assert!(report.early_corr > 0.6, "early {}", report.early_corr);
        assert!(
            report.late_corr < report.early_corr - 0.15,
            "late {} early {}",
            report.late_corr,
            report.early_corr
        );
    }

    #[test]
    fn warp_removes_a_drifting_offset() {
        // B lags 1.25 s and drifts +30 ppm. After tracking and warping
        // B onto A's timeline with offset(t), the residual lag at
        // sampled windows is a couple of samples — the continuous
        // correction a static shift cannot give.
        let len = 150 * SAMPLE_RATE as usize;
        let a_pcm = noise(len, 163);
        let b_pcm = drifted(&a_pcm, |t| 1.25 * SR + t * 30e-6 * SR);
        let base = 1_797_278_244_000u64;
        let a = CapturedAudio {
            manifest: manifest("a", base),
            pcm: a_pcm.clone(),
        };
        let b = CapturedAudio {
            manifest: manifest("b", base),
            pcm: b_pcm,
        };
        let report = analyze_pair(&a, &b, &params());
        let offsets: Vec<(f64, f64)> = report
            .windows
            .iter()
            .filter(|window| window.usable)
            .map(|window| (window.t_rel_s, window.filtered_offset_s * SR))
            .collect();
        let lag_fn = |sample: f64| -> f64 {
            let t = sample / SR;
            if offsets.is_empty() {
                return 0.0;
            }
            if t <= offsets[0].0 {
                return offsets[0].1;
            }
            for pair in offsets.windows(2) {
                if t >= pair[0].0 && t <= pair[1].0 {
                    let span = pair[1].0 - pair[0].0;
                    let frac = if span == 0.0 {
                        0.0
                    } else {
                        (t - pair[0].0) / span
                    };
                    return pair[0].1 + frac * (pair[1].1 - pair[0].1);
                }
            }
            offsets.last().map_or(0.0, |last| last.1)
        };
        let warped = warp_pcm(&b.pcm, a_pcm.len(), lag_fn);
        for centre_s in [30.0f64, 90.0, 140.0] {
            let start = ((centre_s - 4.0) * SR) as usize;
            let width = (8.0 * SR) as usize;
            let (lag, _peak) = dsp::gcc_phat(
                &a_pcm[start..start + width],
                &warped[start..start + width],
                0,
                16_000,
            );
            assert!(
                lag.abs() < 4.0,
                "residual lag after warp at {centre_s}s: {lag} samples"
            );
        }
    }

    #[test]
    fn warp_catches_up_a_lag_jump_by_tempo_not_by_splicing() {
        // Feed switch mid-stream: the lag jumps +2 s at 60 s. No splice:
        // the servo plays catch-up at up to ~1.5x (WSOLA tempo), the
        // offset error decays exponentially (τ = 4 s), and by +40 s the
        // warp is locked onto the post-jump trajectory.
        let len = 110 * SAMPLE_RATE as usize;
        let source = noise(len, 211);
        let jump_at = 60 * SAMPLE_RATE as usize;
        let jump = 2.0 * SR;
        let warped = warp_pcm(&source, len - 40_000, |sample| {
            if sample < jump_at as f64 { 0.0 } else { jump }
        });
        // No click anywhere: every sample-to-sample step stays in
        // family with the signal's natural steps before the jump.
        let diffs: Vec<f64> = warped
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).abs())
            .collect();
        let natural = diffs[..jump_at - 1000]
            .iter()
            .copied()
            .fold(0.0f64, f64::max);
        let worst = diffs[jump_at - 1000..]
            .iter()
            .copied()
            .fold(0.0f64, f64::max);
        assert!(
            worst < 3.0 * natural,
            "catch-up click {worst} vs natural max step {natural}"
        );
        // Mid-catch-up the output is *between* trajectories — proof it
        // tempo-stretched through the gap instead of splicing: at
        // +0.5 s a splice would already match the post-jump trajectory
        // exactly (corr ~1); the servo output matches neither the
        // pre- nor post-jump unstretched content.
        let probe_at = jump_at + (0.5 * SR) as usize;
        let window = &warped[probe_at..probe_at + 8000];
        let corr_post = dsp::normalized_corr_at(
            window,
            &source[probe_at + 32000..probe_at + 32000 + 8000],
            0,
        );
        let corr_pre = dsp::normalized_corr_at(window, &source[probe_at..probe_at + 8000], 0);
        assert!(
            corr_post < 0.5 && corr_pre < 0.5,
            "mid-catch-up matches a trajectory (pre {corr_pre}, post {corr_post})"
        );
        // After catch-up the warp is locked on the post-jump trajectory:
        // residual servo error is ~1.5 samples there (the exponential
        // tail), so assert by GCC lag, not raw correlation.
        let after_at = jump_at + (40.0 * SR) as usize;
        let after = &warped[after_at..after_at + 8000];
        let expect = &source[after_at + 32000..after_at + 32000 + 8000];
        let (residual_lag, _peak) = dsp::gcc_phat(after, expect, 0, 1000);
        assert!(
            residual_lag.abs() < 4.0,
            "post-catch-up residual lag {residual_lag} samples"
        );
        let corr = dsp::normalized_corr_at(after, expect, residual_lag.round() as i64);
        assert!(corr > 0.95, "post-catch-up lock corr at best lag {corr}");
    }

    #[test]
    fn warp_burst_timing_follows_the_servo_through_a_jump() {
        // Event-timing verification (the stretched output itself is
        // never correlated back): bursts at known source positions
        // must land in the output where the servo trajectory predicts
        // — sample-exact before the jump, between trajectories during
        // catch-up, locked after it.
        let len = 115 * SAMPLE_RATE as usize;
        let mut source: Vec<f64> = noise(len, 307).iter().map(|value| value * 0.03).collect();
        let burst = |source: &mut [f64], at: usize| {
            for n in 0..480 {
                let window = 0.5 * (1.0 - (2.0 * std::f64::consts::PI * n as f64 / 480.0).cos());
                let tone = (2.0 * std::f64::consts::PI * 200.0 * n as f64 / SR).sin();
                source[at + n] += 0.8 * window * tone;
            }
        };
        let mut burst_positions: Vec<usize> = Vec::new();
        let mut at = 4000usize;
        while at + 480 < len {
            burst_positions.push(at);
            burst(&mut source, at);
            at += 80_000;
        }
        let jump_at = 60 * SAMPLE_RATE as usize;
        let jump = 2.0 * SR;
        let lag_fn = |sample: f64| {
            if sample < jump_at as f64 { 0.0 } else { jump }
        };
        let out_len = len - 40_000;
        let warped = warp_pcm(&source, out_len, lag_fn);
        // Independent servo simulation: where does the warp expect
        // each source position to land in the output?
        let servo_pos_of = |target: usize| -> usize {
            let mut p = lag_fn(0.0);
            for index in 0..out_len {
                let desired = index as f64 + lag_fn(index as f64);
                if index == 0 {
                    p = desired;
                }
                if p >= target as f64 {
                    return index;
                }
                let r = (1.0 + (desired - p) / (4.0 * SR)).clamp(0.8, 2.0);
                p += r;
            }
            out_len
        };
        // Burst onsets in the output: first 10 ms block over threshold
        // after at least 1 s of quiet.
        let detected: Vec<usize> = {
            let mut found = Vec::new();
            let mut quiet = 0usize;
            for (block, chunk) in warped.chunks(160).enumerate() {
                if dsp::rms(chunk) > 0.15 {
                    if quiet >= 100 {
                        found.push(block * 160);
                    }
                    quiet = 0;
                } else {
                    quiet += 1;
                }
            }
            found
        };
        // (source burst, tolerance): pre-jump, mid-catch-up, post-lock.
        for (source_burst, tolerance) in [
            (884_000usize, 800usize),
            (1_044_000, 3000),
            (1_604_000, 3000),
        ] {
            assert!(burst_positions.contains(&source_burst));
            let expected = servo_pos_of(source_burst);
            let nearest = detected
                .iter()
                .min_by_key(|&&start| start.abs_diff(expected))
                .copied()
                .expect("a burst must land in the output");
            assert!(
                nearest.abs_diff(expected) <= tolerance,
                "burst {source_burst}: landed at {nearest}, servo expects {expected}"
            );
        }
    }

    #[test]
    fn tracker_survives_a_split_with_a_lag_jump() {
        // 240 s: shared feed (lag +0.3 s, +20 ppm drift) for 120 s, then
        // a split to B's own mic with a +0.77 s lag jump. Post-split B
        // is an independent carrier gain-ridden by A's envelope:
        // waveform correlation ~0, envelope correlation ~1 — the real
        // split-mic signature. The tracker must detect the transition,
        // re-lock at the new lag via the envelope, and hold it.
        let len = 240 * SAMPLE_RATE as usize;
        let a_pcm = noise(len, 401);
        let lag_fn = |t: f64| (0.3 + if t >= 120.0 { 0.77 } else { 0.0 } + t * 20e-6) * SR;
        let shared = drifted(&a_pcm, lag_fn);
        // Smoothed envelope of the shared signal (100 ms boxcar of |x|).
        let mut prefix = vec![0.0f64; len + 1];
        for (index, value) in shared.iter().enumerate() {
            prefix[index + 1] = prefix[index] + value.abs();
        }
        let win: i64 = (0.1 * SR) as i64;
        let envelope: Vec<f64> = (0..len)
            .map(|index| {
                let lo = (index as i64 - win / 2).max(0) as usize;
                let hi = ((index as i64 + win / 2).min(len as i64)) as usize;
                (prefix[hi] - prefix[lo]) / (hi - lo) as f64
            })
            .collect();
        let env_mean = envelope.iter().sum::<f64>() / len as f64;
        let other = noise(len, 409);
        let b_pcm: Vec<f64> = (0..len)
            .map(|index| {
                if (index as f64) < 120.0 * SR {
                    shared[index]
                } else {
                    // Re-index other's envelope ride by the shared
                    // signal at the same output position: burst rhythm
                    // is A's, waveform is independent.
                    other[index] * (envelope[index] / env_mean)
                }
            })
            .collect();
        let base = 1_797_278_244_000u64;
        let a = CapturedAudio {
            manifest: manifest("a", base),
            pcm: a_pcm,
        };
        let b = CapturedAudio {
            manifest: manifest("b", base),
            pcm: b_pcm,
        };
        let report = analyze_pair(&a, &b, &params());
        let transition = report.transition_t_s.expect("transition detected");
        // Detection latency is honest: 8 s windows + 5-window rolling
        // median + sustain puts the flag ~20-30 s after the split.
        assert!(
            (110.0..160.0).contains(&transition),
            "transition at {transition} s"
        );
        let median_lag = |lo: f64, hi: f64| -> f64 {
            let mut values: Vec<f64> = report
                .windows
                .iter()
                .filter(|window| window.usable && window.t_rel_s >= lo && window.t_rel_s < hi)
                .map(|window| window.lag_s)
                .collect();
            assert!(!values.is_empty(), "no usable windows in [{lo}, {hi})");
            values.sort_by(f64::total_cmp);
            values[values.len() / 2]
        };
        let usable_fraction = |lo: f64, hi: f64| -> f64 {
            let rows: Vec<_> = report
                .windows
                .iter()
                .filter(|window| window.t_rel_s >= lo && window.t_rel_s < hi)
                .collect();
            let usable = rows.iter().filter(|window| window.usable).count();
            usable as f64 / rows.len().max(1) as f64
        };
        // Lock held before the split at lag 0.3 s (+20 ppm).
        let pre = median_lag(30.0, 90.0);
        assert!((pre - (0.3 + 60.0 * 20e-6)).abs() < 0.03, "pre lag {pre}");
        // And re-locked after the jump at lag 1.07 s, still tracking.
        assert!(
            usable_fraction(150.0, 240.0) > 0.6,
            "post-split usable fraction {}",
            usable_fraction(150.0, 240.0)
        );
        let post = median_lag(180.0, 240.0);
        assert!(
            (post - (1.07 + 210.0 * 20e-6)).abs() < 0.03,
            "post lag {post}"
        );
    }
}
