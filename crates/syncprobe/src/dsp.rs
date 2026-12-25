//! FFT-based correlation primitives.
//!
//! Lag convention, used everywhere: for signals `a` and `b`, lag `d` means
//! `b[n + d] ~= a[n]` — `b` is `a` delayed by `d` samples. (If the same
//! clap lands at `a[1000]` and `b[1030]`, the lag is `+30`.)
//!
//! Two estimators share one FFT correlation:
//!
//! - plain cross-correlation (`xcorr`), for the 100 Hz log-RMS envelopes,
//!   where a full-length search over minutes of audio is one FFT;
//! - GCC-PHAT (`gcc_phat`), which whitens the cross-power spectrum before
//!   the inverse FFT. That is the standard estimator for time-difference
//!   between two microphones in a reverberant room: it discounts the
//!   frequencies where one feed happens to be loud (a close mic on its
//!   own speaker) and keeps the shared structure.
//!
//! Audio is real, so every transform here is a real FFT: a spectrum is the
//! `n / 2 + 1` bins up to Nyquist, and the rest is their mirror image.

use std::cell::RefCell;
use std::f64::consts::PI;
use std::sync::LazyLock;

use realfft::RealFftPlanner;
use realfft::num_complex::Complex;

type C64 = Complex<f64>;

/// One thread's FFT plans and scratch buffers. A measurement needs several
/// multi-megabyte buffers; keeping them in rotation avoids faulting and
/// zeroing fresh pages on every call.
struct Engine {
    planner: RealFftPlanner<f64>,
    scratch: Vec<C64>,
    reals: Vec<Vec<f64>>,
    spectra: Vec<Vec<C64>>,
}

/// Buffers kept per pool. One measurement holds at most four.
const POOL_CAP: usize = 4;

thread_local! {
    static ENGINE: RefCell<Engine> = RefCell::new(Engine {
        planner: RealFftPlanner::new(),
        scratch: Vec::new(),
        reals: Vec::new(),
        spectra: Vec::new(),
    });
}

/// A pooled spectrum with unspecified contents: the caller writes every bin.
fn take_spectrum(bins: usize) -> Vec<C64> {
    let mut buf = ENGINE
        .with_borrow_mut(|engine| engine.spectra.pop())
        .unwrap_or_default();
    buf.resize(bins, C64::default());
    buf
}

fn give_spectrum(buf: Vec<C64>) {
    ENGINE.with_borrow_mut(|engine| {
        if engine.spectra.len() < POOL_CAP {
            engine.spectra.push(buf);
        }
    });
}

fn give_real(buf: Vec<f64>) {
    ENGINE.with_borrow_mut(|engine| {
        if engine.reals.len() < POOL_CAP {
            engine.reals.push(buf);
        }
    });
}

/// Smallest power of two `>= n` (and at least 1).
#[must_use]
pub const fn next_pow2(n: usize) -> usize {
    n.next_power_of_two()
}

/// Half spectrum (`n / 2 + 1` bins) of `signal` zero-padded to `n`.
fn spectrum(signal: &[f64], n: usize) -> Vec<C64> {
    let mut out = take_spectrum(n / 2 + 1);
    ENGINE.with_borrow_mut(|engine| {
        let mut time = engine.reals.pop().unwrap_or_default();
        time.clear();
        time.extend_from_slice(signal);
        time.resize(n, 0.0);
        let plan = engine.planner.plan_fft_forward(n);
        engine
            .scratch
            .resize(plan.get_scratch_len(), C64::default());
        plan.process_with_scratch(&mut time, &mut out, &mut engine.scratch)
            .expect("the buffers are sized from the plan");
        engine.reals.push(time);
    });
    out
}

/// Unscaled inverse of a half spectrum: `n` real samples. Consumes the
/// spectrum, whose buffer the transform uses as workspace.
fn inverse(mut half: Vec<C64>, n: usize) -> Vec<f64> {
    // DC and Nyquist of a real signal have no imaginary part; the transform
    // rejects rounding noise there.
    half[0].im = 0.0;
    half[n / 2].im = 0.0;
    let time = ENGINE.with_borrow_mut(|engine| {
        let mut time = engine.reals.pop().unwrap_or_default();
        time.resize(n, 0.0);
        let plan = engine.planner.plan_fft_inverse(n);
        engine
            .scratch
            .resize(plan.get_scratch_len(), C64::default());
        plan.process_with_scratch(&mut half, &mut time, &mut engine.scratch)
            .expect("the buffers are sized from the plan");
        time
    });
    give_spectrum(half);
    time
}

