# Audio sync: cross-correlating co-located broadcasts

Status: probe crate built and tested on synthetic pairs; first real
capture (2026-12-14 CORE SNOW TRIP, six channels) in progress — results
section fills in below.

`crates/syncprobe` (binary `syncprobe`) answers: given two live Twitch
broadcasts of the same room from different cameras/mics, what offset
aligns them, how does that offset drift, and when does a shared feed
split into each streamer's own feed? It is a research/probe crate, not
part of the daemon: it shells out to `curl` (GQL, playlist and segment
fetches) and `ffmpeg` (decode/remux) and keeps all mathematics in
crates-local DSP (`dsp.rs`, on `realfft`/`rustfft`).

## Why continuous, not one static shift

`MAutoAlign` (MeldaProduction) works well for what it is: analyse a
section, find the single delay (and polarity) that best aligns the
tracks, apply it. That is a *static* shift. Two Twitch ingests are two
encoder clocks: their offset walks by the clock ratio (ppm-scale, plus
pipeline jitter), so a shift that is exact at minute 1 is wrong by
tens of milliseconds at minute 30. The fix is the clock-sync playbook
(offset + skew estimation, ACES-style): maintain a continuous
`[offset, skew]` state, predict each new measurement from it, fuse
measurements as they arrive, and apply the result as a time-varying
resample, indefinitely.

## Algorithm

Lag convention everywhere: lag `d` means `b[n+d] ≈ a[n]` (B is A
delayed by `d`). PDTs put both feeds on one wall clock first; the
measured lag in wall coordinates is then the residual to correct.

1. **Acquire** (on a 30 s buffer per feed — exactly what the daemon's
   RAM ring holds): band-limited (100 Hz–7 kHz) GCC-PHAT searches
   ±30 s around the PDT-predicted lag (0 in wall coords). SCOT
   weighting must agree within 8 samples or the attempt is rejected
   and retried at the next centre. Fallback: full-length log-RMS
   envelope correlation (100 Hz) supplies the prediction.
   - Weighting choice follows Knapp & Carter's generalized
     cross-correlation literature: GCC-ML is optimal only with good
     coherence/PSD estimates; PHAT is the robust standard in
     reverberation; SCOT is the gentler middle weighting and a good
     consensus check. CNN/SVD variants in the recent TDOA literature
     target mic-array localisation under heavy reverb — not needed
     for two waveform-sharing recordings.
   - Known trap (measured, reproduced in numpy): PHAT on a
     sparse-spectrum signal mostly amplifies leakage-only bins and
     peaks at lag 0. Broadband room audio does not hit this; purely
     tonal content would need SCOT/plain weighting instead.
2. **Track**: every hop (default 4 s, window 8 s), predict the Kalman
   state to the window centre, measure GCC-PHAT in a ±0.75 s gate
   around the prediction, refine sub-sample by maximizing the
   continuous (sinc-interpolated) correlation — parabolic peak
   interpolation is measurably biased (Qin & Zhang; Yamaoka's
   iterative continuous-GCC maximization is the same idea), fuse with
   variance scaled by the plain correlation at the measured lag.
   Ad windows and silent windows never fuse; six consecutive rejects
   trigger wide re-acquisition (10-window cooldown between attempts).
   Two live-cost choices, measured: the GCC measurement runs on
   **8 kHz decimated slices** (16-tap Kaiser decimation, band-limited
   to 3.8 kHz — ~4× less FFT work, no relevant precision loss), and
   the sinc refinement runs 10 golden-section iterations (~0.02
   samples). On the real 900 s pairs this is 23× realtime in release
   (baseline was 5×). On a live 30 s ring the *prediction* carries
   the offset between hops, extrapolated over at most the ring age —
   ppm drift over 30 s is sub-millisecond, so the live edge never
   waits for a measurement.
   - **Envelope fallback** (the split-feed case): when waveform
     correlation collapses (own mics), a trailing 30 s log-RMS
     envelope measurement (causal — window ends at the GCC window's
     end, no lookahead) still tracks the lag to ~10 ms, gated on
     correlation + sidelobe margin and fused with correlation-scaled
     variance. Envelope re-acquisition (corr > 0.55, margin > 0.15,
     jump-size-dependent evidence) re-locks after feed-switch lag
     jumps where waveform re-acquisition can never fire. Without
     shared acoustics (feeds in different places) the gates reject
     and the tracker coasts on prediction — measured behaviour.