/// Linear cross-correlation of `a` and `b` at every lag, ascending.
/// Returns `(first_lag, values)` where `values[i]` is the correlation at
/// lag `first_lag + i`, i.e. `sum_n a[n] * b[n + lag]`.
///
/// Lags run `-(a_len - 1) ..= b_len - 1` (a's last sample against b's first
/// at the low end, a's first against b's last at the high end) — note this is
/// *not* symmetric when the signals differ in length.
#[must_use]
pub fn xcorr(a: &[f64], b: &[f64]) -> (i64, Vec<f64>) {
    let n = next_pow2(a.len() + b.len()).max(2);
    let mut cross = spectrum(a, n);
    let fb = spectrum(b, n);
    let scale = 1.0 / n as f64;
    for (x, &y) in cross.iter_mut().zip(&fb) {
        *x = x.conj() * y * scale;
    }
    give_spectrum(fb);
    // Circular order: negative lags live at the tail, positive at the head.
    let circ = inverse(cross, n);
    let mut out = Vec::with_capacity(a.len() + b.len() - 1);
    out.extend_from_slice(&circ[n - (a.len() - 1)..]);
    out.extend_from_slice(&circ[..b.len()]);
    give_real(circ);
    (-(a.len() as i64) + 1, out)
}

/// Cross-spectrum weighting for generalized cross-correlation
/// (Knapp & Carter). `PhAT` divides by the cross-spectrum magnitude —
/// phase only, the most robust in reverb; `Scot` divides by the geometric
/// mean of the two auto-spectra — gentler whitening, better when the
/// feeds' spectra differ a lot (a close mic vs a room mic); `Plain` is
/// ordinary cross-correlation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // Plain is exercised by tests; kept as the unwhitened baseline.
pub enum Weighting {
    PhAT,
    Scot,
    Plain,
}

/// The two half spectra of one GCC measurement.
struct SpectrumPair {
    a: Vec<C64>,
    b: Vec<C64>,
    n: usize,
}

impl SpectrumPair {
    fn new(a: &[f64], b: &[f64]) -> Self {
        let n = next_pow2(a.len() + b.len()).max(2);
        Self {
            a: spectrum(a, n),
            b: spectrum(b, n),
            n,
        }
    }

    /// Whitened cross-spectrum `conj(A)·B / n` under `weighting`, zeroed
    /// outside `band_hz` (and at DC).
    fn whitened(
        &self,
        weighting: Weighting,
        band_hz: Option<(f64, f64)>,
        sample_rate: f64,
    ) -> Vec<C64> {
        let bins = self.n / 2 + 1;
        let hz = |bin: usize| bin as f64 * sample_rate / self.n as f64;
        let (lo, hi) = band_hz.map_or((1, bins), |(lo, hi)| {
            let lo = first_bin(bins, |bin| hz(bin) >= lo).max(1);
            (lo, first_bin(bins, |bin| hz(bin) > hi).max(lo))
        });
        let mut out = take_spectrum(bins);
        out[..lo].fill(C64::default());
        out[hi..].fill(C64::default());
        let scale = 1.0 / self.n as f64;
        let bins = out[lo..hi]
            .iter_mut()
            .zip(self.a[lo..hi].iter().zip(&self.b[lo..hi]));
        // sqrt(x*x + y*y) instead of hypot: magnitudes here are FFT sums of
        // bounded audio (<< 1e150), so overflow is impossible. One loop per
        // weighting keeps each body branch-free enough to vectorize.
        match weighting {
            Weighting::PhAT => {
                for (slot, (&x, &y)) in bins {
                    let r = x.conj() * y;
                    *slot = r * reciprocal(r.norm_sqr().sqrt(), scale);
                }
            }
            Weighting::Scot => {
                for (slot, (&x, &y)) in bins {
                    let magnitude = x.norm_sqr().sqrt() * y.norm_sqr().sqrt();
                    *slot = x.conj() * y * reciprocal(magnitude, scale);
                }
            }
            Weighting::Plain => {
                for (slot, (&x, &y)) in bins {
                    *slot = x.conj() * y * scale;
                }
            }
        }
        out
    }

    fn recycle(self) {
        give_spectrum(self.a);
        give_spectrum(self.b);
    }
}

/// `scale / magnitude`, or zero for an empty bin.
#[inline]
fn reciprocal(magnitude: f64, scale: f64) -> f64 {
    if magnitude == 0.0 {
        0.0
    } else {
        scale / magnitude
    }
}

/// First bin in `0..bins` satisfying the monotonic `predicate`, else `bins`.
fn first_bin(bins: usize, predicate: impl Fn(usize) -> bool) -> usize {
    let (mut lo, mut hi) = (0, bins);
    while lo < hi {
        let mid = lo.midpoint(hi);
        if predicate(mid) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    lo
}

/// A circular correlation read by signed lag, over the linear lags
/// `first ..= last` that two finite signals can produce.
struct CircularCorr {
    values: Vec<f64>,
    first: i64,
    last: i64,
}

impl CircularCorr {
    fn new(half: Vec<C64>, n: usize, a_len: usize, b_len: usize) -> Self {
        Self {
            values: inverse(half, n),
            first: -(a_len as i64) + 1,
            last: b_len as i64 - 1,
        }
    }

    fn at(&self, lag: i64) -> f64 {
        self.values[lag.rem_euclid(self.values.len() as i64) as usize]
    }

    /// Integer argmax within `center ± max_lag`: `(lag, value)`.
    fn peak(&self, center: i64, max_lag: i64) -> (i64, f64) {
        let lo = (center - max_lag).max(self.first);
        let hi = (center + max_lag).min(self.last);
        let n = self.values.len() as i64;
        let mut best = (lo, f64::NEG_INFINITY);
        // The two contiguous runs of the circular array, negative lags first.
        for (from, to, offset) in [(lo, hi.min(-1), n), (lo.max(0), hi, 0)] {
            if from > to {
                continue;
            }
            let run = &self.values[(from + offset) as usize..=(to + offset) as usize];
            for (index, &value) in run.iter().enumerate() {
                if value > best.1 {
                    best = (from + index as i64, value);
                }
            }
        }
        best
    }

    /// `lag` moved to the vertex of the parabola through it and its neighbours.
    fn parabolic(&self, lag: i64) -> f64 {
        if lag <= self.first || lag >= self.last {
            return lag as f64;
        }
        lag as f64 + parabola_vertex(self.at(lag - 1), self.at(lag), self.at(lag + 1))
    }

    fn recycle(self) {
        give_real(self.values);
    }
}

/// Neighbours each side the local interpolator reads.
const INTERP_RADIUS: usize = 160;
const INTERP_TAPS: usize = 2 * INTERP_RADIUS + 1;
/// Chebyshev terms on `lag ± 1`: a band-limited function's coefficients fall
/// as `(π/2)^k / k!` there, so 18 reach rounding noise.
const INTERP_TERMS: usize = 18;
/// Fraction of Nyquist the interpolator needs empty. The Kaiser window's
/// transition must fit in it, which is what makes 160 neighbours enough.
const INTERP_GUARD: f64 = 0.05;

/// Rows mapping the correlation at `lag - R ..= lag + R` to the Chebyshev
/// coefficients of the continuous correlation on `lag ± 1`.
///
/// Sampling theorem: a band-limited function is a sinc sum over its integer
/// samples. With a guard band the sinc may be tapered by a Kaiser window, and
/// then only nearby samples matter (error ~`e^{-π R guard}`, under 1e-10 of
/// the peak). The rows depend on nothing measured, so they are built once.
static INTERP: LazyLock<Vec<[f64; INTERP_TAPS]>> = LazyLock::new(|| {
    let beta = PI * INTERP_RADIUS as f64 * INTERP_GUARD;
    let terms = INTERP_TERMS as f64;
    let mut rows = vec![[0.0; INTERP_TAPS]; INTERP_TERMS];
    for node in 0..INTERP_TERMS {
        let theta = PI * (node as f64 + 0.5) / terms;
        let mut kernel = [0.0; INTERP_TAPS];
        for (tap, weight) in kernel.iter_mut().enumerate() {
            let d = theta.cos() - (tap as f64 - INTERP_RADIUS as f64);
            *weight = sinc(d) * kaiser(d / (INTERP_RADIUS + 1) as f64, beta);
        }
        for (term, row) in rows.iter_mut().enumerate() {
            let norm = if term == 0 { 1.0 } else { 2.0 } / terms;
            let basis = norm * (term as f64 * theta).cos();
            for (slot, &weight) in row.iter_mut().zip(&kernel) {
                *slot += basis * weight;
            }
        }
    }
    rows
});

/// `sin(πx) / πx`.
#[must_use]
pub fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-9 {
        1.0
    } else {
        (PI * x).sin() / (PI * x)
    }
}

/// Kaiser window at `ratio` of its half-width (zero-width beyond 1).
#[must_use]
pub fn kaiser(ratio: f64, beta: f64) -> f64 {
    bessel_i0(beta * (1.0 - ratio * ratio).max(0.0).sqrt()) / bessel_i0(beta)
}

/// Modified Bessel function I₀ by its power series (arguments here are
/// ≤ β ≈ 25, so ~50 terms converge tightly).
fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0f64;
    let mut term = 1.0f64;
    let quarter_x2 = x * x / 4.0;
    for k in 1..96 {
        term *= quarter_x2 / (f64::from(k) * f64::from(k));
        sum += term;
        if term < sum * 1e-16 {
            break;
        }
    }
    sum
}

/// Whether a band leaves the guard [`refine_local`] relies on.
fn has_guard_band(band_hz: Option<(f64, f64)>, sample_rate: f64) -> bool {
    band_hz.is_some_and(|(_, hi)| hi <= sample_rate / 2.0 * (1.0 - INTERP_GUARD))
}