3. **Report**: robust line fit (Theil–Sen + MAD rejection + least
   squares) over **GCC-accepted points only** for the human summary
   (offset@t=0, drift ppm, residual ms) — envelope points maintain
   lock but would only add ~10 ms noise (and jump segments) to the
   fit; per-window filtered state for machines. The plain
   correlation at the tracked lag is the same-feed detector: ~1.0
   while both carry the identical feed, collapsing when each
   switches to their own mic while the lag line continues through
   the switch (`transition_t_s` = first sustained collapse of the
   rolling median below plateau − max(18% of plateau, 0.12); no
   transition is reported when the plateau never reaches 0.5).
4. **Warp**: `warp` resamples B onto A's timeline sample-by-sample,
   which is the continuous correction a player applies. Two regimes
   (the distinction matters):
   - *Micro-drift* (ppm): plain variable-ratio **Kaiser-sinc
     resampling** — the Chrome/WebRTC `SincResampler` / libsoxr
     approach (32-tap Kaiser kernel, precomputed sub-sample phases).
     Pitch moves with the rate back to truth; transparent.
   - *Discontinuities* (lag jumps from a feed switch/repeat/skip):
     **no splice**. A rate servo (clamped 0.8×–2×, 4 s time constant)
     plays catch-up/slow-down — WSOLA tempo-stretched segments
     (1024-sample Hann frames, similarity-searched, the
     `atempo`/Rubber Band family) — until the offset error decays,
     then settles back to sinc micro-correction.
   It warps along the robust line fit and converts the wall lag to a
   B sample-index offset via the two PDT anchors (forgetting that
   term is a 3.06 s error on Jason↔Adapt). Verified on synthetic
   drifted pairs (residual lag < 4 samples; +2 s jump absorbed by
   tempo with no click and lock by +40 s) and on the real pair by
   envelope probe: warped Adapt vs Jason envelope peaks at 0.00 s
   offset at every probe point 1:00–11:00 (0.99 early, 0.41–0.83
   post-split).
   `captures/core-snow-trip-2026-12-14/jason-adapt-synced-proof.mp4`
   is the 15-minute proof render: Jason's video, Jason audio left,
   warped Adapt audio right, x264 ultrafast at shit-tier bitrate.
   `jason-adapt-synced-sidebyside.mp4` is the same with both pictures
   side by side. The video shift follows the drift continuously —
   Adapt's timestamps scaled by 1.000072, `fps=30` drops/dupes frames
   to the output grid, then a 3.364 s `tpad` clone delay (frame-count
   based, because timestamp offsets do not survive an mp4 round-trip
   or hstack framesync). The shift was measured PDT-free, directly
   from the decoded PCMs: envelope rel lag −3.380 s, GCC windows
   −3.372 s @2:00 → −3.411 s @11:00 (the −72 ppm drift). Frame
   checks: left-vs-right PSNR 25.9 dB at 1:00 (same ingest picture,
   overlays only), same-moment/different crop at 2:00, split angles
   by 8:00; right-half pixel match at 14:00 is 28.4 dB against the
   drift-predicted source frame vs 15.3 dB for the constant-shift
   frame — the drift following is real, frame by frame.

## Capture layout (reusable)

```
captures/<set>/<login>/
  manifest.json        stream/user ids, created_at, per-track segments
                       with start_ms, duration_ms, pdt_ms, uri, file,
                       map_uri/map_file, is_ad, discontinuity_before
  audio/playlist.m3u8  raw DVR playlist as fetched (verbatim PDT source)
  audio/segs/NNNNNN.ts downloaded segments (resumable: existing files kept)
  audio/local.m3u8     rewritten local playlist for offline ffmpeg
  video/…              same, for the video variant (default 720p60)
  audio.pcm            decoded by `decode`: mono 16 kHz f32le
  video.mp4            stream-copy remux for visual checks
captures/<set>/report.json   analyze output (all pairs, per-window rows)
captures/<set>/frames/       `frames` stills at one wall instant per feed
```

`captures/` is gitignored; the manifest is the reusable artifact — it
carries every segment's PDT, so re-analysis never re-downloads.
DVR discovery is the daemon's private-DVR path
(`crates/daemon/src/media/dvr.rs`): SHA-1 object name probed across
the 12 VOD domains for `audio_only` first, then the video variant
preference list. Segment PDTs are wall-clock claims made by each
encoder; stage 1 measures how far to believe them.

## Commands

```
syncprobe capture <login>... --out captures/<set> --minutes 15
syncprobe decode  captures/<set>
syncprobe analyze captures/<set> [--pair a:b]… [--window 8 --hop 4 --search 1]
syncprobe warp    captures/<set> a:b
syncprobe frames  captures/<set> --at 2026-12-14T20:07:24Z
```