/// Maximize the continuous correlation over `lag ± 1` from the integer-lag
/// values around it. Requires a guard band ([`has_guard_band`]).
fn refine_local(corr: &CircularCorr, lag: i64) -> f64 {
    let mut near = [0.0; INTERP_TAPS];
    for (slot, at) in near.iter_mut().zip(lag - INTERP_RADIUS as i64..) {
        *slot = corr.at(at);
    }
    let mut terms = [0.0; INTERP_TERMS];
    for (term, row) in terms.iter_mut().zip(INTERP.iter()) {
        *term = dot(row, &near);
    }
    golden_section_max(lag, |tau| chebyshev(&terms, tau - lag as f64))
}

/// Clenshaw evaluation of a Chebyshev series at `x` in `[-1, 1]`.
fn chebyshev(terms: &[f64; INTERP_TERMS], x: f64) -> f64 {
    let (mut next, mut after) = (0.0, 0.0);
    for &term in terms[1..].iter().rev() {
        (next, after) = (2.0 * x * next - after + term, next);
    }
    x * next - after + terms[0]
}

/// Continuous (fractional-lag) correlation of a whitened half spectrum: the
/// inverse-DFT definition evaluated at real `τ` — i.e. sinc interpolation of
/// the integer-lag correlation, which is unbiased where parabolic
/// interpolation of the peak is not. Exact for any band, at one pass over the
/// spectrum per call; [`refine_local`] is the cheap route when it applies.
fn continuous_corr(half: &[C64], tau: f64) -> f64 {
    let nyquist = half.len() - 1;
    let step = PI * tau / nyquist as f64;
    let rotation = C64::new(step.cos(), step.sin());
    let mut power = rotation;
    let mut sum = 0.0;
    for (index, &value) in half.iter().enumerate().take(nyquist).skip(1) {
        if index % 4096 == 0 {
            power /= power.norm();
        }
        sum += value.re * power.re - value.im * power.im;
        power *= rotation;
    }
    // Every bin but DC and Nyquist stands for itself and its mirror image.
    2.0 * sum + half[0].re + half[nyquist].re * (PI * tau).cos()
}

/// Maximize `value` over `lag ± 1` by golden-section search.
/// 10 iterations take the bracket from 2 samples to ~0.02 samples —
/// far below audio-sync relevance and half the cost of 20.
fn golden_section_max(lag: i64, value: impl Fn(f64) -> f64) -> f64 {
    let centre = lag as f64;
    let (mut lo, mut hi) = (centre - 1.0, centre + 1.0);
    let inv_phi = (5.0f64.sqrt() - 1.0) / 2.0;
    let mut c = hi - inv_phi * (hi - lo);
    let mut d = lo + inv_phi * (hi - lo);
    let mut fc = value(c);
    let mut fd = value(d);
    for _ in 0..10 {
        if fc > fd {
            hi = d;
            d = c;
            fd = fc;
            c = hi - inv_phi * (hi - lo);
            fc = value(c);
        } else {
            lo = c;
            c = d;
            fc = fd;
            d = lo + inv_phi * (hi - lo);
            fd = value(d);
        }
    }
    lo.midpoint(hi)
}

/// Generalized cross-correlation lag of `b` relative to `a`, searching
/// `center ± max_lag` samples, with `weighting` and an optional band
/// limit in Hz. With `refine`, sub-sample refinement is by continuous
/// maximization of the whitened correlation (sinc interpolation), not a
/// parabola; without it the parabolic estimate is returned (plenty for
/// acquisition and consensus checks).
/// Returns `(lag, peak)`; `peak` is the whitened correlation at the
/// integer peak.
#[must_use]
#[allow(clippy::too_many_arguments)] // signals + search + weighting + band + refinement
pub fn gcc_weighted(
    a: &[f64],
    b: &[f64],
    center: i64,
    max_lag: i64,
    weighting: Weighting,
    band_hz: Option<(f64, f64)>,
    sample_rate: f64,
    refine: bool,
) -> (f64, f64) {
    let pair = SpectrumPair::new(a, b);
    let n = pair.n;
    let half = pair.whitened(weighting, band_hz, sample_rate);
    pair.recycle();
    // The inverse consumes the spectrum, so the exact refinement keeps a copy.
    let exact = (refine && !has_guard_band(band_hz, sample_rate)).then(|| half.clone());
    let corr = CircularCorr::new(half, n, a.len(), b.len());
    let (lag, peak) = corr.peak(center, max_lag);
    let refined = match exact {
        Some(half) => golden_section_max(lag, |tau| continuous_corr(&half, tau)),
        None if refine => refine_local(&corr, lag),
        None => corr.parabolic(lag),
    };
    corr.recycle();
    (refined, peak)
}

/// Parabolic PHAT lag of `b` relative to `a` within `center ± max_lag`, if
/// `plausible` accepts it and SCOT weighting lands within `tolerance` of it.
///
/// Both weightings read one pair of spectra, and the second one — an inverse
/// FFT of its own — only runs for a lag that is worth confirming.
#[must_use]
#[allow(clippy::too_many_arguments)] // signals + search + band + the two checks
pub fn gcc_consensus(
    a: &[f64],
    b: &[f64],
    center: i64,
    max_lag: i64,
    band_hz: (f64, f64),
    sample_rate: f64,
    tolerance: f64,
    plausible: impl FnOnce(f64) -> bool,
) -> Option<f64> {
    let pair = SpectrumPair::new(a, b);
    let lag = |weighting| {
        let half = pair.whitened(weighting, Some(band_hz), sample_rate);
        let corr = CircularCorr::new(half, pair.n, a.len(), b.len());
        let lag = corr.parabolic(corr.peak(center, max_lag).0);
        corr.recycle();
        lag
    };
    let phat = lag(Weighting::PhAT);
    let agreed = plausible(phat) && (lag(Weighting::Scot) - phat).abs() <= tolerance;
    pair.recycle();
    agreed.then_some(phat)
}

/// GCC-PHAT lag of `b` relative to `a`, searching `center ± max_lag`
/// samples. Returns `(lag, peak)` with a subsample-refined `lag`.
/// `peak` is the whitened correlation at the peak (dimensionless; a
/// perfect shared signal approaches the fraction of bins that agree).
#[must_use]
#[allow(dead_code)] // test/entry-point convenience wrapper; the tracker calls gcc_weighted.
pub fn gcc_phat(a: &[f64], b: &[f64], center: i64, max_lag: i64) -> (f64, f64) {
    gcc_weighted(a, b, center, max_lag, Weighting::PhAT, None, 16_000.0, true)
}

/// Argmax of `values` (at lags `first, first+1, ...`) within
/// `center ± max_lag`, with parabolic sub-sample refinement.
/// Returns `(fractional_lag, peak_value)`.
#[must_use]
pub fn peak_in_range(values: &[f64], first: i64, center: i64, max_lag: i64) -> (f64, f64) {
    assert!(!values.is_empty(), "peak search over an empty correlation");
    let lo = (center - max_lag).max(first);
    let hi = (center + max_lag).min(first + values.len() as i64 - 1);
    let mut best_index = (lo - first) as usize;
    let mut best = f64::NEG_INFINITY;
    for lag in lo..=hi {
        let value = values[(lag - first) as usize];
        if value > best {
            best = value;
            best_index = (lag - first) as usize;
        }
    }
    let lag = (first + best_index as i64) as f64;
    let refined = parabolic_offset(values, best_index);
    (lag + refined, best)
}

/// Fractional offset of a peak at `index` from its neighbours, in
/// `[-1, 1]` samples; 0 at the edges or when the peak is flat.
fn parabolic_offset(values: &[f64], index: usize) -> f64 {
    if index == 0 || index + 1 >= values.len() {
        return 0.0;
    }
    parabola_vertex(values[index - 1], values[index], values[index + 1])
}

fn parabola_vertex(left: f64, center: f64, right: f64) -> f64 {
    let denominator = left - 2.0 * center + right;
    if denominator == 0.0 {
        return 0.0;
    }
    (0.5 * (left - right) / denominator).clamp(-1.0, 1.0)
}

/// Running sums a reduction keeps so the compiler can vectorize it: float
/// addition is not associative, so one running sum pins it to scalar code.
const LANES: usize = 16;

/// `sum x[i] * y[i]` over the common length.
#[must_use]
pub fn dot(x: &[f64], y: &[f64]) -> f64 {
    let len = x.len().min(y.len());
    let (x_blocks, x_tail) = x[..len].as_chunks::<LANES>();
    let (y_blocks, y_tail) = y[..len].as_chunks::<LANES>();
    let mut sums = [0.0f64; LANES];
    for (xs, ys) in x_blocks.iter().zip(y_blocks) {
        for lane in 0..LANES {
            sums[lane] += xs[lane] * ys[lane];
        }
    }
    let tail: f64 = x_tail.iter().zip(y_tail).map(|(x, y)| x * y).sum();
    sums.iter().sum::<f64>() + tail
}

/// Cosine similarity of `a` and `b` shifted by `lag` (the `b` lag
/// convention above): `sum a[n] b[n + lag]` over the overlap, normalised
/// by the overlapped energies. This is the plain-correlation number the
/// same-feed / split-feed transition is read from: identical audio is
/// ~1.0, one room heard by two mics is whatever their shared energy is.
#[must_use]
pub fn normalized_corr_at(a: &[f64], b: &[f64], lag: i64) -> f64 {
    let start_a = (-lag).max(0);
    let start_b = (lag).max(0);
    let count = (a.len() as i64 - start_a)
        .min(b.len() as i64 - start_b)
        .max(0);
    if count == 0 {
        return 0.0;
    }
    let (start_a, start_b, count) = (start_a as usize, start_b as usize, count as usize);
    let a = &a[start_a..start_a + count];
    let b = &b[start_b..start_b + count];
    let (energy_a, energy_b) = (dot(a, a), dot(b, b));
    if energy_a == 0.0 || energy_b == 0.0 {
        return 0.0;
    }
    dot(a, b) / (energy_a * energy_b).sqrt()
}