## First capture: 2026-12-14, six channels, one trip

Broadcasts (StreamMetadata `createdAt`, all live at capture):
lacy 19:56:36Z, silky 19:57:22Z, jasontheween/marlon 19:57:24Z,
stableronaldo 19:57:25Z, adapt 19:57:27Z. First 15 min captured
(audio_only + 720p60 DVR) into `captures/core-snow-trip-2026-12-14/`.
Expectation to verify: jasontheween/adapt share one feed for roughly
the first 10 min, then split to their own feeds side by side.

RESULTS:

- Early shared feed (all three): the first ~3 minutes are one ingest
  on every channel (only overlays/chat/sub-alerts differ), measured
  as plain waveform correlation 0.95–1.00 from ~0:20 to ~2:30
  (Jason↔Stable, Adapt↔Stable) and ~3:10 (Jason↔Adapt). Offsets are
  transitive to 5 ms — Jason→Adapt −307 ms, Jason→Stable +148 ms,
  Adapt→Stable +460 ms (= 148 − (−307) + 5 ms) — the three feeds are
  one feed with three pipeline delays. Stable splits ~30 s earlier
  than Jason/Adapt, with a lag jump at the split.
- The switch to own feeds is at **~2:30–3:10**, not ~10:00: waveform
  correlation collapses (0.99 → 0.1) while the envelope lag line
  continues. Physically they stay together (below).
- Jason-relative 7:00 / 8:00 / 9:00 probes (30 s envelope + 8 s
  waveform GCC-PHAT centred on the tracker-line prediction):
  - Jason↔Adapt: envelope 0.70 / 0.41 / 0.74, peak at +0.00 s offset
    (the predicted lag) at all three points; waveform ≈ 0 (split
    mics). Same shop in frames at all three instants.
  - Jason↔Stable: envelope best 0.73 @ +0.76 s at 7:00, 0.32 @ +0.75 s
    at 8:00, 0.10 at 9:00. Adapt↔Stable independently finds the same
    +0.78 s shift at 7:00 (0.59) — Stable's post-switch feed carries
    a ~+0.77 s different delay, consistent across both pairs.
    Frames: Stable inside the shop with them at 7:00, outside in
    Park City plaza at 8:00 and 9:00 while Jason/Adapt remain inside.
  - So: Jason next to Adapt through 7–9 min (data + frames agree);
    next to Stable at ~7:00, not at 8:00–9:00.
- Tracker limitation found by this capture, since fixed: after a feed
  switch the plain correlation is ~0, so waveform-correlation
  re-acquisition can never re-lock, and Stable's +0.77 s post-switch
  shift sits just outside the ±0.75 s tracking gate. The envelope
  fallback + envelope re-acquisition (stage 2) now hold lock through
  the split: Jason↔Stable re-locks at lag +0.90 s and holds it
  400–700 s, Adapt↔Stable at +1.25 s through the end, Jason↔Adapt
  tracks continuously (75 GCC inliers, drift −80.6 ppm vs the
  PDT-free direct measurement −72 ppm; GCC-only line fits are
  transitive to 5 ms across the three pairs). Where no shared
  acoustics remain (Stable outside, others inside, ~8:00–9:00) the
  gates reject and the tracker coasts on prediction, with only
  sparse spurious windows accepted. (The tracker's internal drift
  estimate is not reported: after late reacquisitions its final value
  is meaningless — the filtered offset series and the GCC line fit
  are the products.) Jason↔Adapt's ~−80 ppm drift may
  partly be a decode/timestamp artifact (decoded PCM lengths differ
  by 1.8 s over 900 s) — the tracker corrects the decoded timelines
  either way, which is what playback hears.
- Speed (release, 900 s pairs): baseline 179 s/pair (5× realtime,
  69/220 accepted) → **21 s/pair (43× realtime)** with lock retained,
  via 8 kHz decimated GCC measurement, 10-iteration sinc refinement,
  slice-concat correlation reorder, Stockham FFT (below), and pooled
  scratch buffers (perf showed ~20% of wall time in page faults +
  zeroing from per-call multi-MB allocations; pooling faulted pages
  halved end-to-end time again). Per-hop live cost is ~0.1 s against
  a 4 s hop — seamless with 40× margin.
  SIMD note: the project baseline is now x86-64-v3 in every build
  path (Nix defaults + repo `.cargo/config.toml`), worth ~28% on the
  FFT (14.4 ms vs ~20 ms per 262144-point transform, FMA contraction
  in the butterflies). The hand-written FFT described here has since been
  replaced (next bullet). Packed-SIMD attempts measured: a split-re/im
  (SoA) rewrite (strided twiddles, sequential stage tables, zip
  loops) never got LLVM to pack the butterfly loop (scalar, slower),
  and a hand-written AVX2+FMA kernel (deinterleaving loads/stores
  per 4 butterflies) was correct but *slower* (26 ms) on the
  Gracemont N97 — shuffle-bound; both reverted. What works is the
  **Stockham autosort** formulation (ping-pong transposes, fully
  sequential access, no bit-reversal): same-run bench 21 ms vs
  36 ms for the in-place DIT kernel (~1.7×), packed ops in the inner
  loops under x86-64-v3, and it is now the `fft` implementation
  (naive-DFT oracle test guards the index mapping).