/// RMS energy of a slice.
#[must_use]
pub fn rms(signal: &[f64]) -> f64 {
    if signal.is_empty() {
        return 0.0;
    }
    (dot(signal, signal) / signal.len() as f64).sqrt()
}

/// Log-RMS envelope at `block` samples per step (160 samples at 16 kHz is
/// 100 Hz). Log keeps a close-mic shout in one feed from swamping the
/// shared speech rhythm the coarse search lines up on.
#[must_use]
pub fn envelope(signal: &[f64], block: usize) -> Vec<f64> {
    assert!(block > 0);
    let mut out = Vec::with_capacity(signal.len().div_ceil(block));
    for chunk in signal.chunks(block) {
        out.push((rms(chunk) + 1e-4).ln());
    }
    out
}

/// Demean a copy (correlations of raw log-envelopes are dominated by the
/// shared DC term).
#[must_use]
pub fn demeaned(signal: &[f64]) -> Vec<f64> {
    if signal.is_empty() {
        return Vec::new();
    }
    let mean = signal.iter().sum::<f64>() / signal.len() as f64;
    signal.iter().map(|value| value - mean).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic pseudo-noise (xorshift), no RNG dependency.
    fn noise(len: usize, seed: u64) -> Vec<f64> {
        let mut state = seed.max(1);
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state % 20001) as f64 / 10000.0 - 1.0
            })
            .collect()
    }

    /// `b` = `a` delayed by `delay` samples (zero-padded at the front),
    /// plus independent noise at `noise_ratio` of the signal RMS.
    fn delayed(a: &[f64], delay: usize, noise_ratio: f64, seed: u64) -> Vec<f64> {
        let extra = noise(a.len(), seed);
        let scale = rms(a) * noise_ratio;
        (0..a.len())
            .map(|i| {
                let source = if i >= delay { a[i - delay] } else { 0.0 };
                source + extra[i] * scale / rms(&extra).max(1e-9)
            })
            .collect()
    }

    /// Naive O(n²) DFT oracle for the half spectrum.
    fn naive_dft(input: &[f64]) -> Vec<C64> {
        let n = input.len();
        (0..=n / 2)
            .map(|k| {
                input
                    .iter()
                    .enumerate()
                    .map(|(t, &sample)| {
                        let angle = -2.0 * PI * t as f64 * k as f64 / n as f64;
                        C64::new(angle.cos(), angle.sin()) * sample
                    })
                    .sum()
            })
            .collect()
    }

    #[test]
    fn spectrum_matches_naive_dft_and_round_trips() {
        for n in [2usize, 4, 8, 16, 64, 256] {
            let signal = noise(n, 7);
            let half = spectrum(&signal, n);
            for (index, (got, want)) in half.iter().zip(naive_dft(&signal)).enumerate() {
                assert!((got - want).norm() < 1e-9, "n={n} index={index}");
            }
            for (got, want) in inverse(half, n).iter().zip(&signal) {
                assert!((got / n as f64 - want).abs() < 1e-9, "round-trip n={n}");
            }
        }
    }

    /// The local interpolator against the full-spectrum definition, over the
    /// whole `lag ± 1` bracket and at the tightest band it accepts.
    #[test]
    fn local_refinement_matches_the_exact_correlation() {
        let a = noise(16_384, 17);
        let b = delayed(&a, 1234, 0.5, 19);
        let band = Some((100.0, 3_800.0));
        assert!(has_guard_band(band, 8_000.0));
        assert!(!has_guard_band(Some((100.0, 3_801.0)), 8_000.0));
        assert!(!has_guard_band(None, 8_000.0));
        let pair = SpectrumPair::new(&a, &b);
        let half = pair.whitened(Weighting::PhAT, band, 8_000.0);
        let corr = CircularCorr::new(half.clone(), pair.n, a.len(), b.len());
        let (peak_lag, peak) = corr.peak(0, 4096);
        // Lag 0 also covers the wrap from negative to positive lags.
        for lag in [peak_lag, 0, -700] {
            let near: Vec<f64> = (-(INTERP_RADIUS as i64)..=INTERP_RADIUS as i64)
                .map(|offset| corr.at(lag + offset))
                .collect();
            let mut terms = [0.0; INTERP_TERMS];
            for (term, row) in terms.iter_mut().zip(INTERP.iter()) {
                *term = dot(row, &near);
            }
            for step in -20..=20 {
                let x = f64::from(step) / 20.0;
                let error = chebyshev(&terms, x) - continuous_corr(&half, lag as f64 + x);
                assert!(error.abs() < 1e-9 * peak, "lag {lag} x {x} error {error:e}");
            }
        }
    }

    #[test]
    fn xcorr_finds_the_delay() {
        let a = noise(512, 11);
        let b = delayed(&a, 37, 0.0, 3);
        let (first, values) = xcorr(&a, &b);
        let (lag, _) = peak_in_range(&values, first, 0, 512);
        assert!((lag - 37.0).abs() < 1.0, "lag {lag}");
    }

    #[test]
    fn xcorr_finds_a_delay_beyond_a_len_for_unequal_lengths() {
        // Regression: acquisition slices are short-vs-long (480k vs
        // 1.44M); the true slice lag can exceed a_len - 1. Lag range
        // is [-(a_len-1), b_len-1], and the peak must be found there.
        let a = noise(512, 67);
        // b = a embedded starting at offset 700 (> a_len), zeros elsewhere.
        let mut b = vec![0.0f64; 2048];
        b[700..700 + a.len()].copy_from_slice(&a);
        let (first, values) = xcorr(&a, &b);
        let (lag, _) = peak_in_range(&values, first, 700, 100);
        assert!((lag - 700.0).abs() < 1.0, "unequal-length lag {lag}");
        // And the mirror: short b against long a.
        let (first, values) = xcorr(&b, &a);
        let (lag, _) = peak_in_range(&values, first, -700, 100);
        assert!((lag + 700.0).abs() < 1.0, "mirror lag {lag}");
    }

    #[test]
    fn xcorr_finds_a_negative_delay() {
        let a = noise(512, 13);
        // b leads a by 41: b[n] = a[n + 41] truncated, i.e. lag -41.
        let mut b = a[41..].to_vec();
        b.resize(a.len(), 0.0);
        let (first, values) = xcorr(&a, &b);
        let (lag, _) = peak_in_range(&values, first, 0, 512);
        assert!((lag + 41.0).abs() < 1.0, "lag {lag}");
    }

    #[test]
    fn gcc_phat_finds_a_subsample_delay_under_noise() {
        let a = noise(8192, 17);
        let b = delayed(&a, 1234, 0.5, 19);
        let (lag, peak) = gcc_phat(&a, &b, 0, 4096);
        assert!((lag - 1234.0).abs() < 2.0, "lag {lag} peak {peak}");
        assert!(peak > 0.05, "peak {peak}");
    }

    #[test]
    fn gcc_weighted_recovers_a_fractional_delay() {
        // Fractional delay by spectral phase shift on the zero-padded
        // signal (sinc interpolation with zero boundary): b = a delayed
        // by exactly 100.4 samples. Broadband smoothed noise, because
        // PHAT on a sparse-spectrum signal mostly amplifies leakage
        // bins and is meaningless there — verified against numpy.
        let raw = noise(32768, 53);
        let mut a: Vec<f64> = raw;
        for _ in 0..10 {
            let mut smoothed = a.clone();
            for index in 1..a.len() - 1 {
                smoothed[index] = 0.25 * a[index - 1] + 0.5 * a[index] + 0.25 * a[index + 1];
            }
            a = smoothed;
        }
        let tau = 100.4f64;
        let n = a.len();
        let padded = 2 * n;
        let mut half = spectrum(&a, padded);
        for (index, bin) in half.iter_mut().enumerate() {
            let angle = -2.0 * PI * index as f64 * tau / padded as f64;
            *bin *= C64::new(angle.cos(), angle.sin()) / padded as f64;
        }
        let shifted = inverse(half, padded);
        let mut whisper = noise(n, 59);
        for _ in 0..6 {
            let mut smoothed = whisper.clone();
            for index in 1..n - 1 {
                smoothed[index] =
                    0.25 * whisper[index - 1] + 0.5 * whisper[index] + 0.25 * whisper[index + 1];
            }
            whisper = smoothed;
        }
        let whisper_rms = rms(&whisper).max(1e-9);
        let b: Vec<f64> = shifted
            .iter()
            .zip(&whisper)
            .map(|(value, noise)| value + noise * 0.02 * rms(&a) / whisper_rms)
            .collect();
        let (lag, _) = gcc_weighted(
            &a,
            &b,
            0,
            1024,
            Weighting::PhAT,
            Some((100.0, 7000.0)),
            16_000.0,
            true,
        );
        // Finite-window PHAT peaks carry a ~0.2-0.3 sample bias on this
        // construction (parabolic interpolation lands in the same
        // place); the refinement's job is to remove the interpolation
        // error on top of that, which lands it within 0.4 of truth.
        assert!((lag - 100.4).abs() < 0.4, "fractional lag {lag}");
        // SCOT consensus agrees to within a couple of samples.
        let (scot_lag, _) = gcc_weighted(
            &a,
            &b,
            0,
            1024,
            Weighting::Scot,
            Some((100.0, 7000.0)),
            16_000.0,
            false,
        );
        assert!((scot_lag - lag).abs() < 2.0, "scot {scot_lag} phat {lag}");
        // Plain (unwhitened) correlation agrees on identical spectra.
        let (plain_lag, _) = gcc_weighted(
            &a,
            &b,
            0,
            1024,
            Weighting::Plain,
            Some((100.0, 7000.0)),
            16_000.0,
            false,
        );
        assert!(
            (plain_lag - lag).abs() < 2.0,
            "plain {plain_lag} phat {lag}"
        );
    }

    #[test]
    fn gcc_phat_survives_a_lowpass_difference() {
        // Feed B through a one-pole lowpass: the close-mic / far-mic case.
        // The delay must survive even though the waveforms no longer match.
        let a = noise(8192, 23);
        let raw = delayed(&a, 500, 0.05, 29);
        let mut b = Vec::with_capacity(raw.len());
        let mut state = 0.0f64;
        for &value in &raw {
            state += 0.15 * (value - state);
            b.push(state * 4.0);
        }
        let (lag, _peak) = gcc_phat(&a, &b, 0, 2048);
        assert!((lag - 500.0).abs() < 5.0, "lag {lag}");
        // And the plain correlation at the GCC lag is far from 1: filtering
        // alone decorrelates waveforms the spectrum still agrees on.
        let plain = normalized_corr_at(&a, &b, lag.round() as i64);
        assert!(plain < 0.9, "plain {plain}");
    }

    #[test]
    fn normalized_corr_at_counts_overlap_only() {
        let a = noise(256, 31);
        let b = delayed(&a, 100, 0.0, 37);
        assert!(normalized_corr_at(&a, &b, 100) > 0.99);
        assert!(normalized_corr_at(&a, &b, 0).abs() < 0.2);
    }

    #[test]
    #[ignore = "microbenchmark, run explicitly"]
    fn bench_gcc_components() {
        use std::time::Instant;
        let a = noise(128_000, 71);
        let b = delayed(&a, 5000, 0.1, 73);
        let reps = 30;
        let t = Instant::now();
        for _ in 0..reps {
            let _ = gcc_phat(&a, &b, 0, 12_000);
        }
        eprintln!("gcc_phat(refine) x{reps}: {:?}", t.elapsed());
        let t = Instant::now();
        for _ in 0..reps {
            let _ = gcc_weighted(&a, &b, 0, 12_000, Weighting::PhAT, None, 16_000.0, false);
        }
        eprintln!("gcc_weighted(parabolic) x{reps}: {:?}", t.elapsed());
        // The tracker's shape: 8 s at 8 kHz, band-limited, refined.
        let (a, b) = (&a[..64_000], &b[..64_000]);
        let band = Some((100.0, 3_800.0));
        let pair = SpectrumPair::new(a, b);
        let half = pair.whitened(Weighting::PhAT, band, 8_000.0);
        let corr = CircularCorr::new(half.clone(), pair.n, a.len(), b.len());
        let t = Instant::now();
        for _ in 0..reps {
            let _ = golden_section_max(5000, |tau| continuous_corr(&half, tau));
        }
        eprintln!("refine exact x{reps}: {:?}", t.elapsed());
        let _ = refine_local(&corr, 5000); // build the table outside the timing
        let t = Instant::now();
        for _ in 0..reps {
            std::hint::black_box(refine_local(std::hint::black_box(&corr), 5000));
        }
        eprintln!("refine local x{reps}: {:?}", t.elapsed());
        let t = Instant::now();
        for _ in 0..reps {
            let _ = gcc_weighted(a, b, 0, 6_000, Weighting::PhAT, band, 8_000.0, true);
        }
        eprintln!("tracker gcc x{reps}: {:?}", t.elapsed());
    }

    #[test]
    fn envelope_correlation_finds_a_coarse_delay() {
        // Bursty signal: an aperiodic gate (a periodic one would alias
        // the envelope peak every period).
        let mut a = Vec::new();
        let mut state = 41u64;
        let mut gate = 1.0f64;
        for i in 0..160_000 {
            if i % 2000 == 0 {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                gate = if state.is_multiple_of(4) {
                    1.0
                } else if state % 4 == 1 {
                    0.4
                } else {
                    0.05
                };
            }
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let sample = (state % 20001) as f64 / 10000.0 - 1.0;
            a.push(sample * gate);
        }
        let b = delayed(&a, 16_000, 0.3, 43);
        let env_a = demeaned(&envelope(&a, 160));
        let env_b = demeaned(&envelope(&b, 160));
        let (first, values) = xcorr(&env_a, &env_b);
        let (lag_blocks, _) = peak_in_range(&values, first, 0, 1000);
        let lag_samples = lag_blocks * 160.0;
        assert!(
            (lag_samples - 16_000.0).abs() < 480.0,
            "envelope lag {lag_samples}"
        );
    }
}