- Speed, second pass (same math, results equal to ~1e-13): on four
  synthetic 900 s feeds (6 pairs, 4 cores) `analyze` went from 42.4 s to
  2.0 s wall, 4.9 s on one core. What did it:
  - **Real FFTs** (`realfft` over `rustfft`'s AVX kernels) replace the
    std-only complex Stockham FFT: half the work, faster butterflies.
  - **Local sub-sample refinement.** The tracking band stops at 95% of
    Nyquist, so the continuous correlation near a peak is a Kaiser-tapered
    sinc sum over ±160 integer lags. A constant table maps those to 18
    Chebyshev coefficients and the golden-section search runs on the
    polynomial: ~2 µs instead of 12 passes over the spectrum. A band
    without that guard falls back to the exact spectrum sum.
  - Acquisition shares one pair of spectra between PHAT and SCOT and
    skips SCOT when the plain correlation already fails.
  - Pairs, file loads, acquisition retries and the warp render run on
    every core. Tracking one pair stays sequential: each window is cut
    where the previous one predicted.
  The rest is mostly FFT time. `f32` transforms would be faster but are
  not free: PHAT weighs near-empty bins equally, so their rounding noise
  would enter the result.
- Bug found by the all-pairs run: `correlation_from_spectrum` had
  the lag range backwards for unequal-length signals
  (`[-(b_len-1), a_len-1]` instead of `[-(a_len-1), b_len-1]`), so
  acquisition peaks beyond `a_len-1` were clipped — Jason↔Lacy and
  Lacy↔Marlon acquired at spurious global envelope peaks (−841 s,
  +558 s) instead of the true ±30 s-search lags. Equal-length
  windows (the tracker) masked it. Fixed + regression test;
  afterwards Jason↔Lacy acquires at +0.789 s and Lacy↔Marlon at
  +0.345 s (transitivity via Adapt predicts +0.795/+0.340).
  All-pairs first-segment offsets are transitive to ~5 ms, drifts
  are single-digit ppm except Jason↔Adapt's −80 ppm (see above),
  and every pair's GCC line-fit residual is ≤3 ms. Silky is on his
  own feed from the start (early waveform corr ~0.1 vs everyone)
  but still tracks by envelope when co-located.

## Open risks / next steps

- Live integration: the tracker is offline-shaped (whole PCM in RAM).
  The daemon version keeps the same math but windows over the spool
  readers and the 30 s ring; acquisition reuses segment PDTs. The
  player side needs variable-delay + resample on the audio lane and
  the same offset(t) applied to video PTS — warp is the offline proof.
  Latency budget: **no future audio is needed** — acquisition waits
  for the 30 s ring to fill (startup latency only), each tracking
  measurement is an 8 s window timestamped at its centre (~4 s old
  when complete, refreshed every hop), and the Kalman state predicts
  forward to the live edge. A slightly stale (seconds-old) estimate
  is fine: at 80 ppm drift, 30 s of unextrapolated staleness is
  2.4 ms, and with skew prediction it is microseconds. The only real
  exposure is a feed-switch jump going undetected for one
  window+hop (~12 s) — acceptable near the live edge, and the gate +
  re-acquisition bounds it. (The offline-only stages — full-file
  envelope fallback and the global line fit used for the proof
  renders — do not exist in the live path.)
- Drift is modelled linear (offset + skew). Buffer underruns or
  ingest restarts appear as lag steps: the tracker gates them out and
  re-acquires after six rejects (envelope re-acquisition if shared
  acoustics remain — see the Stable +0.77 s case above); at render
  time the warp servo
  absorbs steps by tempo catch-up, never by splicing.
- If a pair's content is music-only or near-silent for long stretches,
  GCC-PHAT measurements thin out; skew prediction carries through
  (that's the point of the state), but confidence should gate how
  much resampling a player is willing to apply blind.
