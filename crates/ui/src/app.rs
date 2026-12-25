//! The ZGUI view: client-side top bar, the Manage desk, the Watch wall, and the
//! renderer setup.

use std::cell::Cell;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use siphon_shared::riffle::ChannelView;
use siphon_shared::riffle::ChatColor;
use siphon_shared::riffle::ChatKind;
use siphon_shared::riffle::ChatMessageView;
use siphon_shared::riffle::ChatRoomStatus;
use siphon_shared::riffle::ChatRoomView;
use siphon_shared::riffle::ChatSegment;
use siphon_shared::riffle::ConnHealth;
use siphon_shared::riffle::LogEntry;
use siphon_shared::riffle::LogLevel;
use siphon_shared::riffle::LoginPhase;
use siphon_shared::riffle::PipelineState;
use siphon_shared::riffle::PipelineView;
use siphon_shared::riffle::PlaybackPosition;
use siphon_shared::riffle::Request;
use siphon_shared::riffle::StreamKey;
use siphon_shared::riffle::StreamPlayback;
use siphon_shared::riffle::protocol::FFZ_EFFECT_BOUNCE;
use siphon_shared::riffle::protocol::FFZ_EFFECT_CURSED;
use siphon_shared::riffle::protocol::FFZ_EFFECT_FLIP_X;
use siphon_shared::riffle::protocol::FFZ_EFFECT_FLIP_Y;
use siphon_shared::riffle::protocol::FFZ_EFFECT_GREYSCALE;
use siphon_shared::riffle::protocol::FFZ_EFFECT_GROW_X;
use siphon_shared::riffle::protocol::FFZ_EFFECT_HYPER_RED;
use siphon_shared::riffle::protocol::FFZ_EFFECT_JAM;
use siphon_shared::riffle::protocol::FFZ_EFFECT_RAINBOW;
use siphon_shared::riffle::protocol::FFZ_EFFECT_ROTATE;
use siphon_shared::riffle::protocol::FFZ_EFFECT_SEPIA;
use siphon_shared::settings::ClientSettings;
use siphon_shared::settings::HdrMode;
use siphon_shared::settings::PreferredQuality;
use zgui::prelude::*;
use zgui::reactive::LocalStorage;
use zgui::reactive::RenderEffect;
use zgui::reactive::RwSignal;
use zgui::reactive::Signal;
use zgui::reactive::StoredValue;
use zgui::reactive::UnsyncCallback;
use zgui::runtime::image::ImageBytes;
use zgui::runtime::use_window;
#[cfg(windows)]
use zgui::runtime::use_windows;
use zgui::vocab::Key;
use zgui::vocab::NamedKey;
use zgui_ui::prelude::*;
use zgui_ui_tokens::prelude::*;

use crate::css::SHEET;
use crate::css::THEME_CSS;
use crate::decode::AudioTap;
use crate::decode::align;
use crate::format::format_ago;
use crate::format::format_bytes;
use crate::format::format_count;
use crate::format::format_duration_ms;
use crate::format::format_uptime;
use crate::riffle::IntentSender;
use crate::riffle::PairPhase;
use crate::riffle::UiEvent;
use crate::riffle::UiState;
use crate::settings::Display;
#[cfg(windows)]
use crate::tray::TrayAction;

/// Which workspace the window shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Manage,
    Watch,
}

/// Which tab the right rail of Manage shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RailTab {
    Recordings,
    Notifications,
    Settings,
}

/// Lanes being decoded: one player per wall tile (capped at
/// [`MAX_DECODERS`]), owned by the window (`run`), not `UiState` — a
/// player is a thread and an audio stream, not protocol state. Every
/// wall player is rendered; audibility follows the per-stream Mute/Solo
/// mixer toggles (mute zeroes output but keeps the transport running).
/// The bookkeeping fields describe the focused anchor.
struct WatchState {
    players: HashMap<StreamKey, crate::decode::Player>,
    anchor: Option<StreamKey>,
    /// When watching the anchor started: the grace window before the
    /// daemon's lane row exists (attach resolves variants and spawns
    /// the pipeline).
    started_at: std::time::Instant,
    /// Whether the anchor's lane row has been seen: only its later
    /// disappearance means the stream ended (before that, absence is
    /// just slow attach).
    saw_lane: bool,
    /// A seek sent, awaiting its `StreamStarted`.
    pending_seek: Option<PendingSeek>,
    last_heartbeat: std::time::Instant,
    last_sent_ms: Option<i64>,
    /// Catch-up servo state (see [`CatchUp`]).
    catch_up: CatchUp,
    /// Smooth live-edge estimate: newest observed daemon `live_edge_ms`
    /// and when it was observed, so the controller sees a continuously
    /// advancing edge between the daemon's 1 s pipeline updates.
    live_edge_raw: Option<u64>,
    live_edge: Option<(u64, std::time::Instant)>,
}

/// The MPV prototype's catch-up controller: keep the moving average of
/// remaining time-to-live-edge near a small target by steering playback
/// tempo (exponential response, hysteresis deadzone, sample window and
/// decision interval).
struct CatchUp {
    enabled: bool,
    correction_active: bool,
    current_speed: f32,
    last_decision: Option<std::time::Instant>,
    samples: std::collections::VecDeque<(std::time::Instant, f64)>,
}

// The prototype's 0.5 s target assumes a continuously available edge.
// HLS here lists segments in ~1.5-2 s steps, so a playback position inside
// the newest segment would run past its end and wait for the next listing;
// 1.5 s keeps at least ~0.5 s of available media at the bottom of the step.
const CATCH_UP_TARGET_REMAINING: f64 = 1.5;
const CATCH_UP_MIN_SPEED: f32 = 0.9;
const CATCH_UP_MAX_SPEED: f32 = 2.0;
const CATCH_UP_DEADZONE_OUTER: f64 = 0.03;
const CATCH_UP_DEADZONE_INNER: f64 = 0.015;
const CATCH_UP_SAMPLE_WINDOW: Duration = Duration::from_secs(1);
const CATCH_UP_DECISION_INTERVAL: Duration = Duration::from_millis(200);
const CATCH_UP_RESPONSE_K: f64 = 0.17;

impl Default for CatchUp {
    fn default() -> Self {
        Self {
            enabled: false,
            correction_active: true,
            current_speed: 1.0,
            last_decision: None,
            samples: std::collections::VecDeque::new(),
        }
    }
}

impl CatchUp {
    /// Enables the servo: starts looking for an outer-deadzone error.
    fn enable(&mut self) {
        if !self.enabled {
            self.enabled = true;
            self.correction_active = true;
            self.last_decision = None;
            self.samples.clear();
        }
    }

    /// Disables the servo; returns `true` when the caller must send 1.0x.
    fn disable(&mut self) -> bool {
        let reset = self.enabled || (self.current_speed - 1.0).abs() > 1e-3;
        self.enabled = false;
        self.correction_active = false;
        self.current_speed = 1.0;
        self.last_decision = None;
        self.samples.clear();
        reset
    }

    /// One observation of remaining seconds to the live edge. Returns the
    /// new speed when it changed by more than the prototype's 0.01 step.
    fn update(&mut self, now: std::time::Instant, remaining: f64) -> Option<f32> {
        if !self.enabled {
            return None;
        }
        self.samples.push_back((now, remaining));
        while self
            .samples
            .front()
            .is_some_and(|(at, _)| now.saturating_duration_since(*at) > CATCH_UP_SAMPLE_WINDOW)
        {
            self.samples.pop_front();
        }
        if let Some(last) = self.last_decision
            && now.saturating_duration_since(last) < CATCH_UP_DECISION_INTERVAL
        {
            return None;
        }
        self.last_decision = Some(now);
        let average = if self.samples.is_empty() {
            remaining
        } else {
            self.samples.iter().map(|(_, value)| *value).sum::<f64>() / self.samples.len() as f64
        };
        let error = average - CATCH_UP_TARGET_REMAINING;
        let abs_error = error.abs();
        let speed = if self.correction_active {
            if abs_error <= CATCH_UP_DEADZONE_INNER {
                self.correction_active = false;
                if (self.current_speed - 1.0).abs() > 1e-3 {
                    self.current_speed = 1.0;
                    return Some(1.0);
                }
                return None;
            }
            (CATCH_UP_RESPONSE_K * error)
                .exp()
                .clamp(f64::from(CATCH_UP_MIN_SPEED), f64::from(CATCH_UP_MAX_SPEED))
        } else if abs_error >= CATCH_UP_DEADZONE_OUTER {
            self.correction_active = true;
            (CATCH_UP_RESPONSE_K * error)
                .exp()
                .clamp(f64::from(CATCH_UP_MIN_SPEED), f64::from(CATCH_UP_MAX_SPEED))
        } else {
            1.0
        };
        let speed = speed as f32;
        if (self.current_speed - speed).abs() <= 0.01 {
            return None;
        }
        self.current_speed = speed;
        Some(speed)
    }
}

/// Concurrent decoders the wall keeps alive: the anchor plus the next
/// tiles in display order. Bounded by surface memory (a 64-surface
/// pool per decoder) and by the iGPU's aggregate decode rate
/// (measured ~350 fps: four 1080p60 streams fit, six are borderline).
const MAX_DECODERS: usize = 4;

/// A seek in flight, awaiting the daemon's `StreamStarted` reply.
#[derive(Clone, Copy)]
enum PendingSeek {
    /// Discard frames before this precise target (broadcast ms).
    Precise(u64),
    /// Discard at the daemon's own start (a seek to the live edge).
    LiveEdge,
}

/// Stops the watched lane, if any: closes its player (which stops the
/// audio with it), tells the daemon to close the lane, and unplugs the
/// renderer slot so the tile's hole goes dark.
fn stop_watch(
    watch: &Rc<RefCell<Option<WatchState>>>,
    intents: &IntentSender,
    video_slot: &Arc<Mutex<HashMap<StreamKey, Arc<crate::decode::VideoSlot>>>>,
    watching: RwSignal<Option<StreamKey>, LocalStorage>,
    state: &UiState,
    wall: &Wall,
) {
    // The take drops the players after `close` joins their threads:
    // the borrow ends before the intents go out, so nothing here can
    // deadlock on the cell.
    let closing = watch.borrow_mut().take();
    if let Some(mut old) = closing {
        for (key, mut player) in std::mem::take(&mut old.players) {
            player.close();
            state.unregister_feed(&key);
            video_slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&key);
            intents.send(Request::StreamClose { key });
        }
    }
    wall.taps.borrow_mut().clear();
    wall.listen_seq.set(wall.listen_seq.get() + 1);
    wall.groups.update(|groups| {
        for group in groups {
            group.synced = false;
            group.syncing = false;
            group.shifts_ms.clear();
        }
    });
    watching.set(None);
}

/// One watch tick (every 250 ms idle, every 16 ms while a lane is
/// watched — the cadence that paces presented frames, see `arm_watch`):
/// publishes the
/// anchor tile's rect for the renderer, applies a seek's
/// `StreamStarted` to the player, sends the playback heartbeat, notices
/// a finished thread or a vanished lane, and refreshes the status line.
#[allow(
    clippy::too_many_arguments,
    reason = "every argument is one handle the tick owns for the window's life"
)]
fn watch_tick(
    state: &UiState,
    intents: &IntentSender,
    watch: &Rc<RefCell<Option<WatchState>>>,
    video_slot: &Arc<Mutex<HashMap<StreamKey, Arc<crate::decode::VideoSlot>>>>,
    video_rect: &Arc<Mutex<HashMap<u64, crate::renderer::VideoRect>>>,
    mode: RwSignal<Mode, LocalStorage>,
    watching: RwSignal<Option<StreamKey>, LocalStorage>,
    status: RwSignal<String, LocalStorage>,
    wall: &Wall,
    device: &Rc<RefCell<Option<Arc<crate::decode::HwDevice>>>>,
) {
    // Every wall tile's rect, for the renderer's per-tile video passes.
    // Outside the Watch workspace no tile is on screen, so the rects
    // clear and the underlays rest (players keep decoding and sounding).
    let channels = state.channels.get_untracked();
    let members = wall.members(&channels);
    if mode.get_untracked() == Mode::Watch {
        let mut rects = HashMap::new();
        for (id, node) in wall.tile_surfaces() {
            if members.contains(&id)
                && let Some(bounds) = node.window_bounds()
            {
                rects.insert(
                    id,
                    (
                        bounds.origin.x.0,
                        bounds.origin.y.0,
                        bounds.size.width.0,
                        bounds.size.height.0,
                    ),
                );
            }
        }
        *video_rect
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = rects;
    } else {
        video_rect
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }

    // Take the state out for the tick: ending the watch is then just not
    // putting it back (its `Player` drops stop the threads), and no borrow
    // of the cell is held across the work below.
    let Some(mut current) = watch.borrow_mut().take() else {
        return;
    };

    // Reconcile decoders with the wall: every live member (anchor first,
    // capped at `MAX_DECODERS`) gets a player, players for channels no
    // longer on the wall close. Every player is rendered; audibility is
    // routed by the per-stream Mute/Solo toggles below.
    let desired: Vec<StreamKey> = members
        .iter()
        .take(MAX_DECODERS)
        .map(|id| StreamKey::new(*id, None))
        .collect();
    let audible = audible_ids(wall, &members);
    if current
        .anchor
        .as_ref()
        .is_none_or(|anchor| !desired.contains(anchor))
    {
        current.anchor = desired.first().cloned();
        current.started_at = std::time::Instant::now();
        current.saw_lane = false;
        current.pending_seek = None;
        current.last_heartbeat = std::time::Instant::now();
        current.last_sent_ms = None;
        current.catch_up = CatchUp::default();
        current.live_edge_raw = None;
        current.live_edge = None;
        wall.catch_up_speed.set(1.0);
        if let Some(anchor) = &current.anchor
            && let Some(player) = current.players.get(anchor)
        {
            video_slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(anchor.clone(), Arc::clone(player.slot()));
            watching.set(Some(anchor.clone()));
        }
    }
    let closing: Vec<StreamKey> = current
        .players
        .keys()
        .filter(|key| !desired.contains(key))
        .cloned()
        .collect();
    for key in closing {
        if let Some(mut player) = current.players.remove(&key) {
            player.close();
        }
        state.unregister_feed(&key);
        wall.taps.borrow_mut().remove(&key.channel);
        wall.invalidate_member(key.channel);
        video_slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&key);
        intents.send(Request::StreamClose { key });
    }
    if desired.iter().any(|key| !current.players.contains_key(key)) {
        let opened = {
            let mut cell = device.borrow_mut();
            if cell.is_none()
                && let Ok(opened) = crate::decode::HwDevice::open_vaapi()
            {
                *cell = Some(Arc::new(opened));
            }
            cell.clone()
        };
        if let Some(device) = opened {
            for key in &desired {
                if current.players.contains_key(key) {
                    continue;
                }
                let audible = audible.contains(&key.channel);
                let Some(feed) = state.register_feed(key) else {
                    continue;
                };
                match crate::decode::Player::start(feed, key.clone(), Arc::clone(&device), audible)
                {
                    Ok(player) => {
                        video_slot
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .insert(key.clone(), Arc::clone(player.slot()));
                        wall.taps.borrow_mut().insert(key.channel, player.tap());
                        current.players.insert(key.clone(), player);
                        intents.send(Request::StreamOpen {
                            key: key.clone(),
                            playback: StreamPlayback {
                                position: PlaybackPosition::Live,
                                rate: 1.0,
                                buffer_ms: 0,
                            },
                        });
                    }
                    Err(_) => state.unregister_feed(key),
                }
            }
        }
    }

    for key in &desired {
        if let Some(player) = current.players.get(key) {
            player.set_audible(audible.contains(&key.channel));
            player.set_gain(wall.gain_for(key.channel));
            player.set_pan(wall.pan_for(key.channel));
        }
    }

    let Some(anchor_key) = current.anchor.clone() else {
        *watch.borrow_mut() = Some(current);
        return;
    };
    if current
        .players
        .get(&anchor_key)
        .is_none_or(crate::decode::Player::is_finished)
    {
        if let Some(mut player) = current.players.remove(&anchor_key) {
            player.close();
        }
        state.unregister_feed(&anchor_key);
        wall.taps.borrow_mut().remove(&anchor_key.channel);
        wall.invalidate_member(anchor_key.channel);
        intents.send(Request::StreamClose {
            key: anchor_key.clone(),
        });
        current.anchor = None;
        video_slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&anchor_key);
        watching.set(None);
        status.set("the player stopped (the connection or the stream ended)".to_owned());
        *watch.borrow_mut() = Some(current);
        return;
    }
    let lane_alive = state
        .lanes
        .get_untracked()
        .iter()
        .any(|lane| lane.with_untracked(|lane| lane.key == anchor_key));
    if lane_alive {
        current.saw_lane = true;
    } else if current.saw_lane || current.started_at.elapsed() >= Duration::from_secs(15) {
        // The anchor's lane row existed and left (the stream ended), or
        // never arrived within the attach grace (the open failed).
        let ended = current.saw_lane;
        if let Some(mut player) = current.players.remove(&anchor_key) {
            player.close();
        }
        state.unregister_feed(&anchor_key);
        wall.taps.borrow_mut().remove(&anchor_key.channel);
        wall.invalidate_member(anchor_key.channel);
        intents.send(Request::StreamClose {
            key: anchor_key.clone(),
        });
        current.anchor = None;
        video_slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&anchor_key);
        watching.set(None);
        status.set(if ended {
            "the stream ended".to_owned()
        } else {
            "the lane never opened (see the Logs tab)".to_owned()
        });
        *watch.borrow_mut() = Some(current);
        return;
    }

    // A seek's answer applies to the anchor player (the discard target
    // is the user's, the anchor is the daemon's start).
    if current.pending_seek.is_some()
        && let Some((key, started)) = state.started.get_untracked()
        && key == anchor_key
    {
        let target = match current.pending_seek.take() {
            Some(PendingSeek::Precise(target)) => target,
            _ => started.start_pts_ms,
        };
        if let Some(player) = current.players.get(&anchor_key) {
            player.seek(target, started.start_pts_ms);
        }
    }

    // Catch-up: track the daemon's live edge and the anchor's playhead,
    // then steer playback tempo with the MPV prototype's controller.
    let catch_now = std::time::Instant::now();
    let raw_edge = state.pipelines.get_untracked().iter().find_map(|pipeline| {
        pipeline.with_untracked(|pipeline| {
            (pipeline.key.channel == anchor_key.channel)
                .then_some(pipeline.live_edge_ms)
                .flatten()
        })
    });
    if let Some(edge) = raw_edge {
        if current.live_edge_raw != Some(edge) {
            current.live_edge_raw = Some(edge);
            current.live_edge = Some((edge, catch_now));
        }
    } else {
        current.live_edge_raw = None;
        current.live_edge = None;
    }
    let catch_wanted = wall.catch_up.get_untracked();
    if let Some(player) = current.players.get(&anchor_key) {
        if catch_wanted {
            current.catch_up.enable();
            // Use the pipeline's reported edge as-is: extrapolating it
            // at 1x between playlist updates overstates the available
            // media and runs the ring dry.
            let edge_now = current.live_edge.map(|(edge, _)| edge);
            if let (Some(edge_ms), Some(position_ms)) = (edge_now, player.last_put_pts()) {
                let remaining = (edge_ms as f64 - position_ms as f64) / 1000.0;
                if let Some(speed) = current.catch_up.update(catch_now, remaining) {
                    player.set_speed(speed);
                    wall.catch_up_speed.set(speed);
                    tracing::debug!(
                        target: "media",
                        channel = anchor_key.channel,
                        speed,
                        remaining,
                        "catch-up speed"
                    );
                }
            }
        } else if current.catch_up.disable() {
            player.set_speed(1.0);
            wall.catch_up_speed.set(1.0);
        }
    }

    // The heartbeat: the daemon's flow control reads it. Five seconds,
    // or a jump (a seek landed, a stall recovered).
    let position = current
        .players
        .get(&anchor_key)
        .and_then(crate::decode::Player::position);
    let now = std::time::Instant::now();
    let due = now.duration_since(current.last_heartbeat) >= Duration::from_secs(5);
    let jumped =
        matches!((position, current.last_sent_ms), (Some(a), Some(b)) if (a - b).abs() > 2_000);
    if due || jumped {
        let reported = match position {
            Some(ms) if ms >= 0 => PlaybackPosition::Absolute {
                pts_ms: u64::try_from(ms).unwrap_or(0),
            },
            // Live anchor: report consumed position (origin-corrected
            // to broadcast ms in `Player::last_put_pts`) instead of
            // the daemon's edge-minus-buffer estimate, which races
            // ahead of actual consumption and cycles the producer
            // through pause/supersede bursts.
            _ => current
                .players
                .get(&anchor_key)
                .and_then(crate::decode::Player::last_put_pts)
                .map_or(PlaybackPosition::Live, |pts_ms| {
                    PlaybackPosition::Absolute { pts_ms }
                }),
        };
        intents.send(Request::StreamUpdate {
            key: anchor_key.clone(),
            playback: StreamPlayback {
                position: reported,
                rate: 1.0,
                buffer_ms: 0,
            },
        });
        // Non-anchor players report their consumed position too: a
        // muted lane that never reports leaves the daemon pacing its
        // producer (and supersede-dropping) against a wall-clock
        // estimate that races ahead of actual consumption — measured
        // as ~1-2 s put/frame gaps at segment cadence on muted
        // tiles while the anchor stayed smooth.
        for (key, player) in &current.players {
            if *key != anchor_key
                && let Some(pts_ms) = player.last_put_pts()
            {
                intents.send(Request::StreamUpdate {
                    key: key.clone(),
                    playback: StreamPlayback {
                        position: PlaybackPosition::Absolute { pts_ms },
                        rate: 1.0,
                        buffer_ms: 0,
                    },
                });
            }
        }
        // Every player's counters at the heartbeat cadence, beside the
        // daemon's own stream-update lines: puts vs presented (slot
        // overwrites), ring-overflow samples, underruns, and what the
        // feed into the decoders dropped on the way.
        let media = state.media.get_untracked();
        let mut keys: Vec<StreamKey> = current.players.keys().cloned().collect();
        keys.sort_by_key(|key| key.channel);
        for key in keys {
            let Some(player_stats) = current.players.get(&key).map(crate::decode::Player::stats)
            else {
                continue;
            };
            tracing::debug!(
                target: "media",
                channel = key.channel,
                frames = player_stats.video_frames,
                presented = player_stats.video_presented,
                late = player_stats.video_dropped_late,
                seek_dropped = player_stats.video_dropped_seek,
                audio_pkts = player_stats.audio_packets,
                samples_dropped = player_stats.audio_samples_dropped,
                underruns = player_stats.underruns,
                resyncs = player_stats.resyncs,
                feed_dropped_video = media.map_or(0, |view| view.dropped_feed_video),
                feed_dropped_audio = media.map_or(0, |view| view.dropped_feed_audio),
                "player stats"
            );
        }
        current.last_heartbeat = now;
        current.last_sent_ms = position;
    }

    if let Some(player) = current.players.get(&anchor_key) {
        let counters = player.stats();
        if let Some(failure) = player.error() {
            status.set(failure);
        } else {
            let catch_note = if wall.catch_up.get_untracked() {
                format!(" · catch-up {:.2}×", wall.catch_up_speed.get_untracked())
            } else {
                String::new()
            };
            status.set(format!(
                "playing — {} frames, {} late, {} seek-dropped, {} audio pkts, {} samples dropped, {} underruns{catch_note}",
                counters.video_frames,
                counters.video_dropped_late,
                counters.video_dropped_seek,
                counters.audio_packets,
                counters.audio_samples_dropped,
                counters.underruns,
            ));
        }
    }
    *watch.borrow_mut() = Some(current);
}

/// One sync group on the Watch wall. `shifts_ms` records the output delay
/// applied to each member, in milliseconds relative to the group's latest
/// stream; the group can sit in a signal as plain integers.
#[derive(Clone, PartialEq, Eq, Debug)]
struct SyncGroup {
    id: u64,
    color_index: usize,
    members: Vec<u64>,
    synced: bool,
    syncing: bool,
    shifts_ms: Vec<(u64, u64)>,
}

/// The colors a sync group chip cycles through.
const GROUP_COLORS: [&str; 5] = [
    "oklch(0.716 0.158 153.0)",
    "oklch(0.709 0.159 293.5)",
    "oklch(0.758 0.159 55.9)",
    "oklch(0.797 0.134 211.5)",
    "oklch(0.725 0.175 349.8)",
];

/// The largest number of streams the wall holds.
const WALL_CAP: usize = 9;

/// The gap between tiles, and the 1px underline each tile carries.
const TILE_GAP: f32 = 2.0;

/// A compact layout result for the wall.
#[derive(Clone, Copy, PartialEq)]
struct WallLayout {
    tile_w: f32,
    tile_h: f32,
    cols: usize,
}

/// The Watch wall's local state. It is client-side: nothing here changes
/// the daemon, it decides which live streams the wall shows and how their
/// groups are arranged.
/// A reply being composed: the direct parent it names (server-local id),
/// shown in the composer's reply strip.
#[derive(Clone)]
struct ChatReplyDraft {
    parent_id: String,
    sender_display_name: String,
    body: String,
}

/// One rendered chat row's precomputed facts. The key carries a content
/// fingerprint so an enrich or deletion (same id, new segments) rebuilds
/// the row instead of leaving the old props on screen.
#[derive(Clone)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "four independent row facts; each already travels in the key"
)]
struct ChatRowItem {
    key: (String, u64, bool, bool, bool, bool),
    msg: ChatMessageView,
    has_thread: bool,
    can_pin: bool,
    is_pinned: bool,
    highlight: bool,
}

#[derive(Clone)]
struct Wall {
    anchor: RwSignal<Option<u64>, LocalStorage>,
    selected: RwSignal<Vec<u64>, LocalStorage>,
    groups: RwSignal<Vec<SyncGroup>, LocalStorage>,
    group_sel: RwSignal<Vec<u64>, LocalStorage>,
    editing: RwSignal<Option<u64>, LocalStorage>,
    muted: RwSignal<HashMap<u64, bool>, LocalStorage>,
    solo: RwSignal<HashMap<u64, bool>, LocalStorage>,
    gain: RwSignal<HashMap<u64, f32>, LocalStorage>,
    pan: RwSignal<HashMap<u64, f32>, LocalStorage>,
    active_chat: RwSignal<Option<u64>, LocalStorage>,
    chat_open: RwSignal<bool, LocalStorage>,
    /// The composer's text.
    chat_draft: RwSignal<String, LocalStorage>,
    /// The reply being composed, if any.
    reply_draft: RwSignal<Option<ChatReplyDraft>, LocalStorage>,
    /// The thread (root message id) open in the dock panel, if any.
    open_thread: RwSignal<Option<String>, LocalStorage>,
    /// Pin message id hidden for yourself (client-local; a new pin shows).
    hidden_pin: RwSignal<Option<String>, LocalStorage>,
    /// Unread counts per non-active chat channel.
    unread: RwSignal<Rc<HashMap<u64, u32>>, LocalStorage>,
    /// Last ring length seen per channel, for the unread effect.
    seen_counts: Rc<RefCell<HashMap<u64, usize>>>,
    /// The outcome a bet is being placed on: `(prediction_id, outcome_id)`.
    bet_outcome: RwSignal<Option<(String, String)>, LocalStorage>,
    /// The bet amount being typed.
    bet_amount: RwSignal<String, LocalStorage>,
    strip_peek: RwSignal<bool, LocalStorage>,
    controls_idle: RwSignal<bool, LocalStorage>,
    last_action: RwSignal<String, LocalStorage>,
    group_seq: RwSignal<u64, LocalStorage>,
    /// Per-tile surface nodes, by channel id (created at tile mount).
    tile_surfaces: Rc<RefCell<HashMap<u64, NodeRef>>>,
    /// Catch-up mode toggle (the Watch controls button) and the speed
    /// the servo has requested, for its label/status.
    catch_up: RwSignal<bool, LocalStorage>,
    catch_up_speed: RwSignal<f32, LocalStorage>,
    /// Per-stream audio output taps, for sync-group listening and delays.
    taps: Rc<RefCell<HashMap<u64, Arc<AudioTap>>>>,
    listen_seq: Rc<Cell<u64>>,
}

impl Wall {
    fn new() -> Self {
        Self {
            anchor: RwSignal::new_local(None),
            selected: RwSignal::new_local(Vec::new()),
            groups: RwSignal::new_local(Vec::new()),
            group_sel: RwSignal::new_local(Vec::new()),
            editing: RwSignal::new_local(None),
            muted: RwSignal::new_local(HashMap::new()),
            solo: RwSignal::new_local(HashMap::new()),
            gain: RwSignal::new_local(HashMap::new()),
            pan: RwSignal::new_local(HashMap::new()),
            active_chat: RwSignal::new_local(None),
            chat_open: RwSignal::new_local(false),
            chat_draft: RwSignal::new_local(String::new()),
            reply_draft: RwSignal::new_local(None),
            open_thread: RwSignal::new_local(None),
            hidden_pin: RwSignal::new_local(None),
            unread: RwSignal::new_local(Rc::new(HashMap::new())),
            seen_counts: Rc::new(RefCell::new(HashMap::new())),
            bet_outcome: RwSignal::new_local(None),
            bet_amount: RwSignal::new_local(String::new()),
            strip_peek: RwSignal::new_local(false),
            controls_idle: RwSignal::new_local(false),
            last_action: RwSignal::new_local(
                "Tick two or more streams to line up their sound.".to_owned(),
            ),
            group_seq: RwSignal::new_local(0),
            tile_surfaces: Rc::new(RefCell::new(HashMap::new())),
            catch_up: RwSignal::new_local(false),
            catch_up_speed: RwSignal::new_local(1.0),
            taps: Rc::new(RefCell::new(HashMap::new())),
            listen_seq: Rc::new(Cell::new(0)),
        }
    }

    /// A fresh surface node for one tile mount: the tick publishes each
    /// tile's bounds from these for the renderer's per-tile video
    /// passes. Fresh per mount, never shared with the previous mount:
    /// sharing one handle let the old tile's disposal unbind the new
    /// tile's element (measured: the anchor tile's surface unbound
    /// when a second tile was added, rect gone, tile black while its
    /// decoder kept putting frames).
    fn surface_for(&self, id: u64) -> NodeRef {
        let node = NodeRef::new();
        self.tile_surfaces.borrow_mut().insert(id, node);
        node
    }

    /// Every created tile surface, for the tick's rect publishing.
    fn tile_surfaces(&self) -> Vec<(u64, NodeRef)> {
        self.tile_surfaces
            .borrow()
            .iter()
            .map(|(id, node)| (*id, *node))
            .collect()
    }

    /// The wall's stream ids in display order, read without subscribing.
    fn members(&self, channels: &[RwSignal<ChannelView, LocalStorage>]) -> Vec<u64> {
        let live: Vec<u64> = channels
            .iter()
            .filter_map(|row| row.with_untracked(|c| c.live.then_some(c.id)))
            .collect();
        let anchor = self
            .anchor
            .get_untracked()
            .filter(|id| live.contains(id))
            .or_else(|| live.first().copied());
        let mut out = Vec::new();
        if let Some(anchor) = anchor {
            out.push(anchor);
        }
        for id in self.selected.get_untracked() {
            if out.len() >= WALL_CAP {
                break;
            }
            if Some(id) != anchor && live.contains(&id) && !out.contains(&id) {
                out.push(id);
            }
        }
        out
    }

    fn add(&self, channels: &[RwSignal<ChannelView, LocalStorage>], id: u64) {
        let members = self.members(channels);
        if members.contains(&id) || members.len() >= WALL_CAP {
            return;
        }
        if members.is_empty() {
            self.anchor.set(Some(id));
        } else {
            self.selected.update(|selected| {
                if !selected.contains(&id) {
                    selected.push(id);
                }
            });
        }
        self.last_action
            .set(format!("{} added to wall.", display_name_for(channels, id)));
    }

    fn remove(&self, channels: &[RwSignal<ChannelView, LocalStorage>], id: u64) {
        let members = self.members(channels);
        if members.len() <= 1 || !members.contains(&id) {
            return;
        }
        let rest: Vec<u64> = members.into_iter().filter(|member| *member != id).collect();
        self.anchor.set(Some(rest[0]));
        self.selected.set(rest[1..].to_vec());
        self.group_sel
            .update(|selected| selected.retain(|m| *m != id));
        self.muted.update(|map| {
            map.remove(&id);
        });
        self.solo.update(|map| {
            map.remove(&id);
        });
        self.gain.update(|map| {
            map.remove(&id);
        });
        self.pan.update(|map| {
            map.remove(&id);
        });
        self.remove_from_groups(id, None);
        if self.active_chat.get_untracked() == Some(id) {
            self.active_chat.set(Some(rest[0]));
        }
        self.last_action.set(format!(
            "{} removed from wall.",
            display_name_for(channels, id)
        ));
    }

    fn promote(&self, channels: &[RwSignal<ChannelView, LocalStorage>], id: u64) {
        let members = self.members(channels);
        if members.first() == Some(&id) {
            return;
        }
        self.anchor.set(Some(id));
        self.selected.update(|selected| {
            selected.retain(|member| *member != id);
            if let Some(old) = members.first().copied()
                && old != id
                && !selected.contains(&old)
            {
                selected.insert(0, old);
            }
        });
        self.active_chat.set(Some(id));
    }

    fn toggle_select(&self, id: u64) {
        let mut selected = self.group_sel.get_untracked();
        if let Some(position) = selected.iter().position(|member| *member == id) {
            selected.remove(position);
        } else {
            selected.push(id);
        }
        let count = selected.len();
        self.group_sel.set(selected);
        self.last_action.set(if count > 0 {
            format!("{count} selected.")
        } else {
            "Selection cleared.".to_owned()
        });
    }

    fn clear_selection(&self) {
        self.group_sel.set(Vec::new());
        self.editing.set(None);
        self.last_action.set("Selection cleared.".to_owned());
    }

    fn toggle_mute(&self, channels: &[RwSignal<ChannelView, LocalStorage>], id: u64) {
        let members = self.members(channels);
        let muted = is_muted(self, &members, id);
        self.muted.update(|map| {
            map.insert(id, !muted);
        });
    }

    fn toggle_solo(&self, id: u64) {
        let soloed = self.solo.get_untracked().get(&id).copied().unwrap_or(false);
        self.solo.update(|map| {
            if soloed {
                map.remove(&id);
            } else {
                map.insert(id, true);
            }
        });
    }

    fn set_gain(&self, id: u64, gain: f32) {
        let gain = if gain.is_finite() {
            gain.clamp(0.0, 4.0)
        } else {
            1.0
        };
        self.gain.update(|map| {
            map.insert(id, gain);
        });
    }

    fn set_pan(&self, id: u64, pan: f32) {
        let pan = if pan.is_finite() {
            pan.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        self.pan.update(|map| {
            map.insert(id, pan);
        });
    }

    fn gain_for(&self, id: u64) -> f32 {
        self.gain.get_untracked().get(&id).copied().unwrap_or(1.0)
    }

    fn pan_for(&self, id: u64) -> f32 {
        self.pan.get_untracked().get(&id).copied().unwrap_or(0.0)
    }

    /// Drops the applied alignment of any group containing `id`: its
    /// playback tap is gone (removed, stopped, or its lane ended), so the
    /// group no longer has a measured delay and must not claim to be synced.
    fn invalidate_member(&self, id: u64) {
        let mut affected = false;
        self.groups.update(|groups| {
            for group in groups {
                if group.members.contains(&id) {
                    affected = true;
                    group.synced = false;
                    group.syncing = false;
                    group.shifts_ms.clear();
                }
            }
        });
        if affected {
            self.listen_seq.set(self.listen_seq.get() + 1);
        }
    }

    fn clear_delays(&self, members: &[u64]) {
        let taps = self.taps.borrow();
        for member in members {
            if let Some(tap) = taps.get(member) {
                tap.clear_delay();
            }
        }
    }

    fn remove_from_groups(&self, id: u64, except: Option<u64>) {
        let mut groups = self.groups.get_untracked();
        let affected: Vec<u64> = groups
            .iter()
            .filter(|group| Some(group.id) != except && group.members.contains(&id))
            .flat_map(|group| group.members.iter().copied())
            .collect();
        self.clear_delays(&affected);
        for group in &mut groups {
            if Some(group.id) != except && group.members.contains(&id) {
                group.members.retain(|member| *member != id);
                group.synced = false;
                group.syncing = false;
                group.shifts_ms.clear();
            }
        }
        groups.retain(|group| Some(group.id) == except || group.members.len() >= 2);
        if let Some(editing) = self.editing.get_untracked()
            && !groups.iter().any(|group| group.id == editing)
        {
            self.editing.set(None);
            self.group_sel.set(Vec::new());
        }
        self.groups.set(groups);
    }

    fn load_group(&self, channels: &[RwSignal<ChannelView, LocalStorage>], id: u64) {
        let Some(group) = self
            .groups
            .get_untracked()
            .into_iter()
            .find(|group| group.id == id)
        else {
            return;
        };
        let members = self.members(channels);
        let selected: Vec<u64> = members
            .into_iter()
            .filter(|member| group.members.contains(member))
            .collect();
        self.editing.set(Some(id));
        self.last_action
            .set(format!("Group loaded. {} selected.", selected.len()));
        self.group_sel.set(selected);
    }

    fn delete_group(&self, id: u64) {
        let members = self
            .groups
            .get_untracked()
            .into_iter()
            .find(|group| group.id == id)
            .map_or_else(Vec::new, |group| group.members);
        self.clear_delays(&members);
        self.groups
            .update(|groups| groups.retain(|group| group.id != id));
        if self.editing.get_untracked() == Some(id) {
            self.editing.set(None);
            self.group_sel.set(Vec::new());
        }
        self.last_action.set("Group deleted.".to_owned());
    }

    fn unsync_group(&self, id: u64) {
        let members = self
            .groups
            .get_untracked()
            .into_iter()
            .find(|group| group.id == id)
            .map_or_else(Vec::new, |group| group.members);
        self.clear_delays(&members);
        self.groups.update(|groups| {
            if let Some(group) = groups.iter_mut().find(|group| group.id == id) {
                group.synced = false;
                group.shifts_ms.clear();
            }
        });
        self.last_action
            .set("Group unsynced. Not synced.".to_owned());
    }

    /// Commits the current selection as a new group, or updates the loaded
    /// group. Returns the id of a group that needs a listening pass.
    fn commit_group(&self, channels: &[RwSignal<ChannelView, LocalStorage>]) -> Option<u64> {
        let wall_members = self.members(channels);
        let selection = self.group_sel.get_untracked();
        let selected: Vec<u64> = wall_members
            .into_iter()
            .filter(|member| selection.contains(member))
            .collect();
        if selected.len() < 2
            || self
                .groups
                .get_untracked()
                .iter()
                .any(|group| group.syncing)
        {
            return None;
        }
        if let Some(editing_id) = self.editing.get_untracked() {
            let editing = self
                .groups
                .get_untracked()
                .into_iter()
                .find(|group| group.id == editing_id)?;
            let changed = editing.members != selected;
            let was_synced = editing.synced;
            if changed || !was_synced {
                self.clear_delays(&editing.members);
            }
            for member in &selected {
                self.remove_from_groups(*member, Some(editing_id));
            }
            self.groups.update(|groups| {
                if let Some(group) = groups.iter_mut().find(|group| group.id == editing_id) {
                    group.members = selected;
                    if changed || !was_synced {
                        group.synced = false;
                        group.syncing = false;
                        group.shifts_ms.clear();
                    }
                }
            });
            self.group_sel.set(Vec::new());
            self.editing.set(None);
            if !changed && was_synced {
                self.last_action
                    .set("Group unchanged. Still synced.".to_owned());
            } else {
                self.last_action
                    .set("Group updated. Not synced.".to_owned());
            }
            return None;
        }
        for member in &selected {
            self.remove_from_groups(*member, None);
        }
        let seq = self.group_seq.get_untracked() + 1;
        self.group_seq.set(seq);
        let color_index = usize::try_from(seq - 1).unwrap_or(0) % GROUP_COLORS.len();
        let id = seq;
        self.groups.update(|groups| {
            groups.push(SyncGroup {
                id,
                color_index,
                members: selected,
                synced: false,
                syncing: false,
                shifts_ms: Vec::new(),
            });
        });
        self.group_sel.set(Vec::new());
        Some(id)
    }
}

/// The UI-only state that is not part of the RPC snapshot.
#[derive(Clone)]
struct ViewState {
    intents: Rc<IntentSender>,
    display: Rc<Display>,
    mode: RwSignal<Mode, LocalStorage>,
    rail_tab: RwSignal<RailTab, LocalStorage>,
    narrow: Signal<bool, LocalStorage>,
    now: RwSignal<i64, LocalStorage>,
    filter: RwSignal<String, LocalStorage>,
    draft: RwSignal<String, LocalStorage>,
    word_draft: RwSignal<String, LocalStorage>,
    once_login: RwSignal<String, LocalStorage>,
    once_quality: RwSignal<String, LocalStorage>,
    pair_endpoint: RwSignal<String, LocalStorage>,
    pair_key: RwSignal<String, LocalStorage>,
    pair_code: RwSignal<String, LocalStorage>,
    record_dir_edit: RwSignal<bool, LocalStorage>,
    record_dir_draft: RwSignal<String, LocalStorage>,
    start_watch: UnsyncCallback<u64>,
    wall: Wall,
    /// The anchor lane (focused tile for seek/status/chat/catch-up), if
    /// any (by channel id; quality is the daemon-resolved one the
    /// player opened with).
    watching: RwSignal<Option<StreamKey>, LocalStorage>,
    watch_status: RwSignal<String, LocalStorage>,
    stop_player: UnsyncCallback<()>,
    seek_live: UnsyncCallback<()>,
    seek_rel: UnsyncCallback<i64>,
}

/// Writes the wall time of every frame that took more than a few milliseconds
/// to stderr, which the app log captures. `SIPHON_FRAME_LOG` turns it on; it
/// exists to measure a hitch, not to ship in a window.
struct FrameLog {
    last: Cell<Option<std::time::Instant>>,
}

impl zgui::runtime::FrameProbe for FrameLog {
    fn frame_ended(&self, window: &zgui::runtime::Window) {
        let now = std::time::Instant::now();
        let gap = self
            .last
            .get()
            .map_or(0.0, |last| (now - last).as_secs_f64() * 1000.0);
        self.last.set(Some(now));
        let Some(report) = window.last_frame_report() else {
            return;
        };
        let elapsed = report.elapsed.as_secs_f64() * 1000.0;
        let paint = report.paint_elapsed.as_secs_f64() * 1000.0;
        if gap < 30.0 && elapsed < 20.0 && paint < 20.0 {
            return;
        }
        let size = window.surface().size();
        eprintln!(
            "frame gap {gap:.1}ms {elapsed:.1}ms paint {paint:.1}ms {}x{} restyled {} animated {} timers {}",
            size.width.0, size.height.0, report.restyled, report.animated, report.timers_fired
        );
    }
}

pub fn run(events: kanal::Receiver<UiEvent>, intents: IntentSender) -> eros::Result<()> {
    let display = Display::load();
    let state = UiState::new(display.settings(), intents.clone());
    let theme_css = dev_text("SIPHON_THEME_CSS", THEME_CSS);
    let dark = Signal::stored_local(Theme::dark().with_css(&theme_css));
    let sheet = dev_text("SIPHON_SHEET", SHEET);
    let fonts = fonts()?;
    let sheet = match emoji_family(&fonts) {
        Some(family) => sheet.replace(
            "UIFont, Archivo,",
            &format!("UIFont, Archivo, \"{family}\","),
        ),
        None => sheet,
    };

    let logo = ImageBytes::new(include_bytes!("../icons/icon.png").to_vec());
    let logo_url = logo.url();

    let window = app()
        .with_application_id("com.iken.siphon")
        .with_title("Siphon")
        .with_size(1280.0, 720.0)
        .with_min_size(840.0, 560.0)
        .with_resizable(true)
        .with_decorations(Decorations::None)
        .with_compose_ahead(ComposeAhead::Always)
        .with_stylesheet(sheet);

    let window = if std::env::var_os("SIPHON_FRAME_LOG").is_some() {
        window.with_probe(Rc::new(FrameLog {
            last: Cell::new(None),
        }))
    } else {
        window
    };

    let window = window.with_fonts(fonts);

    // Per-stream video slots and per-tile rects the renderer reads and
    // the Watch wall writes, created here because the renderer factory
    // below captures them. The watched lanes and their hardware device
    // live here too: one device for the window's life, one player per
    // wall tile.
    let video_slot: Arc<Mutex<HashMap<StreamKey, Arc<crate::decode::VideoSlot>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let video_rect: Arc<Mutex<HashMap<u64, crate::renderer::VideoRect>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let watch: Rc<RefCell<Option<WatchState>>> = Rc::new(RefCell::new(None));
    let watch_device: Rc<RefCell<Option<Arc<crate::decode::HwDevice>>>> =
        Rc::new(RefCell::new(None));

    let window = {
        let (gpu, dmabuf) = crate::gpu::create()?;
        if !dmabuf.supported() {
            // The window still works; only decoded video cannot reach it.
            // The player reports the same pair again, with the remedy, when
            // a lane is actually opened.
            tracing::warn!(
                target: "ui",
                external_memory_dma_buf = dmabuf.external_memory_dma_buf,
                image_drm_format_modifier = dmabuf.image_drm_format_modifier,
                "this device cannot import decoded video frames"
            );
        }
        let graphics = zgui_render_wgpu::SharedGraphics::with_gpu(Arc::clone(&gpu));
        let factory_gpu = Arc::clone(&gpu);
        let factory_display = Rc::clone(&display);
        let factory_slot = Arc::clone(&video_slot);
        let factory_rect = Arc::clone(&video_rect);
        window.with_renderer(Box::new(move |surface, target| {
            crate::chain::renderer(
                &graphics,
                &factory_gpu,
                surface,
                target,
                &factory_display,
                Arc::clone(&factory_slot),
                Arc::clone(&factory_rect),
            )
        }))
    };

    window
        .run(move || {
            let _keep_logo = &logo;
            let logo_url = logo_url.clone();
            let state = state.clone();
            let intents = intents.clone();
            let events = events.clone();
            let display = Rc::clone(&display);
            let video_slot = Arc::clone(&video_slot);
            let video_rect = Arc::clone(&video_rect);
            let watch = Rc::clone(&watch);
            let watch_device = Rc::clone(&watch_device);
            let dark = dark;
            view! {
                TooltipProvider(delay = Duration::from_millis(400)) {
                    ThemeProvider(scheme = ColorScheme::Dark, dark = dark) {
                        Toaster(
                            corner = ToastCorner::BottomLeft,
                            limit = 3
                        ) {
                            App(
                                state = state,
                                intents = intents,
                                events = events,
                                display = display,
                                logo_url = logo_url,
                                video_slot = Arc::clone(&video_slot),
                                video_rect = Arc::clone(&video_rect),
                                watch = Rc::clone(&watch),
                                watch_device = Rc::clone(&watch_device),
                            )
                        }
                    }
                }
            }
        })
        .map_err(|error| eros::error!("zgui: {error}"))
}

/// Reads a dev override for a stylesheet from `path_var`, or the compiled-in
/// text when the variable is unset or the file cannot be read.
fn dev_text(path_var: &str, fallback: &str) -> String {
    std::env::var_os(path_var)
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_else(|| fallback.to_owned())
}

/// The first family the platform lists for emoji, or nothing when it has none.
fn emoji_family(fonts: &Fonts) -> Option<String> {
    let mut context = fonts.shaper().fonts().font_context();
    let family = context
        .collection
        .generic_families(fontique::GenericFamily::Emoji)
        .next()?;
    context.collection.family_name(family).map(str::to_owned)
}

/// Registers the shipped fonts, then any dev overrides.
fn fonts() -> eros::Result<Fonts> {
    let fonts = Fonts::system();
    fonts
        .register(
            Arc::new(include_bytes!("../fonts/Archivo-Variable.ttf").to_vec()),
            Some("UIFont"),
        )
        .map_err(|error| eros::error!("shipped UIFont: {error}"))?;
    fonts
        .register(
            Arc::new(include_bytes!(concat!(env!("OUT_DIR"), "/Chillax-Variable.ttf")).to_vec()),
            Some("BrandFont"),
        )
        .map_err(|error| eros::error!("shipped BrandFont: {error}"))?;

    for (var, family) in [
        ("SIPHON_FONT_UI", "UIFont"),
        ("SIPHON_FONT_BRAND", "BrandFont"),
    ] {
        let Some(path) = std::env::var_os(var) else {
            continue;
        };
        let bytes =
            std::fs::read(&path).map_err(|error| eros::error!("{var} ({path:?}): {error}"))?;
        let data: zgui::text::FontData = Arc::new(bytes);
        fonts
            .register(data, Some(family))
            .map_err(|error| eros::error!("{var} ({family}): {error}"))?;
    }
    Ok(fonts)
}

/// Gives back the resident pages a hidden window no longer needs.
#[cfg(windows)]
fn release_hidden_memory() {
    use windows::Win32::System::Threading::GetCurrentProcess;
    use windows::Win32::System::Threading::SetProcessWorkingSetSize;

    // SAFETY: the pseudo-handle names this process, and the two sizes ask the
    // system to remove as many pages from the working set as it can.
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

#[component]
#[allow(
    clippy::needless_pass_by_value,
    clippy::redundant_clone,
    clippy::too_many_lines,
    clippy::too_many_arguments,
    reason = "every argument is one reactive handle the view reads"
)]
fn App(
    state: UiState,
    intents: IntentSender,
    events: kanal::Receiver<UiEvent>,
    display: Rc<Display>,
    logo_url: String,
    video_slot: Arc<Mutex<HashMap<StreamKey, Arc<crate::decode::VideoSlot>>>>,
    video_rect: Arc<Mutex<HashMap<u64, crate::renderer::VideoRect>>>,
    watch: Rc<RefCell<Option<WatchState>>>,
    watch_device: Rc<RefCell<Option<Arc<crate::decode::HwDevice>>>>,
) -> impl IntoView {
    let intents = Rc::new(intents);
    let error_sig = state.error;
    let offer = state.update;
    let window = use_window();

    // The tray owns the window's lifetime on Windows: closing it puts it away,
    // and a tray click is what brings it back. Linux has neither, so the close
    // is the framework's default and the process ends with the window.
    #[cfg(windows)]
    {
        let windows = use_windows();
        crate::tray::set_action_handler({
            let window = window.clone();
            let windows = windows.clone();
            move |action| match action {
                TrayAction::Show => {
                    window.set_visible(true);
                    window.focus();
                }
                TrayAction::Quit => {
                    // Quit means quit: the daemon goes down with the UI
                    // instead of outliving it headless.
                    crate::service::stop();
                    windows.quit();
                }
                TrayAction::Restart => {
                    if let Err(error) = std::thread::Builder::new()
                        .name("service restart".to_owned())
                        .spawn(crate::service::restart)
                    {
                        tracing::error!(
                            target: "service",
                            "could not start the restart thread: {error}"
                        );
                    }
                }
            }
        });

        let close = on_close_request({
            let window = window.clone();
            move || {
                window.set_visible(false);
                release_hidden_memory();
                CloseResponse::Veto
            }
        });
        std::mem::forget(close);

        if std::env::args().any(|argument| argument == "--minimized") {
            let handle = set_timeout(Duration::from_millis(50), {
                let window = window.clone();
                move || {
                    window.set_visible(false);
                    release_hidden_memory();
                }
            });
            std::mem::forget(handle);
        }
    }

    zgui::reactive::spawn_detached({
        let state = state.clone();
        async move {
            loop {
                let Ok(event) = events.as_async().recv().await else {
                    break;
                };
                state.apply_event(event);
                while let Ok(Some(event)) = events.try_recv() {
                    state.apply_event(event);
                }
            }
        }
    });

    let now = RwSignal::new_local(crate::format::now_ms());
    let clock = set_interval(Duration::from_secs(30), move || {
        now.set(crate::format::now_ms());
    });
    let _clock = StoredValue::new_local(clock);

    let mode = RwSignal::new_local(Mode::Manage);
    let rail_tab = RwSignal::new_local(RailTab::Recordings);
    let filter = RwSignal::new_local(String::new());
    let draft = RwSignal::new_local(String::new());
    let word_draft = RwSignal::new_local(String::new());
    let once_login = RwSignal::new_local(String::new());
    let once_quality = RwSignal::new_local(String::new());
    let pair_endpoint = RwSignal::new_local(String::new());
    let pair_key = RwSignal::new_local(String::new());
    let pair_code = RwSignal::new_local(String::new());
    let record_dir_edit = RwSignal::new_local(false);
    let record_dir_draft = RwSignal::new_local(String::new());
    let wall = Wall::new();

    // Watching a lane: the player the Watch wall's anchor tile shows.
    // The signals and callbacks live here with the wall; the tick
    // (`watch_tick`, armed below) publishes the tile rect, heartbeats
    // and seek replies.
    let watching = RwSignal::new_local(None::<StreamKey>);
    let watch_status = RwSignal::new_local(String::new());
    let narrow = Signal::derive_local({
        let window = window.clone();
        move || window.size().get().width.0 < 1020.0
    });
    let immersive = Signal::derive_local({
        let window = window.clone();
        move || window.fullscreen().get().is_some()
    });

    let reset_effect = RenderEffect::new({
        let wall = wall.clone();
        move |previous: Option<bool>| {
            let now_immersive = immersive.get();
            if previous == Some(true) && !now_immersive {
                wall.chat_open.set(false);
                wall.strip_peek.set(false);
                wall.controls_idle.set(false);
            }
            now_immersive
        }
    });
    let _reset_effect = StoredValue::new_local(reset_effect);

    let app_ref = NodeRef::new();
    let shortcut = RenderEffect::new(move |previous: Option<Option<WindowShortcut>>| {
        drop(previous);
        app_ref.get();
        app_ref.window_shortcut()
    });
    on_cleanup_local(move || drop(shortcut));

    let start_watch = UnsyncCallback::new({
        let state = state.clone();
        let wall = wall.clone();
        let intents = Rc::clone(&intents);
        let watch = Rc::clone(&watch);
        let video_slot = Arc::clone(&video_slot);
        let watch_device = Rc::clone(&watch_device);
        move |id: u64| {
            let channels = state.channels.get_untracked();
            wall.promote(&channels, id);
            mode.set(Mode::Watch);
            // Promote this channel to the focused anchor for seek/status
            // and chat, while audio routing stays with each stream's
            // Mute/Solo toggles. Watching attaches with no quality
            // named: the daemon resolves its best variant.
            let key = StreamKey::new(id, None);
            tracing::info!(target: "media", channel = key.channel, "watch start requested");
            let device = {
                let mut cell = watch_device.borrow_mut();
                if cell.is_none() {
                    match crate::decode::HwDevice::open_vaapi() {
                        Ok(opened) => *cell = Some(Arc::new(opened)),
                        Err(failure) => {
                            watch_status.set(format!("{failure}"));
                            return;
                        }
                    }
                }
                Arc::clone(cell.as_ref().expect("just opened"))
            };
            let mut opened: Option<StreamKey> = None;
            {
                let mut guard = watch.borrow_mut();
                let ws = guard.get_or_insert_with(|| WatchState {
                    players: HashMap::new(),
                    anchor: None,
                    started_at: std::time::Instant::now(),
                    saw_lane: false,
                    pending_seek: None,
                    last_heartbeat: std::time::Instant::now(),
                    last_sent_ms: None,
                    catch_up: CatchUp::default(),
                    live_edge_raw: None,
                    live_edge: None,
                });
                if ws.anchor.as_ref() != Some(&key) {
                    ws.anchor = Some(key.clone());
                    ws.started_at = std::time::Instant::now();
                    ws.saw_lane = false;
                    ws.pending_seek = None;
                    ws.last_heartbeat = std::time::Instant::now();
                    ws.last_sent_ms = None;
                }
                let audible = audible_ids(&wall, &wall.members(&channels)).contains(&id);
                match ws.players.get(&key) {
                    Some(player) => {
                        player.set_audible(audible);
                        player.set_gain(wall.gain_for(id));
                        player.set_pan(wall.pan_for(id));
                        video_slot
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .insert(key.clone(), Arc::clone(player.slot()));
                        opened = Some(key.clone());
                    }
                    None => match state.register_feed(&key) {
                        Some(feed) => {
                            match crate::decode::Player::start(feed, key.clone(), device, audible) {
                                Ok(player) => {
                                    player.set_gain(wall.gain_for(id));
                                    player.set_pan(wall.pan_for(id));
                                    video_slot
                                        .lock()
                                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                                        .insert(key.clone(), Arc::clone(player.slot()));
                                    wall.taps.borrow_mut().insert(id, player.tap());
                                    ws.players.insert(key.clone(), player);
                                    opened = Some(key.clone());
                                }
                                Err(failure) => {
                                    state.unregister_feed(&key);
                                    watch_status.set(format!("{failure}"));
                                }
                            }
                        }
                        None => watch_status.set("not connected to a backend".to_owned()),
                    },
                }
                if opened.is_some() {
                    watching.set(Some(key.clone()));
                    watch_status.set("starting…".to_owned());
                }
            }
            if let Some(key) = opened {
                intents.send(Request::StreamOpen {
                    key,
                    playback: StreamPlayback {
                        position: PlaybackPosition::Live,
                        rate: 1.0,
                        buffer_ms: 0,
                    },
                });
            }
        }
    });

    let stop_player = {
        let intents = Rc::clone(&intents);
        let state = state.clone();
        let watch = Rc::clone(&watch);
        let video_slot = Arc::clone(&video_slot);
        let wall = wall.clone();
        UnsyncCallback::new(move |()| {
            stop_watch(&watch, &intents, &video_slot, watching, &state, &wall);
            watch_status.set(String::new());
        })
    };
    let seek_live = {
        let intents = Rc::clone(&intents);
        let watch = Rc::clone(&watch);
        UnsyncCallback::new(move |()| {
            let mut guard = watch.borrow_mut();
            if let Some(current) = guard.as_mut()
                && let Some(key) = current.anchor.clone()
            {
                current.pending_seek = Some(PendingSeek::LiveEdge);
                intents.send(Request::StreamSeek {
                    key,
                    target: PlaybackPosition::Live,
                });
            }
        })
    };
    let seek_rel = {
        let state = state.clone();
        let intents = Rc::clone(&intents);
        let watch = Rc::clone(&watch);
        UnsyncCallback::new(move |delta: i64| {
            let mut guard = watch.borrow_mut();
            let Some(current) = guard.as_mut() else {
                return;
            };
            let Some(key) = current.anchor.clone() else {
                return;
            };
            let basis = current
                .players
                .get(&key)
                .and_then(crate::decode::Player::position)
                .or_else(|| {
                    state
                        .lanes
                        .get_untracked()
                        .iter()
                        .find(|lane| lane.with_untracked(|lane| lane.key == key))
                        .map(|lane| {
                            lane.with_untracked(|lane| i64::try_from(lane.position_ms).unwrap_or(0))
                        })
                });
            let target = u64::try_from((basis.unwrap_or(0) + delta).max(0)).unwrap_or(0);
            current.pending_seek = Some(PendingSeek::Precise(target));
            intents.send(Request::StreamSeek {
                key,
                target: PlaybackPosition::Absolute { pts_ms: target },
            });
        })
    };

    let view_state = ViewState {
        intents: Rc::clone(&intents),
        display: Rc::clone(&display),
        mode,
        rail_tab,
        narrow,
        now,
        filter,
        draft,
        word_draft,
        once_login,
        once_quality,
        pair_endpoint,
        pair_key,
        pair_code,
        record_dir_edit,
        record_dir_draft,
        start_watch,
        wall: wall.clone(),
        watching,
        watch_status,
        stop_player,
        seek_live,
        seek_rel,
    };

    {
        #[allow(
            clippy::too_many_arguments,
            reason = "every argument is one handle the tick owns for the window's life"
        )]
        fn arm_watch(
            state: UiState,
            intents: Rc<IntentSender>,
            watch: Rc<RefCell<Option<WatchState>>>,
            video_slot: Arc<Mutex<HashMap<StreamKey, Arc<crate::decode::VideoSlot>>>>,
            video_rect: Arc<Mutex<HashMap<u64, crate::renderer::VideoRect>>>,
            mode: RwSignal<Mode, LocalStorage>,
            watching: RwSignal<Option<StreamKey>, LocalStorage>,
            status: RwSignal<String, LocalStorage>,
            slot: Rc<RefCell<Option<zgui::view::TimeoutHandle>>>,
            delay: Duration,
            wall: Wall,
            device: Rc<RefCell<Option<Arc<crate::decode::HwDevice>>>>,
        ) {
            let next = Rc::clone(&slot);
            let state_next = state.clone();
            let intents_next = Rc::clone(&intents);
            let watch_next = Rc::clone(&watch);
            let slot_next = Arc::clone(&video_slot);
            let rect_next = Arc::clone(&video_rect);
            let wall_next = wall.clone();
            let device_next = Rc::clone(&device);
            let handle = set_timeout(delay, move || {
                watch_tick(
                    &state,
                    &intents,
                    &watch,
                    &video_slot,
                    &video_rect,
                    mode,
                    watching,
                    status,
                    &wall,
                    &device,
                );
                // Nothing is watched: stop. Every tick makes the window draw,
                // so an idle loop is never free. Starting a watch sets the
                // mode, and the effect below arms the loop again.
                if watch_next.borrow().is_none() {
                    rect_next
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .clear();
                    next.borrow_mut().take();
                    return;
                }
                // While a lane is watched the tick is the frame pacer:
                // it sets the status counters every pass, which is the
                // damage that makes the (otherwise damage-driven) UI
                // draw, and only a draw maps the slot's newest frame.
                // At the idle 250 ms cadence a 60 fps stream presents
                // at ~4 fps no matter how fast the decoder puts.
                let delay = if watch_next.borrow().is_some() {
                    Duration::from_millis(16)
                } else {
                    Duration::from_millis(250)
                };
                arm_watch(
                    state_next,
                    intents_next,
                    watch_next,
                    slot_next,
                    rect_next,
                    mode,
                    watching,
                    status,
                    next,
                    delay,
                    wall_next,
                    device_next,
                );
            });
            *slot.borrow_mut() = Some(handle);
        }
        // `start_watch` sets the mode every time, and setting a signal wakes
        // its effects even when the value is the same, so this is the only
        // thing that has to start the loop.
        let slot = Rc::new(RefCell::new(None));
        let wall = wall.clone();
        let state = state.clone();
        let intents = Rc::clone(&intents);
        let watch = Rc::clone(&watch);
        let video_slot = Arc::clone(&video_slot);
        let video_rect = Arc::clone(&video_rect);
        let watch_device = Rc::clone(&watch_device);
        let mode = view_state.mode;
        let start_tick = RenderEffect::new(move |_previous: Option<()>| {
            if mode.get() != Mode::Watch || slot.borrow().is_some() {
                return;
            }
            arm_watch(
                state.clone(),
                Rc::clone(&intents),
                Rc::clone(&watch),
                Arc::clone(&video_slot),
                Arc::clone(&video_rect),
                mode,
                watching,
                watch_status,
                Rc::clone(&slot),
                Duration::from_millis(16),
                wall.clone(),
                Rc::clone(&watch_device),
            );
        });
        let _start_tick = StoredValue::new_local(start_tick);
    }

    let maximized = window.maximized();
    let fullscreen = window.fullscreen();
    let escape_window = window.clone();
    let wall_escape = view_state.wall.clone();
    let dismiss = Rc::clone(&intents);
    let update = Rc::clone(&intents);
    let manage_state = state.clone();
    let manage_view = view_state.clone();
    let watch_state = state.clone();
    let watch_view = view_state.clone();
    let manage_mode = view_state.mode;
    let watch_mode = view_state.mode;

    view! {
        column(
            class = "app",
            class:immersive = move || immersive.get(),
            class:chat-open = move || view_state.wall.chat_open.get(),
            class:controls-idle = move || view_state.wall.controls_idle.get(),
            class:strip-peek = move || view_state.wall.strip_peek.get(),
            node_ref = app_ref,
            on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                if matches!(ev.key, Key::Named(NamedKey::Escape))
                    && escape_window.fullscreen().get_untracked().is_some()
                {
                    if wall_escape.chat_open.get_untracked() {
                        wall_escape.chat_open.set(false);
                    } else {
                        escape_window.set_fullscreen(None);
                    }
                    ev.prevent_default();
                }
            }
        ) {
            TopBar(
                logo_url = logo_url,
                state = state.clone(),
                view = view_state.clone()
            )

            if move || error_sig.get().is_some() {
                row(class = "error") {
                    text(class = "error__text") {{move || error_sig.get().unwrap_or_default()}}
                    spacer()
                    control(
                        class = "btn",
                        tabindex = Focus::Sequential,
                        on:click = {
                            let dismiss = Rc::clone(&dismiss);
                            move |_| {
                                dismiss.send(Request::ClearError);
                            }
                        }
                    ) {"Dismiss"}
                }
            }

            if move || offer.get().is_some() {
                row(class = "banner") {
                    text(class = "banner__text") {
                        {move || offer.get().map_or_else(String::new, |update| format!("Update to {}", update.version))}
                    }
                    spacer()
                    control(
                        class = "btn btn-dark",
                        tabindex = Focus::Sequential,
                        on:click = {
                            let update = Rc::clone(&update);
                            move |_| {
                                update.send(Request::ApplyUpdate);
                            }
                        }
                    ) {"Install"}
                }
            }

            if move || manage_mode.get() == Mode::Manage {
                ManageView(state = manage_state.clone(), view = manage_view.clone())
            }

            if move || watch_mode.get() == Mode::Watch {
                WatchView(state = watch_state.clone(), view = watch_view.clone())
            }

            Show(when = move || !maximized.get() && fullscreen.get().is_none()) {
                Grip(edge = ResizeEdge::North, class = "grip grip--n")
                Grip(edge = ResizeEdge::South, class = "grip grip--s")
                Grip(edge = ResizeEdge::West, class = "grip grip--w")
                Grip(edge = ResizeEdge::East, class = "grip grip--e")
                Grip(edge = ResizeEdge::NorthWest, class = "grip grip--nw")
                Grip(edge = ResizeEdge::NorthEast, class = "grip grip--ne")
                Grip(edge = ResizeEdge::SouthWest, class = "grip grip--sw")
                Grip(edge = ResizeEdge::SouthEast, class = "grip grip--se")
            }
        }
    }
}

/// One edge or corner the window can be resized from.
#[component]
fn Grip(
    /// Which side of the window this is.
    edge: ResizeEdge,
    /// Where it sits, and how large it is.
    class: &'static str,
) -> impl IntoView {
    let window = use_window();
    let cursor = cursor_for(edge);
    view! {
        box(
            class = class,
            on:pointer_down = window.resize_drag_handler(edge),
            on:pointer_enter = {
                let window = window.clone();
                move |_| window.set_cursor(cursor)
            },
            on:pointer_leave = move |_| window.set_cursor(CursorStyle::Default)
        ) {}
    }
}

/// What the pointer should look like over one edge.
const fn cursor_for(edge: ResizeEdge) -> CursorStyle {
    match edge {
        ResizeEdge::North | ResizeEdge::South => CursorStyle::ResizeNorthSouth,
        ResizeEdge::East | ResizeEdge::West => CursorStyle::ResizeEastWest,
        ResizeEdge::NorthWest | ResizeEdge::SouthEast => CursorStyle::ResizeNorthWestSouthEast,
        _ => CursorStyle::ResizeNorthEastSouthWest,
    }
}

#[component]
#[allow(
    clippy::needless_pass_by_value,
    clippy::redundant_clone,
    clippy::too_many_lines
)]
fn TopBar(logo_url: String, state: UiState, view: ViewState) -> impl IntoView {
    let window = use_window();
    let move_drag = window.move_drag_handler();
    let no_drag = window.no_drag_handler();
    let conn = state.conn;
    let pipelines = state.pipelines;
    let config = state.config;
    let mode = view.mode;
    let maximized = window.maximized();

    let pipeline_count = Signal::derive_local(move || pipelines.get().len());
    let rec_count = Signal::derive_local(move || {
        pipelines
            .get()
            .iter()
            .filter(|pipeline| pipeline.with(is_recorded))
            .count()
    });
    let status_label = Signal::derive_local(move || match conn.get() {
        ConnHealth::Connecting => "Daemon connecting",
        ConnHealth::Connected | ConnHealth::NoChannels => "Daemon connected",
    });
    let status_connected =
        Signal::derive_local(move || !matches!(conn.get(), ConnHealth::Connecting));
    let auth = state.auth;
    let avatars = state.avatars;
    // The auth view is authoritative (it follows the credential); the
    // cached config account is the fallback name when a snapshot has not
    // overtaken it yet, e.g. the identity behind "log in again".
    let account = Signal::derive_local(move || {
        auth.with(|auth| auth.account.as_ref().map(|account| account.login.clone()))
            .or_else(|| {
                config.with(|config| config.account.as_ref().map(|account| account.login.clone()))
            })
    });
    let signed_in = Signal::derive_local(move || auth.with(|auth| auth.account.is_some()));
    let login_phase = Signal::derive_local(move || auth.with(|auth| auth.phase.clone()));
    let pending =
        Signal::derive_local(move || matches!(login_phase.get(), LoginPhase::Pending { .. }));
    let authorizing =
        Signal::derive_local(move || matches!(login_phase.get(), LoginPhase::Authorizing));
    let login_again = Signal::derive_local(move || auth.with(|auth| auth.login_again));
    let account_name = Signal::derive_local(move || match login_phase.get() {
        LoginPhase::Pending { user_code, .. } => user_code.clone(),
        LoginPhase::Authorizing => "Signing in…".to_owned(),
        _ => account.get().unwrap_or_else(|| "Not signed in".to_owned()),
    });
    let login_label = Signal::derive_local(move || {
        if login_again.get() {
            "Log in again"
        } else {
            "Log in"
        }
    });
    let account_avatar_path = Signal::derive_local(move || {
        let id = auth
            .with(|auth| auth.account.as_ref().and_then(|account| account.avatar))
            .or_else(|| {
                config.with(|config| config.account.as_ref().and_then(|account| account.avatar))
            })?;
        avatars.with(|paths| paths.get(&id).cloned())
    });
    let account_initial = Signal::derive_local(move || {
        account
            .get()
            .and_then(|login| login.chars().next())
            .map_or_else(|| "?".to_owned(), |first| first.to_uppercase().collect())
    });
    // Open the verification page once per pending code, whichever surface
    // the user is looking at; the panels' "Open browser again" covers a
    // closed tab.
    let opened_uri = Rc::new(RefCell::new(String::new()));
    let browser_effect = RenderEffect::new({
        let opened_uri = Rc::clone(&opened_uri);
        move |_previous: Option<()>| {
            if let LoginPhase::Pending {
                verification_uri, ..
            } = &auth.with(|auth| auth.phase.clone())
                && *opened_uri.borrow() != *verification_uri
            {
                opened_uri.borrow_mut().clone_from(verification_uri);
                crate::notify::open_browser(verification_uri);
            }
        }
    });
    let _browser_effect = StoredValue::new_local(browser_effect);
    let intents = Rc::clone(&view.intents);
    let cancel_intents = Rc::clone(&intents);
    let login_intents = Rc::clone(&intents);

    let minimize = {
        let window = window.clone();
        move |_: &mut EventCx<'_, events::Click>| window.minimize()
    };
    let toggle_maximize = {
        let window = window.clone();
        move |_: &mut EventCx<'_, events::Click>| window.toggle_maximized()
    };
    let close = {
        let window = window.clone();
        move |_: &mut EventCx<'_, events::Click>| {
            #[cfg(windows)]
            {
                window.set_visible(false);
                release_hidden_memory();
            }
            #[cfg(not(windows))]
            {
                // No tray here: closing the window is quitting, so the
                // daemon goes down first (see tray Quit on Windows).
                crate::service::stop();
                window.close();
            }
        }
    };

    view! {
        row(class = "topbar", on:pointer_down = move_drag) {
            row(class = "topbar-left") {
                row(class = "brand") {
                    image(class = "logo-img", src = Some(logo_url))
                    text(class = "brand-name") {"Siphon"}
                }
                box(class = "brand-divider") {}
                row(class = "topbar-status", a11y:label = "Daemon status") {
                    box(class = "status-dot", class:connected = move || status_connected.get()) {}
                    text(class = "topbar-status__strong") {{move || status_label.get()}}
                    box(class = "status-sep status-count") {}
                    text(class = "status-count") {
                        {move || {
                            let count = pipeline_count.get();
                            format!("{count} pipeline{}", if count == 1 { "" } else { "s" })
                        }}
                    }
                    box(class = "status-sep status-count") {}
                    text(class = "status-count") {
                        {move || {
                            let count = rec_count.get();
                            format!("{count} recording{}", if count == 1 { "" } else { "s" })
                        }}
                    }
                }
            }

            row(class = "seg", a11y:role = Role::TabList, a11y:label = "Mode") {
                control(
                    class = "seg-btn",
                    class:on = move || mode.get() == Mode::Manage,
                    tabindex = Focus::Sequential,
                    on:pointer_down = no_drag,
                    on:click = move |_| mode.set(Mode::Manage)
                ) {"Manage"}
                control(
                    class = "seg-btn",
                    class:on = move || mode.get() == Mode::Watch,
                    tabindex = Focus::Sequential,
                    on:pointer_down = no_drag,
                    on:click = move |_| mode.set(Mode::Watch)
                ) {"Watch"}
            }

            row(class = "topbar-right") {
                row(class = "account-group") {
                    text(class = "account-name") {
                        {move || account_name.get()}
                    }
                    box(
                        class = "account-avatar",
                        class:signed-out = move || !signed_in.get()
                    ) {
                        if move || account_avatar_path.get().is_some() {
                            image(class = "avatar-img", src = move || account_avatar_path.get())
                        } else {
                            text {{move || account_initial.get()}}
                        }
                    }
                    if move || pending.get() {
                        control(
                            class = "btn",
                            tabindex = Focus::Sequential,
                            on:pointer_down = no_drag,
                            on:click = {
                                let intents = Rc::clone(&cancel_intents);
                                move |_| {
                                    intents.send(Request::LoginCancel);
                                }
                            }
                        ) {"Cancel"}
                    }
                    if move || !pending.get() && !authorizing.get() && !signed_in.get() {
                        control(
                            class = "btn",
                            tabindex = Focus::Sequential,
                            on:pointer_down = no_drag,
                            on:click = {
                                let intents = Rc::clone(&login_intents);
                                move |_| {
                                    intents.send(Request::LoginStart);
                                }
                            }
                        ) {{move || login_label.get()}}
                    }

                }
                row(class = "caption-btns") {
                    control(
                        class = "caption-btn",
                        tabindex = Focus::Sequential,
                        a11y:label = "Minimize",
                        on:pointer_down = no_drag,
                        on:click = minimize
                    ) {
                        vector(class = "caption-glyph", prop:svg = ICON_MINIMIZE)
                    }
                    control(
                        class = "caption-btn",
                        class:is-maximized = move || maximized.get(),
                        tabindex = Focus::Sequential,
                        a11y:label = "Maximize",
                        on:pointer_down = no_drag,
                        on:click = toggle_maximize
                    ) {
                        vector(class = "caption-glyph glyph-max", prop:svg = ICON_MAXIMIZE)
                        vector(class = "caption-glyph glyph-restore", prop:svg = ICON_RESTORE)
                    }
                    control(
                        class = "caption-btn caption-close",
                        tabindex = Focus::Sequential,
                        a11y:label = "Close",
                        on:pointer_down = no_drag,
                        on:click = close
                    ) {
                        vector(class = "caption-glyph", prop:svg = ICON_CLOSE)
                    }
                }
            }
        }
    }
}

#[component]
fn ListThumb() -> impl IntoView {
    let context = ScrollAreaContext::current();
    let element = NodeRef::new();
    let metrics = Signal::derive_local(move || {
        let position = context?.position();
        let scale = element.scale();
        let scale = if scale > 0.0 { scale } else { 1.0 };
        let extent = position.content_size.height.0 / scale;
        let viewport = position.scrollport.height.0 / scale;
        let offset = position.offset.y.0 / scale;
        (extent > viewport + 0.5).then(|| {
            let height = (viewport * viewport / extent).max(24.0);
            let top = offset / (extent - viewport) * (viewport - height);
            (top, height)
        })
    });
    view! {
        box(
            node_ref = element,
            class = "list-thumb",
            class:hidden = move || metrics.get().is_none(),
            a11y:hidden = true,
            style:top = move || metrics.get().map(|(top, _)| format!("{top:.1}px")),
            style:height = move || metrics.get().map(|(_, height)| format!("{height:.1}px")),
        )
    }
}

#[component]
#[allow(
    clippy::needless_pass_by_value,
    clippy::redundant_clone,
    clippy::too_many_lines
)]
fn ManageView(state: UiState, view: ViewState) -> impl IntoView {
    let channels = state.channels;
    let pending = state.pending;
    let count_note = Signal::derive_local(move || {
        let list = channels.get();
        let live = list
            .iter()
            .filter(|row| row.with_untracked(|c| c.live))
            .count();
        let total = list.len() + pending.get().len();
        format!("{live} live · {total} total")
    });
    let add_login: Rc<dyn Fn()> = {
        let intents = Rc::clone(&view.intents);
        let draft = view.draft;
        Rc::new(move || {
            let login = draft
                .get_untracked()
                .trim()
                .trim_start_matches('@')
                .to_owned();
            if login.is_empty() {
                return;
            }
            intents.send(Request::AddLogin { login });
            draft.set(String::new());
        })
    };
    let clamp_login = UnsyncCallback::new({
        let draft = view.draft;
        move |value: String| {
            if value.chars().count() > 25 {
                draft.set(value.chars().take(25).collect());
            }
        }
    });

    let filter = view.filter;
    let draft = view.draft;
    let rail_tab = view.rail_tab;
    let narrow = view.narrow;
    let row_state = state.clone();
    let row_view = view.clone();
    let recordings_state = state.clone();
    let recordings_view = view.clone();
    let notifications_state = state.clone();
    let notifications_view = view.clone();
    let settings_state = state.clone();
    let settings_view = view.clone();

    view! {
        column(class = "manage-view") {
            column(class = "manage-wrap") {
                row(class = "manage-grid") {
                    column(class = "panel channels-panel") {
                        row(class = "toolbar") {
                            row(class = "toolbar__title") {
                                text(class = "panel-title") {"Channels"}
                                text(class = "head-note") {{move || count_note.get()}}
                            }
                            Input(
                                value = filter,
                                placeholder = "Filter channels",
                                class = "filter-input",
                                on:key_down = move |ev| {
                                    if matches!(ev.key, Key::Named(NamedKey::Escape)) {
                                        filter.set(String::new());
                                        ev.prevent_default();
                                    }
                                }
                            )
                            row(class = "add-form") {
                                Input(
                                    value = draft,
                                    placeholder = "Add channel login",
                                    class = "add-input",
                                    on_change = clamp_login,
                                    on:key_down = {
                                        let add_login = Rc::clone(&add_login);
                                        move |ev| on_enter(ev, || add_login())
                                    }
                                )
                                control(
                                    class = "btn btn-dark",
                                    tabindex = Focus::Sequential,
                                    on:click = {
                                        let add_login = Rc::clone(&add_login);
                                        move |_| add_login()
                                    }
                                ) {"Add channel"}
                            }
                        }
                        if move || !narrow.get() {
                            row(class = "channel-head") {
                                text(class = "channel-head__name") {"Channel"}
                                row(class = "ch-toggles") {
                                    text(class = "channel-head__cell") {"Live alert"}
                                    text(class = "channel-head__cell") {"Title alert"}
                                    text(class = "channel-head__cell") {"Record"}
                                }
                                text(class = "channel-head__state") {"Last live"}
                                box(class = "channel-head__end") {}
                            }
                        }
                        ScrollArea(class = "scrollable channels") {
                            column(class = "list") {
                                for channel in move || {
                                    let needle = filter.get().trim().to_lowercase();
                                    (*channels.get())
                                        .iter()
                                        .filter(|row| row.with_untracked(|c| matches_filter(c, &needle)))
                                        .copied()
                                        .collect::<Vec<_>>()
                                }, key = |channel: &RwSignal<ChannelView, LocalStorage>| channel.get_untracked().id {
                                    ChannelRow(
                                        state = row_state.clone(),
                                        view = row_view.clone(),
                                        channel = channel
                                    )
                                }
                                for login in move || {
                                    let needle = filter.get().trim().to_lowercase();
                                    (*pending.get())
                                        .iter()
                                        .filter(|login| needle.is_empty() || login.to_lowercase().contains(&needle))
                                        .cloned()
                                        .collect::<Vec<_>>()
                                }, key = |login: &String| login.clone() {
                                    row(class = "channel-row pending") {
                                        box(class = "status-ball is-offline") {}
                                        column(class = "ch-main") {
                                            text(class = "ch-name") {{login.clone()}}
                                            text(class = "ch-meta") {"resolving…"}
                                        }
                                    }
                                }
                                if move || channels.get().is_empty() && pending.get().is_empty() {
                                    text(class = "empty-row") {
                                        "No channels yet. Add a Twitch login above to follow a channel."
                                    }
                                }
                                if move || {
                                    let needle = filter.get().trim().to_lowercase();
                                    if needle.is_empty() || (channels.get().is_empty() && pending.get().is_empty()) {
                                        return false;
                                    }
                                    let matched = channels.get().iter().any(|row| {
                                        row.with_untracked(|c| matches_filter(c, &needle))
                                    });
                                    !matched && !pending.get().iter().any(|login| login.to_lowercase().contains(&needle))
                                } {
                                    text(class = "empty-row") {
                                        {move || format!("No channels match “{}”.", filter.get().trim())}
                                    }
                                }
                            }
                            ListThumb()
                        }
                    }

                    column(class = "desk-right") {
                        row(class = "right-tabs", a11y:role = Role::TabList, a11y:label = "Right column tabs") {
                            control(
                                class = "right-tab-btn",
                                class:on = move || rail_tab.get() == RailTab::Recordings,
                                tabindex = Focus::Sequential,
                                on:click = move |_| rail_tab.set(RailTab::Recordings)
                            ) {"Recordings"}
                            control(
                                class = "right-tab-btn",
                                class:on = move || rail_tab.get() == RailTab::Notifications,
                                tabindex = Focus::Sequential,
                                on:click = move |_| rail_tab.set(RailTab::Notifications)
                            ) {"Notifications"}
                            control(
                                class = "right-tab-btn",
                                class:on = move || rail_tab.get() == RailTab::Settings,
                                tabindex = Focus::Sequential,
                                on:click = move |_| rail_tab.set(RailTab::Settings)
                            ) {"Settings"}
                        }
                        if move || rail_tab.get() == RailTab::Recordings {
                            RecordingsPanel(state = recordings_state.clone(), view = recordings_view.clone())
                        }
                        if move || rail_tab.get() == RailTab::Notifications {
                            NotificationsPanel(state = notifications_state.clone(), view = notifications_view.clone())
                        }
                        if move || rail_tab.get() == RailTab::Settings {
                            SettingsPanel(state = settings_state.clone(), view = settings_view.clone())
                        }
                    }
                }
            }
        }
    }
}

#[component]
#[allow(
    clippy::needless_pass_by_value,
    clippy::redundant_clone,
    clippy::too_many_lines
)]
fn ChannelRow(
    state: UiState,
    view: ViewState,
    channel: RwSignal<ChannelView, LocalStorage>,
) -> impl IntoView {
    let id = channel.get_untracked().id;
    let display_name = Signal::derive_local(move || {
        channel.with(|c| {
            if c.display_name.is_empty() {
                c.login.clone()
            } else {
                c.display_name.clone()
            }
        })
    });
    let login = Signal::derive_local(move || channel.with(login_note));
    let initials = Signal::derive_local(move || initials(&display_name.get()));
    let avatar_path = Signal::derive_local(move || {
        let id = channel.with(|c| c.avatar)?;
        state.avatars.with(|paths| paths.get(&id).cloned())
    });
    let hue = Signal::derive_local(move || channel.with(|c| chat_hue(c.chat_color)));
    let avatar_bg = Signal::derive_local(move || format!("oklch(0.540 0.110 {:.1})", hue.get()));
    let live = Signal::derive_local(move || channel.with(|c| c.live));
    let recording = Signal::derive_local(move || {
        state.pipelines.get().iter().any(|pipeline| {
            pipeline.with(|pipeline| pipeline.key.channel == id && is_recording(pipeline))
        })
    });
    let error =
        Signal::derive_local(move || channel.with(|c| channel_error(c, &state.pipelines.get())));
    let pinned = Signal::derive_local(move || state.pins.get().contains(&id));
    let title = Signal::derive_local(move || {
        channel
            .with(|c| c.title.clone())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| "No title".to_owned())
    });
    let meta = Signal::derive_local(move || {
        if let Some(error) = error.get() {
            return error;
        }
        let now = view.now.get();
        channel.with(|c| {
            if c.live {
                let game = c
                    .game
                    .clone()
                    .filter(|game| !game.is_empty())
                    .unwrap_or_else(|| "No game".to_owned());
                let mut parts = vec![game];
                if let Some(viewers) = c.viewers {
                    parts.push(format!(
                        "{} viewer{}",
                        format_count(viewers),
                        if viewers == 1 { "" } else { "s" }
                    ));
                }
                if let Some(points) = c.points
                    && let Some(streak) = points.streak_value
                {
                    parts.push(format!("🔥 {streak}"));
                }
                if let Some(collab) = c.collaboration_viewers {
                    parts.push(format!("Collab {}", format_count(collab)));
                }
                if let Some(start) = c.stream_start_ms {
                    parts.push(format!("up {}", format_uptime(now - start)));
                }
                parts.join(" · ")
            } else {
                offline_line(c)
            }
        })
    });
    // The right-hand column of an offline row: when it was last live.
    let last_live = Signal::derive_local(move || {
        let now = view.now.get();
        channel
            .with(|c| c.last_live_ms)
            .map_or_else(|| "Unknown".to_owned(), |at| format_ago(at, now))
    });

    let prefs = Signal::derive_local(move || state.settings.with(|settings| settings.channel(id)));
    let notify_live = Binding::controlled(Signal::derive_local(move || prefs.get().notify_live), {
        let state = state.clone();
        move |on: bool| {
            state.set_channel_prefs(id, |prefs| {
                prefs.notify_live = on;
            });
        }
    });
    let notify_titles =
        Binding::controlled(Signal::derive_local(move || prefs.get().notify_titles), {
            let state = state.clone();
            move |on: bool| {
                state.set_channel_prefs(id, |prefs| {
                    prefs.notify_titles = on;
                });
            }
        });
    let record = Binding::controlled(Signal::derive_local(move || channel.with(|c| c.record)), {
        let intents = Rc::clone(&view.intents);
        move |on: bool| {
            intents.send(Request::SetRecord {
                channel: id,
                record: on,
            });
        }
    });

    let narrow = view.narrow;
    let pin_click = {
        let state = state.clone();
        move |_: &mut EventCx<'_, events::Click>| state.toggle_pin(id)
    };
    let toasts = use_toaster();
    let remove_click = {
        let intents = Rc::clone(&view.intents);
        move |_: &mut EventCx<'_, events::Click>| {
            remove_channel(Rc::clone(&intents), &channel.get_untracked(), toasts);
        }
    };
    let pin_select = UnsyncCallback::new({
        let state = state.clone();
        move |()| state.toggle_pin(id)
    });
    let remove_select = UnsyncCallback::new({
        let intents = Rc::clone(&view.intents);
        move |()| remove_channel(Rc::clone(&intents), &channel.get_untracked(), toasts)
    });
    let start_watch = view.start_watch;

    view! {
        ContextMenu {
            ContextMenuTrigger(class = "channel") {
                row(
                    class = "channel-row",
                    class:narrow = move || narrow.get(),
                    class:is-error = move || error.get().is_some(),
                ) {
                    box(
                        class = "avatar",
                        style:background-color = move || Some(avatar_bg.get())
                    ) {
                        if move || avatar_path.get().is_some() {
                            image(class = "avatar-img", src = move || avatar_path.get())
                        } else {
                            text {{move || initials.get()}}
                        }
                    }
                    column(class = "ch-main") {
                        row(class = "ch-name-line") {
                            text(class = "ch-name") {{move || display_name.get()}}
                            if move || login.get().is_some() {
                                text(class = "ch-login") {
                                    {move || login.get().map_or_else(String::new, |login| format!("@{login}"))}
                                }
                            }
                            if move || live.get() {
                                text(class = "badge badge-live") {"Live"}
                            }
                            if move || recording.get() {
                                text(class = "badge badge-rec") {"Recording"}
                            }
                            if move || error.get().is_some() {
                                text(class = "badge badge-error") {"Error"}
                            }
                            control(
                                class = "pin-btn",
                                class:is-pinned = move || pinned.get(),
                                tabindex = Focus::Sequential,
                                a11y:label = move || if pinned.get() { "Unpin" } else { "Pin" },
                                on:click = pin_click
                            ) {
                                if move || pinned.get() {
                                    vector(class = "icon", prop:svg = ICON_PIN_FILLED)
                                } else {
                                    vector(class = "icon", prop:svg = ICON_PIN)
                                }
                            }
                        }
                        if move || live.get() {
                            text(class = "ch-title") {{move || title.get()}}
                        }
                        text(
                            class = "ch-meta",
                            class:err-meta = move || error.get().is_some()
                        ) {{move || meta.get()}}
                    }
                    row(class = "ch-toggles") {
                        column(class = "toggle-unit") {
                            Switch(size = SwitchSize::Sm, checked = notify_live, a11y:label = "Live alert")
                            if move || narrow.get() {
                                text(class = "toggle-caption") {"Live alert"}
                            }
                        }
                        column(class = "toggle-unit") {
                            Switch(size = SwitchSize::Sm, checked = notify_titles, a11y:label = "Title alert")
                            if move || narrow.get() {
                                text(class = "toggle-caption") {"Title alert"}
                            }
                        }
                        column(class = "toggle-unit") {
                            Switch(size = SwitchSize::Sm, checked = record, a11y:label = "Record")
                            if move || narrow.get() {
                                text(class = "toggle-caption") {"Record"}
                            }
                        }
                    }
                    if move || live.get() {
                        control(
                            class = "watch-row-btn",
                            tabindex = Focus::Sequential,
                            a11y:label = move || format!("Watch {}", display_name.get()),
                            on:click = move |_| start_watch.run(id)
                        ) {
                            vector(class = "icon", prop:svg = ICON_PLAY)
                            text {"Watch"}
                        }
                    } else {
                        text(class = "row-status-word") {{move || last_live.get()}}
                    }
                    control(
                        class = "row-remove-btn",
                        tabindex = Focus::Sequential,
                        a11y:label = move || format!("Remove {}", display_name.get()),
                        on:click = remove_click
                    ) {
                        text {"×"}
                    }
                }
            }
            ContextMenuContent {
                if move || pinned.get() {
                    MenuItem(on_select = pin_select) {"Unpin"}
                } else {
                    MenuItem(on_select = pin_select) {"Pin to top"}
                }
                MenuSeparator()
                MenuItem(destructive = true, on_select = remove_select) {
                    "Remove channel"
                }
            }
        }
    }
}

/// Removes a channel and offers the undo that makes it safe.
fn remove_channel(intents: Rc<IntentSender>, view: &ChannelView, toasts: Option<ToastQueue>) {
    let id = view.id;
    let name = if view.display_name.is_empty() {
        view.login.clone()
    } else {
        view.display_name.clone()
    };
    intents.send(Request::RemoveChannel(id));
    let Some(toasts) = toasts else {
        return;
    };
    let login = view.login.clone();
    toasts.push(
        Toast::new(format!("Removed {name}"))
            .duration(Duration::from_secs(8))
            .action("Undo", move || {
                intents.send(Request::AddLogin {
                    login: login.clone(),
                });
            }),
    );
}

#[component]
#[allow(
    clippy::needless_pass_by_value,
    clippy::redundant_clone,
    clippy::too_many_lines
)]
fn RecordingsPanel(state: UiState, view: ViewState) -> impl IntoView {
    let pipelines = state.pipelines;
    let config = state.config;
    let record_once: Rc<dyn Fn()> = {
        let intents = Rc::clone(&view.intents);
        let settings = state.settings;
        let login_draft = view.once_login;
        let quality_draft = view.once_quality;
        Rc::new(move || {
            let login = login_draft.get_untracked().trim().to_lowercase();
            if login.is_empty() {
                return;
            }
            // A typed quality (a variant id, or a height token) wins; an
            // empty field falls back to the preferred-quality setting,
            // whose height token the daemon resolves at or below its cap.
            let typed = quality_draft.get_untracked().trim().to_owned();
            let quality = if typed.is_empty() {
                settings.get_untracked().preferred_quality.quality_ref()
            } else {
                Some(siphon_shared::riffle::QualityRef::exact(&typed))
            };
            intents.send(Request::RecordOnce { login, quality });
            login_draft.set(String::new());
        })
    };
    let portrait = Binding::controlled(
        Signal::derive_local(move || config.with(|config| config.record_dual_format)),
        {
            let intents = Rc::clone(&view.intents);
            move |on: bool| {
                intents.send(Request::SetRecordDualFormat(on));
            }
        },
    );
    let login_draft = view.once_login;
    let quality_draft = view.once_quality;
    let row_state = state.clone();
    let row_view = view.clone();

    view! {
        column(class = "right-tab-panel") {
            ScrollArea(class = "scrollable") {
                column(class = "list") {
                    for pipeline in move || recordings(&pipelines.get()), key = |pipeline: &RwSignal<PipelineView, LocalStorage>| {
                        let key = pipeline.get_untracked().key;
                        (key.channel, key.quality)
                    } {
                        RecordingRow(
                            state = row_state.clone(),
                            view = row_view.clone(),
                            pipeline = pipeline
                        )
                    }
                    if move || recordings(&pipelines.get()).is_empty() {
                        text(class = "empty-row") {
                            "No recording is running. Enter a channel below and press Record, or turn Record on in Channels."
                        }
                    }
                }
                ListThumb()
            }
            row(class = "adhoc-record-form") {
                Input(
                    value = login_draft,
                    placeholder = "Record a channel once",
                    class = "adhoc-input",
                    on:key_down = {
                        let record_once = Rc::clone(&record_once);
                        move |ev| on_enter(ev, || record_once())
                    }
                )
                Input(
                    value = quality_draft,
                    placeholder = "Quality",
                    class = "adhoc-quality-input",
                    on:key_down = {
                        let record_once = Rc::clone(&record_once);
                        move |ev| on_enter(ev, || record_once())
                    }
                )
                row(class = "adhoc-portrait") {
                    Switch(size = SwitchSize::Sm, checked = portrait)
                    text(class = "adhoc-portrait__text") {"Portrait also"}
                }
                control(
                    class = "btn",
                    tabindex = Focus::Sequential,
                    on:click = move |_| record_once()
                ) {"Record"}
            }
        }
    }
}

#[component]
#[allow(
    clippy::needless_pass_by_value,
    clippy::redundant_clone,
    clippy::too_many_lines
)]
fn RecordingRow(
    state: UiState,
    view: ViewState,
    pipeline: RwSignal<PipelineView, LocalStorage>,
) -> impl IntoView {
    let key = pipeline.get_untracked().key;
    let channels = state.channels;
    let config = state.config;
    let login = Signal::derive_local(move || {
        login_for(channels, pipeline.with(|pipeline| pipeline.key.channel))
    });
    let hue = Signal::derive_local(move || {
        let channel_id = pipeline.with(|pipeline| pipeline.key.channel);
        channels
            .get()
            .iter()
            .find(|row| row.with_untracked(|channel| channel.id == channel_id))
            .map_or_else(
                || fallback_hue(channel_id),
                |row| row.with(|channel| chat_hue(channel.chat_color)),
            )
    });
    let avatar_path = Signal::derive_local(move || {
        let channel_id = pipeline.with(|pipeline| pipeline.key.channel);
        let avatar = channels
            .get()
            .iter()
            .find(|row| row.with_untracked(|channel| channel.id == channel_id))
            .and_then(|row| row.with(|channel| channel.avatar))?;
        state.avatars.with(|paths| paths.get(&avatar).cloned())
    });
    let avatar_bg = Signal::derive_local(move || format!("oklch(0.523 0.111 {:.1})", hue.get()));
    let title_line = Signal::derive_local(move || {
        let pipeline = pipeline.get();
        let login = login.get();
        let title = pipeline.title.trim();
        if title.is_empty() {
            login
        } else {
            format!("{login} · {title}")
        }
    });
    let active = Signal::derive_local(move || {
        pipeline.with(|pipeline| {
            pipeline.recording || pipeline.disk.as_ref().is_some_and(|disk| disk.active)
        })
    });
    let failed = Signal::derive_local(move || {
        pipeline.with(|pipeline| {
            pipeline
                .disk
                .as_ref()
                .and_then(|disk| disk.last_error.clone())
                .or_else(|| pipeline.last_error.clone())
                .or_else(|| {
                    (pipeline.state == PipelineState::Failed).then(|| "pipeline failed".to_owned())
                })
        })
    });
    let has_disk = Signal::derive_local(move || pipeline.with(|pipeline| pipeline.disk.is_some()));
    let status_text = Signal::derive_local(move || {
        if failed.get().is_some() {
            "Failed".to_owned()
        } else if active.get() {
            "Recording now".to_owned()
        } else if has_disk.get() {
            "Complete".to_owned()
        } else {
            "Stopped".to_owned()
        }
    });
    let meta_line = Signal::derive_local(move || {
        let pipeline = pipeline.get();
        let quality = pipeline
            .key
            .quality
            .as_ref()
            .map(ToString::to_string)
            .or_else(|| pipeline.variant.clone())
            .unwrap_or_else(|| "best".to_owned());
        match &pipeline.disk {
            Some(disk) => {
                let bytes = format_bytes(disk.bytes);
                let position = format_duration_ms(disk.position_ms);
                if pipeline.recording || disk.active {
                    format!("{position} · {bytes} and growing · {quality}")
                } else {
                    format!("{position} · {bytes} · {quality}")
                }
            }
            None => quality,
        }
    });
    let progress_width = Signal::derive_local(move || {
        // A live recording has no known end, so the bar is full while it
        // writes and never pretends to be a percentage.
        if active.get() || (has_disk.get() && failed.get().is_none()) {
            "100%".to_owned()
        } else {
            "0%".to_owned()
        }
    });
    let dual = Signal::derive_local(move || config.with(|config| config.record_dual_format));
    let initials_sig = Signal::derive_local(move || initials(&login.get()));
    let stop_key = key.clone();
    let stop = UnsyncCallback::new({
        let intents = Rc::clone(&view.intents);
        move |()| {
            intents.send(Request::PipelineStop {
                key: stop_key.clone(),
                force: false,
            });
        }
    });

    view! {
        column(class = "recording") {
            row(class = "rec-row") {
                box(
                    class = "avatar rec-avatar",
                    style:background-color = move || Some(avatar_bg.get())
                ) {
                    if move || avatar_path.get().is_some() {
                        image(class = "avatar-img", src = move || avatar_path.get())
                    } else {
                        text {{move || initials_sig.get()}}
                    }
                }
                column(class = "rec-main") {
                    text(class = "rec-title") {{move || title_line.get()}}
                    text(class = "rec-meta") {{move || meta_line.get()}}
                    row(
                        class = "rec-status",
                        class:writing = move || active.get() && failed.get().is_none(),
                        class:done = move || !active.get() && has_disk.get() && failed.get().is_none(),
                        class:failed = move || failed.get().is_some(),
                        class:idle = move || !active.get() && !has_disk.get() && failed.get().is_none()
                    ) {
                        text {{move || status_text.get()}}
                        text(class = "orient-tag") {"16:9"}
                        if move || dual.get() {
                            text(class = "orient-tag") {"9:16"}
                        }
                    }
                    if move || failed.get().is_some() {
                        text(class = "rec-error") {{move || failed.get().unwrap_or_default()}}
                    }
                    box(class = "rec-bar") {
                        box(
                            class = "rec-bar__fill",
                            class:writing = move || active.get(),
                            style:width = move || Some(progress_width.get())
                        ) {}
                    }
                }
                if move || active.get() {
                    control(
                        class = "rec-stop-btn",
                        tabindex = Focus::Sequential,
                        a11y:label = "Stop recording",
                        on:click = move |_| stop.run(())
                    ) {"Stop"}
                }
            }
        }
    }
}

#[component]
#[allow(
    clippy::needless_pass_by_value,
    clippy::redundant_clone,
    clippy::too_many_lines
)]
fn NotificationsPanel(state: UiState, view: ViewState) -> impl IntoView {
    let notices = state.notices;
    let logs = state.logs;
    let conn = state.conn;
    let pipelines = state.pipelines;
    let notice_count = Signal::derive_local(move || notices.get().len());
    let logs_note = Signal::derive_local(move || {
        let conn = conn.get();
        let pipelines = pipelines.get();
        let count = pipelines.len();
        let writing = pipelines
            .iter()
            .filter(|pipeline| pipeline.with(is_recorded))
            .count();
        format!(
            "{} · {count} pipeline{} · {writing} writing",
            conn_label(conn),
            if count == 1 { "" } else { "s" }
        )
    });
    let now = view.now;

    view! {
        column(class = "right-tab-panel") {
            ScrollArea(class = "scrollable") {
                column(class = "merged-body") {
                    row(class = "merged-subhead") {
                        text {"Notifications"}
                        spacer()
                        text(class = "head-note") {{move || format!("{} recent", notice_count.get())}}
                    }
                    if move || notices.get().is_empty() {
                        text(class = "notif-empty") {"No notifications yet."}
                    }
                    for note in move || (*notices.get()).clone().into_iter().rev().collect::<Vec<_>>(), key = |note: &crate::riffle::Notice| note.id {
                        NotificationRow(note = note, now = now)
                    }
                    row(class = "merged-subhead") {
                        text {"Logs"}
                        spacer()
                        text(class = "head-note") {{move || logs_note.get()}}
                    }
                    column(class = "utility-body") {
                        if move || logs.get().is_empty() {
                            text(class = "empty-row") {"No log lines yet."}
                        }
                        for entry in move || (*logs.get()).clone().into_iter().rev().collect::<Vec<_>>(), key = |entry: &LogEntry| entry.seq {
                            text(
                                class = "log-line",
                                class:warn = entry.level == LogLevel::Error
                            ) {{format!("[{}] {}", entry.target, entry.message)}}
                        }
                    }
                }
                ListThumb()
            }
        }
    }
}

#[component]
#[allow(clippy::needless_pass_by_value)]
fn NotificationRow(note: crate::riffle::Notice, now: RwSignal<i64, LocalStorage>) -> impl IntoView {
    let is_live = note.summary.ends_with("is LIVE");
    let is_changed = note.summary.contains(" changed");
    let icon_class = if is_live {
        "notif-icon live"
    } else {
        "notif-icon"
    };
    let glyph = if is_changed { "✎" } else { "●" };
    let summary = note.summary;
    let body = RwSignal::new_local(note.body);
    let at = note.at_ms;
    view! {
        row(class = "notif-row") {
            box(class = icon_class) {
                text {{glyph}}
            }
            column(class = "notif-text") {
                text(class = "notif-summary") {{summary}}
                if move || !body.get().is_empty() {
                    text(class = "notif-body") {{move || body.get()}}
                }
            }
            text(class = "notif-time") {{move || format_ago(at, now.get())}}
        }
    }
}

#[component]
#[allow(
    clippy::needless_pass_by_value,
    clippy::redundant_clone,
    clippy::too_many_lines
)]
fn SettingsPanel(state: UiState, view: ViewState) -> impl IntoView {
    let settings = state.settings;
    let config = state.config;
    let display = Rc::clone(&view.display);

    let add_word: Rc<dyn Fn()> = {
        let state = state.clone();
        let draft = view.word_draft;
        Rc::new(move || {
            let word = draft.get_untracked().trim().to_owned();
            if word.is_empty() {
                return;
            }
            state.add_word(&word);
            draft.set(String::new());
        })
    };
    let filter_count = Signal::derive_local(move || {
        let count = settings.with(|settings| settings.notifications.filtered_words.len());
        if count == 0 {
            String::new()
        } else {
            format!("{count} word{}", if count == 1 { "" } else { "s" })
        }
    });
    let dir_note = Signal::derive_local(move || {
        config.with(|config| {
            config
                .record_dir
                .clone()
                .filter(|dir| !dir.is_empty())
                .unwrap_or_else(|| "Not set".to_owned())
        })
    });
    let change_dir = {
        let config = state.config;
        let edit = view.record_dir_edit;
        let draft = view.record_dir_draft;
        move |_: &mut EventCx<'_, events::Click>| {
            let current = config.with(|config| config.record_dir.clone().unwrap_or_default());
            draft.set(current);
            edit.set(true);
        }
    };
    let save_dir: Rc<dyn Fn()> = {
        let intents = Rc::clone(&view.intents);
        let edit = view.record_dir_edit;
        let draft = view.record_dir_draft;
        Rc::new(move || {
            let path = draft.get_untracked().trim().to_owned();
            intents.send(Request::SetRecordDir((!path.is_empty()).then_some(path)));
            edit.set(false);
        })
    };
    let clear_dir: Rc<dyn Fn()> = {
        let intents = Rc::clone(&view.intents);
        let edit = view.record_dir_edit;
        Rc::new(move || {
            intents.send(Request::SetRecordDir(None));
            edit.set(false);
        })
    };

    let hdr_value = Binding::controlled(
        Signal::derive_local({
            let display = Rc::clone(&display);
            move || display.get().hdr.label().to_owned()
        }),
        {
            let display = Rc::clone(&display);
            move |label: String| {
                if let Some(mode) = HdrMode::from_label(&label) {
                    let current = display.present();
                    display.set(mode, current.tearing);
                }
            }
        },
    );
    let preferred_quality = Binding::controlled(
        Signal::derive_local(move || {
            settings.with(|settings| settings.preferred_quality.label().to_owned())
        }),
        move |label: String| {
            if let Some(quality) = PreferredQuality::from_label(&label) {
                crate::settings::update(settings, |settings| {
                    settings.preferred_quality = quality;
                });
            }
        },
    );
    let vrr = Binding::controlled(
        Signal::derive_local({
            let display = Rc::clone(&display);
            move || display.get().tearing
        }),
        {
            let display = Rc::clone(&display);
            move |on: bool| {
                let current = display.present();
                display.set(current.hdr, on);
            }
        },
    );
    let title_changes = Binding::controlled(
        Signal::derive_local(move || {
            settings.with(|settings| settings.notifications.title_changes)
        }),
        move |on: bool| {
            crate::settings::update(settings, |settings| {
                settings.notifications.title_changes = on;
            });
        },
    );
    let silent = Binding::controlled(
        Signal::derive_local(move || settings.with(|settings| !settings.notifications.sound)),
        move |on: bool| {
            crate::settings::update(settings, |settings| {
                settings.notifications.sound = !on;
            });
        },
    );
    let portrait = Binding::controlled(
        Signal::derive_local(move || config.with(|config| config.record_dual_format)),
        {
            let intents = Rc::clone(&view.intents);
            move |on: bool| {
                intents.send(Request::SetRecordDualFormat(on));
            }
        },
    );
    let third_party_emotes = Binding::controlled(
        Signal::derive_local(move || config.with(|config| config.chat_third_party_emotes)),
        {
            let intents = Rc::clone(&view.intents);
            move |on: bool| {
                intents.send(Request::SetThirdPartyEmotes(on));
            }
        },
    );
    let watchpoints_active = Binding::controlled(
        Signal::derive_local(move || config.with(|config| config.watchpoints_active)),
        {
            let intents = Rc::clone(&view.intents);
            move |on: bool| {
                intents.send(Request::SetWatchpointsActive(on));
            }
        },
    );
    let chat_timestamps = Binding::controlled(
        Signal::derive_local(move || settings.with(|settings| settings.chat.show_timestamps)),
        move |on: bool| {
            crate::settings::update(settings, |settings| {
                settings.chat.show_timestamps = on;
            });
        },
    );
    let auth = state.auth;
    let avatars = state.avatars;
    let account = Signal::derive_local(move || {
        auth.with(|auth| auth.account.as_ref().map(|account| account.login.clone()))
            .or_else(|| {
                config.with(|config| config.account.as_ref().map(|account| account.login.clone()))
            })
    });
    let signed_in = Signal::derive_local(move || auth.with(|auth| auth.account.is_some()));
    let login_phase = Signal::derive_local(move || auth.with(|auth| auth.phase.clone()));
    let login_again = Signal::derive_local(move || auth.with(|auth| auth.login_again));
    let pending =
        Signal::derive_local(move || matches!(login_phase.get(), LoginPhase::Pending { .. }));
    let authorizing =
        Signal::derive_local(move || matches!(login_phase.get(), LoginPhase::Authorizing));
    let account_name = Signal::derive_local(move || match login_phase.get() {
        LoginPhase::Pending { .. } => "Waiting for approval".to_owned(),
        LoginPhase::Authorizing => "Signing in…".to_owned(),
        _ => account.get().unwrap_or_else(|| "Not signed in".to_owned()),
    });
    let account_sub = Signal::derive_local(move || match login_phase.get() {
        LoginPhase::Pending { user_code, .. } => user_code.clone(),
        LoginPhase::Failed(message) => message.clone(),
        LoginPhase::Authorizing | LoginPhase::Idle => {
            if login_again.get() {
                "Session expired. Log in again.".to_owned()
            } else if signed_in.get() {
                "Signed in".to_owned()
            } else {
                "Not signed in".to_owned()
            }
        }
    });
    let login_label = Signal::derive_local(move || {
        if login_again.get() {
            "Log in again"
        } else {
            "Log in"
        }
    });
    let account_avatar_path = Signal::derive_local(move || {
        let id = auth
            .with(|auth| auth.account.as_ref().and_then(|account| account.avatar))
            .or_else(|| {
                config.with(|config| config.account.as_ref().and_then(|account| account.avatar))
            })?;
        avatars.with(|paths| paths.get(&id).cloned())
    });
    let account_initial = Signal::derive_local(move || {
        account
            .get()
            .and_then(|login| login.chars().next())
            .map_or_else(|| "?".to_owned(), |first| first.to_uppercase().collect())
    });

    let cancel_intents = Rc::clone(&view.intents);
    let login_intents = Rc::clone(&view.intents);
    let logout_intents = Rc::clone(&view.intents);

    let word_draft = view.word_draft;
    let word_state = state.clone();
    let record_dir_draft = view.record_dir_draft;
    let edit = view.record_dir_edit;

    view! {
        column(class = "right-tab-panel") {
            ScrollArea(class = "scrollable") {
                column(class = "merged-body") {
                    row(class = "merged-subhead") {
                        text {"Notification filter"}
                        spacer()
                        text(class = "head-note") {{move || filter_count.get()}}
                    }
                    column(class = "utility-body") {
                        text(class = "filter-sub-inline") {"Notifications containing these words are hidden."}
                        row(class = "chips") {
                            for word in move || settings.with(|settings| settings.notifications.filtered_words.clone()), key = |word: &String| word.clone() {
                                row(class = "chip") {
                                    text(class = "chip__text") {{word.clone()}}
                                    control(
                                        class = "chip__x",
                                        tabindex = Focus::Sequential,
                                        a11y:label = format!("Remove {word}"),
                                        on:click = {
                                            let state = word_state.clone();
                                            let word = word.clone();
                                            move |_| state.remove_word(&word)
                                        }
                                    ) {
                                        text {"×"}
                                    }
                                }
                            }
                        }
                        row(class = "inline-add") {
                            Input(
                                value = word_draft,
                                placeholder = "Add word",
                                class = "inline-add__input",
                                on:key_down = {
                                    let add_word = Rc::clone(&add_word);
                                    move |ev| on_enter(ev, || add_word())
                                }
                            )
                            control(
                                class = "btn",
                                tabindex = Focus::Sequential,
                                on:click = move |_| add_word()
                            ) {"Add"}
                        }
                    }

                    row(class = "merged-subhead") {
                        text {"Settings"}
                    }
                    column(class = "utility-body") {
                        row(class = "setting-row") {
                            column(class = "s-label") {
                                text(class = "s-label__name") {"Recording directory"}
                                text(class = "s-sub") {{move || dir_note.get()}}
                            }
                            control(
                                class = "btn",
                                tabindex = Focus::Sequential,
                                on:click = change_dir
                            ) {"Change"}
                        }
                        if move || edit.get() {
                            row(class = "setting-edit") {
                                Input(
                                    value = record_dir_draft,
                                    placeholder = "Path for recordings",
                                    class = "setting-edit__input",
                                    on:key_down = {
                                        let save_dir = Rc::clone(&save_dir);
                                        move |ev| on_enter(ev, || save_dir())
                                    }
                                )
                                control(
                                    class = "btn btn-dark",
                                    tabindex = Focus::Sequential,
                                    on:click = {
                                        let save_dir = Rc::clone(&save_dir);
                                        move |_| save_dir()
                                    }
                                ) {"Save"}
                                control(
                                    class = "btn",
                                    tabindex = Focus::Sequential,
                                    on:click = {
                                        let clear_dir = Rc::clone(&clear_dir);
                                        move |_| clear_dir()
                                    }
                                ) {"Disable"}
                            }
                        }
                        row(class = "setting-row") {
                            column(class = "s-label") {
                                text(class = "s-label__name") {"Preferred quality"}
                                text(class = "s-sub") {"Default for Record once; a typed quality overrides it."}
                            }
                            NativeSelect(value = preferred_quality, class = "setting-select", a11y:label = "Preferred quality") {
                                for option in move || PreferredQuality::OPTIONS.to_vec(), key = |option: &(PreferredQuality, &'static str)| option.1 {
                                    NativeSelectOption(value = option.1) {{option.1}}
                                }
                            }
                        }
                        row(class = "setting-row") {
                            column(class = "s-label") {
                                text(class = "s-label__name") {"HDR"}
                            }
                            NativeSelect(value = hdr_value, class = "setting-select", a11y:label = "HDR") {
                                for option in move || HdrMode::OPTIONS.to_vec(), key = |option: &(HdrMode, &'static str)| option.1 {
                                    NativeSelectOption(value = option.1) {{option.1}}
                                }
                            }
                        }
                        row(class = "setting-row last") {
                            column(class = "s-label") {
                                text(class = "s-label__name") {"VRR"}
                            }
                            Switch(checked = vrr)
                        }
                        text(class = "settings-subhead") {"Chat"}
                        row(class = "setting-row") {
                            column(class = "s-label") {
                                text(class = "s-label__name") {"Third-party emotes"}
                                text(class = "s-sub") {"Resolve 7TV, BTTV and FFZ codes in chat."}
                            }
                            Switch(checked = third_party_emotes)
                        }
                        row(class = "setting-row last") {
                            column(class = "s-label") {
                                text(class = "s-label__name") {"Timestamps"}
                                text(class = "s-sub") {"Show the time on each chat message."}
                            }
                            Switch(checked = chat_timestamps)
                        }

                        text(class = "settings-subhead") {"Notifications"}
                        row(class = "setting-row") {
                            column(class = "s-label") {
                                text(class = "s-label__name") {"Title and game changes"}
                                text(class = "s-sub") {"Notify when a followed channel changes title or game."}
                            }
                            Switch(checked = title_changes)
                        }
                        row(class = "setting-row") {
                            column(class = "s-label") {
                                text(class = "s-label__name") {"Silent notifications"}
                                text(class = "s-sub") {"No sound for notifications."}
                            }
                            Switch(checked = silent)
                        }
                        row(class = "setting-row last") {
                            column(class = "s-label") {
                                text(class = "s-label__name") {"Capture portrait also"}
                                text(class = "s-sub") {"Also save a 9:16 copy."}
                            }
                            Switch(checked = portrait)
                        }

                        text(class = "settings-subhead") {"Twitch account"}
                        row(class = "setting-row last") {
                            column(class = "s-label") {
                                text(class = "s-label__name") {"Earn points and streaks"}
                                text(class = "s-sub") {
                                    "Send minute-watched heartbeats and claim bonus chests. Streaks and balance are still shown."
                                }
                            }
                            Switch(checked = watchpoints_active)
                        }
                        RemoteDaemon(
                            intents = Rc::clone(&view.intents),
                            phase = state.pair,
                            settings = settings,
                            endpoint = view.pair_endpoint,
                            key = view.pair_key,
                            code = view.pair_code
                        )

                        row(class = "account-row") {
                            box(
                                class = "account-row__avatar",
                                class:signed-out = move || !signed_in.get()
                            ) {
                                if move || account_avatar_path.get().is_some() {
                                    image(class = "avatar-img", src = move || account_avatar_path.get())
                                } else {
                                    text {{move || account_initial.get()}}
                                }
                            }
                            column(class = "account-row__main") {
                                text(class = "account-row__name") {
                                    {move || account_name.get()}
                                }
                                text(class = "account-row__sub") {
                                    {move || account_sub.get()}
                                }
                            }
                            if move || pending.get() {
                                control(
                                    class = "btn",
                                    tabindex = Focus::Sequential,
                                    on:click = {
                                        let phase = login_phase;
                                        move |_| {
                                            if let LoginPhase::Pending {
                                                verification_uri,
                                                ..
                                            } = phase.get_untracked()
                                            {
                                                crate::notify::open_browser(&verification_uri);
                                            }
                                        }
                                    }
                                ) {"Open browser again"}
                                control(
                                    class = "btn",
                                    tabindex = Focus::Sequential,
                                    on:click = {
                                        let intents = Rc::clone(&cancel_intents);
                                        move |_| {
                                            intents.send(Request::LoginCancel);
                                        }
                                    }
                                ) {"Cancel"}
                            }
                            if move || !pending.get() && !authorizing.get() && !signed_in.get() {
                                control(
                                    class = "btn",
                                    tabindex = Focus::Sequential,
                                    on:click = {
                                        let intents = Rc::clone(&login_intents);
                                        move |_| {
                                            intents.send(Request::LoginStart);
                                        }
                                    }
                                ) {{move || login_label.get()}}
                            }
                            if move || signed_in.get() && !pending.get() && !authorizing.get() {
                                control(
                                    class = "btn",
                                    tabindex = Focus::Sequential,
                                    on:click = {
                                        let intents = Rc::clone(&logout_intents);
                                        move |_| {
                                            intents.send(Request::Logout);
                                        }
                                    }
                                ) {"Log out"}
                            }
                        }
                    }
                }
                ListThumb()
            }
        }
    }
}

/// Pairing with a daemon on another machine.
#[component]
#[allow(
    clippy::needless_pass_by_value,
    clippy::redundant_clone,
    clippy::too_many_lines
)]
fn RemoteDaemon(
    intents: Rc<IntentSender>,
    phase: RwSignal<PairPhase, LocalStorage>,
    settings: RwSignal<ClientSettings, LocalStorage>,
    endpoint: RwSignal<String, LocalStorage>,
    key: RwSignal<String, LocalStorage>,
    code: RwSignal<String, LocalStorage>,
) -> impl IntoView {
    let run: Rc<dyn Fn()> = {
        let intents = Rc::clone(&intents);
        Rc::new(move || match phase.get_untracked() {
            PairPhase::Connecting | PairPhase::Confirming => {}
            PairPhase::Code(_) => {
                let typed = code.get_untracked().trim().to_owned();
                if typed.is_empty() {
                    return;
                }
                match siphon_shared::riffle::quic::Sas::parse(&typed) {
                    Some(sas) => {
                        phase.set(PairPhase::Confirming);
                        intents.pair_confirm(sas);
                    }
                    None => {
                        phase.set(PairPhase::Failed("that is not a pairing code".to_owned()));
                    }
                }
            }
            PairPhase::Idle | PairPhase::Paired(_) | PairPhase::Failed(_) => {
                let address = endpoint.get_untracked().trim().to_owned();
                let key = key.get_untracked().trim().to_owned();
                if address.is_empty() || key.is_empty() {
                    return;
                }
                match siphon_shared::riffle::quic::Pin::parse(&key) {
                    Ok(pin) => {
                        phase.set(PairPhase::Connecting);
                        intents.pair_begin(address, pin);
                    }
                    Err(error) => {
                        phase.set(PairPhase::Failed(format!(
                            "that is not a daemon key: {error}"
                        )));
                    }
                }
            }
        })
    };

    let disabled = Signal::derive_local(move || {
        let phase = phase.get();
        if phase.busy() {
            return true;
        }
        match phase {
            PairPhase::Code(_) => code.get().trim().is_empty(),
            PairPhase::Idle
            | PairPhase::Paired(_)
            | PairPhase::Failed(_)
            | PairPhase::Connecting
            | PairPhase::Confirming => {
                endpoint.get().trim().is_empty() || key.get().trim().is_empty()
            }
        }
    });
    let button_label = Signal::derive_local(move || match phase.get() {
        PairPhase::Connecting => "Pairing…".to_owned(),
        PairPhase::Confirming => "Confirming…".to_owned(),
        PairPhase::Code(_) => "Confirm".to_owned(),
        _ => "Pair".to_owned(),
    });
    let status = Signal::derive_local(move || match phase.get() {
        PairPhase::Idle => settings.with(|settings| {
            if settings.active().is_local() {
                "Using the local daemon.".to_owned()
            } else {
                format!("Using {}.", settings.active().label())
            }
        }),
        PairPhase::Connecting => "Connecting to the pairing window.".to_owned(),
        PairPhase::Code(sas) => format!(
            "Code {sas}. The daemon's terminal printed the same one. Approve it there, type it here, then Confirm."
        ),
        PairPhase::Confirming => "Sending the code.".to_owned(),
        PairPhase::Paired(label) => format!("Paired with {label}."),
        PairPhase::Failed(message) => message,
    });
    let bad = Signal::derive_local(move || matches!(phase.get(), PairPhase::Failed(_)));
    let good = Signal::derive_local(move || matches!(phase.get(), PairPhase::Paired(_)));

    view! {
        column(class = "remote-daemon") {
            text(class = "remote-daemon__title") {"Remote daemon"}
            row(class = "remote-fields") {
                Input(
                    value = endpoint,
                    placeholder = "Daemon address",
                    class = "remote-field",
                    on:key_down = {
                        let run = Rc::clone(&run);
                        move |ev| on_enter(ev, || run())
                    }
                )
                Input(
                    value = key,
                    placeholder = "Daemon key",
                    class = "remote-field",
                    on:key_down = {
                        let run = Rc::clone(&run);
                        move |ev| on_enter(ev, || run())
                    }
                )
                Input(
                    value = code,
                    placeholder = "XXX-XXX",
                    class = "remote-field remote-field--code",
                    on:key_down = {
                        let run = Rc::clone(&run);
                        move |ev| on_enter(ev, || run())
                    }
                )
                control(
                    class = "btn",
                    class:disabled = move || disabled.get(),
                    tabindex = Focus::Sequential,
                    on:click = {
                        let run = Rc::clone(&run);
                        move |_| run()
                    }
                ) {
                    text {{move || button_label.get()}}
                }
            }
            text(class = "remote-status", class:bad = bad, class:good = good) {
                {move || status.get()}
            }
        }
    }
}

#[component]
#[allow(
    clippy::needless_pass_by_value,
    clippy::redundant_clone,
    clippy::too_many_lines
)]
fn WatchView(state: UiState, view: ViewState) -> impl IntoView {
    let window = use_window();
    let wall = view.wall.clone();
    let channels = state.channels;
    let timers = Timers::current();
    let anchor_sig = wall.anchor;
    let selected_sig = wall.selected;
    let groups_sig = wall.groups;
    let group_sel_sig = wall.group_sel;
    let editing_sig = wall.editing;
    let active_chat_sig = wall.active_chat;
    let last_action_sig = wall.last_action;

    let members = Signal::derive_local({
        move || {
            let list = channels.get();
            let anchor = anchor_sig.get();
            let selected = selected_sig.get();
            compute_wall_members(&list, anchor, &selected)
        }
    });
    let active_chat = Signal::derive_local(move || {
        let members = members.get();
        active_chat_sig
            .get()
            .filter(|id| members.contains(id))
            .or_else(|| members.first().copied())
    });
    let points_balance = state.points_balance;
    let active_points = Signal::derive_local(move || {
        let id = active_chat.get()?;
        channels
            .get()
            .iter()
            .find(|row| row.with(|channel| channel.id) == id)
            .and_then(|row| row.with(|channel| channel.points))
    });
    let active_streak =
        Signal::derive_local(move || active_points.get().and_then(|points| points.streak_value));
    let balance_label = Signal::derive_local(move || {
        points_balance
            .get()
            .map(|balance| format!("◆ {}", format_balance(balance)))
    });
    let claimable = Signal::derive_local(move || {
        if !state.config.with(|config| config.watchpoints_active) {
            return None;
        }
        channels.get().iter().find_map(|row| {
            let (id, claim) = row.with(|channel| {
                (
                    channel.id,
                    channel.points.is_some_and(|points| points.claim_available),
                )
            });
            claim.then_some(id)
        })
    });
    let claim_points: Rc<dyn Fn()> = {
        let intents = Rc::clone(&view.intents);
        Rc::new(move || {
            if let Some(channel) = claimable.get_untracked() {
                intents.send(Request::ClaimPoints { channel });
            }
        })
    };
    let candidates = Signal::derive_local({
        move || {
            let members = members.get();
            channels
                .get()
                .iter()
                .filter_map(|row| {
                    let (id, live) = row.with(|channel| (channel.id, channel.live));
                    (live && !members.contains(&id)).then_some(id)
                })
                .collect::<Vec<u64>>()
        }
    });
    let full = Signal::derive_local(move || members.get().len() >= WALL_CAP);

    let wall_ref = NodeRef::new();
    let wall_size = wall_ref.observe_border_size();
    let window_size = {
        let window = window.clone();
        Signal::derive_local(move || window.size().get())
    };
    let layout = Signal::derive_local(move || {
        let count = members.get().len().clamp(1, WALL_CAP);
        let (cols, rows) = grid_dims(count);
        let measured = wall_size.get().map(|size| {
            let scale = wall_ref.scale();
            let scale = if scale > 0.0 { scale } else { 1.0 };
            (size.width.0 / scale, size.height.0 / scale)
        });
        // A freshly remounted Watch view has not received its border size
        // yet (and may not until the next resize); fall back to the window
        // size minus the fixed top bar, controls, strip and chat dock
        // instead of collapsing every tile to the 80 px minimum.
        let (wrap_w, wrap_h) = match measured {
            Some((width, height)) if width > 1.0 && height > 1.0 => (width, height),
            _ => {
                let size = window_size.get();
                (
                    (size.width.0 - 346.0).max(0.0),
                    (size.height.0 - 300.0).max(0.0),
                )
            }
        };
        let area_w = (wrap_w - 16.0).max(0.0);
        let area_h = (wrap_h - 11.0).max(0.0);
        let tile_w_by_w = (cols as f32 - 1.0).mul_add(-TILE_GAP, area_w) / cols as f32;
        let tile_h_by_h = (rows as f32 - 1.0).mul_add(-TILE_GAP, area_h) / rows as f32 - 1.0;
        let tile_w = tile_w_by_w.min(tile_h_by_h * 16.0 / 9.0).floor().max(80.0);
        let tile_h = (tile_w * 9.0 / 16.0).floor();
        WallLayout {
            tile_w,
            tile_h,
            cols,
        }
    });

    let idle_slot: Rc<RefCell<Option<zgui::view::TimeoutHandle>>> = Rc::new(RefCell::new(None));
    let arm_idle: Rc<dyn Fn()> = Rc::new({
        let wall = wall.clone();
        let slot = Rc::clone(&idle_slot);
        let timers = timers.clone();
        move || {
            *slot.borrow_mut() = None;
            if let Some(timers) = &timers {
                let wall = wall.clone();
                let handle = timers.set_timeout(Duration::from_millis(2500), move || {
                    wall.controls_idle.set(true);
                });
                *slot.borrow_mut() = Some(handle);
            }
        }
    });
    let poke = {
        let wall = wall.clone();
        let arm_idle = Rc::clone(&arm_idle);
        move |_: &mut EventCx<'_, events::PointerMove>| {
            if wall.controls_idle.get_untracked() {
                wall.controls_idle.set(false);
            }
            arm_idle();
        }
    };
    let toggle_fs = {
        let window = window.clone();
        let wall = wall.clone();
        let arm_idle = Rc::clone(&arm_idle);
        move |_: &mut EventCx<'_, events::Click>| {
            if window.fullscreen().get_untracked().is_some() {
                window.set_fullscreen(None);
            } else {
                wall.chat_open.set(false);
                wall.strip_peek.set(false);
                wall.controls_idle.set(false);
                window.set_fullscreen(Some(FullscreenMode::Borderless));
                arm_idle();
            }
        }
    };
    let toggle_chat = {
        let wall = wall.clone();
        move |_: &mut EventCx<'_, events::Click>| {
            let open = wall.chat_open.get_untracked();
            wall.chat_open.set(!open);
        }
    };
    let commit = {
        let wall = wall.clone();
        let timers = timers.clone();
        move |_: &mut EventCx<'_, events::Click>| {
            let list = channels.get_untracked();
            if let Some(id) = wall.commit_group(&list) {
                begin_listening(&wall, channels, id, timers.clone());
            }
        }
    };
    let clear_selection = {
        let wall = wall.clone();
        move |_: &mut EventCx<'_, events::Click>| wall.clear_selection()
    };
    let set_peek: Rc<dyn Fn(bool)> = {
        let wall = wall.clone();
        Rc::new(move |open| wall.strip_peek.set(open))
    };
    let peek_on_zone = {
        let set_peek = Rc::clone(&set_peek);
        move |_: &mut EventCx<'_, events::PointerEnter>| set_peek(true)
    };
    let peek_on_strip = {
        let set_peek = Rc::clone(&set_peek);
        move |_: &mut EventCx<'_, events::PointerEnter>| set_peek(true)
    };
    let peek_off_strip = {
        let set_peek = Rc::clone(&set_peek);
        move |_: &mut EventCx<'_, events::PointerLeave>| set_peek(false)
    };
    let root_leave = {
        let set_peek = Rc::clone(&set_peek);
        move |_: &mut EventCx<'_, events::PointerLeave>| set_peek(false)
    };
    let syncing_any =
        Signal::derive_local(move || groups_sig.get().iter().any(|group| group.syncing));
    let sync_label = Signal::derive_local(move || {
        if editing_sig.get().is_some() {
            "Update group"
        } else {
            "Sync as group"
        }
    });
    let sync_disabled = Signal::derive_local(move || {
        group_sel_sig.get().len() < 2 || groups_sig.get().iter().any(|group| group.syncing)
    });
    let row_state = state.clone();
    let row_view = view.clone();
    let group_state = state.clone();
    let group_view = view.clone();
    let chip_state = state.clone();
    let chip_view = view.clone();
    let cand_state = state.clone();
    let cand_view = view.clone();
    let pill_state = state.clone();
    let pill_view = view.clone();
    let dock_state = state.clone();
    let dock_view = view.clone();
    let stop_player = view.stop_player;
    let seek_live = view.seek_live;
    let seek_rel = view.seek_rel;
    let watch_status = view.watch_status;
    let start_watch = view.start_watch;
    // The stream the player bar describes: the one playing, else the first
    // one on the wall.
    let watching = view.watching;
    let focus = Signal::derive_local(move || {
        let members = members.get();
        watching
            .get()
            .map(|key| key.channel)
            .filter(|id| members.contains(id))
            .or_else(|| members.first().copied())
    });
    let focus_name = Signal::derive_local(move || {
        focus
            .get()
            .map_or_else(String::new, |id| display_name_for(&channels.get(), id))
    });
    let focus_line = Signal::derive_local(move || {
        let Some(id) = focus.get() else {
            return String::new();
        };
        channels
            .get()
            .iter()
            .find(|row| row.with_untracked(|channel| channel.id == id))
            .map_or_else(String::new, |row| row.with(stream_line))
    });
    let several = Signal::derive_local(move || members.get().len() > 1);
    // Grouping needs two streams, so its row waits for the second one.
    let can_sync = Signal::derive_local(move || several.get() || !groups_sig.get().is_empty());
    let catch_up_state = wall.catch_up;
    let catch_up_speed_state = wall.catch_up_speed;
    let toggle_catch_up = {
        let wall = wall.clone();
        move |_: &mut EventCx<'_, events::Click>| {
            let next = !wall.catch_up.get_untracked();
            wall.catch_up.set(next);
            if !next {
                wall.catch_up_speed.set(1.0);
            }
        }
    };

    // The daemon joins the union of every connection's desired rooms, so
    // this connection announces its wall members whenever they change.
    // Idempotent and self-healing: a reconnect re-sends the same set.
    let rooms_effect = RenderEffect::new({
        let intents = Rc::clone(&view.intents);
        let conn = state.conn;
        move |previous: Option<(Vec<u64>, ConnHealth)>| {
            let members = members.get();
            let conn_health = conn.get();
            if previous.as_ref().is_none_or(|(prev_members, prev_conn)| {
                prev_members != &members || *prev_conn != conn_health
            }) {
                intents.send(Request::ChatSetRooms(members.clone()));
            }
            (members, conn_health)
        }
    });
    let _rooms_effect = StoredValue::new_local(rooms_effect);

    // Unread counts: ring growth in a non-active channel accumulates, and
    // switching to a channel clears its count (and re-baselines its ring).
    let unread_effect = RenderEffect::new({
        let wall = wall.clone();
        let rooms = state.chat_rooms;
        move |_previous: Option<()>| {
            let active = active_chat.get();
            let mut unread = (*wall.unread.get_untracked()).clone();
            let mut changed = false;
            let mut seen = wall.seen_counts.borrow_mut();
            for row in rooms.get().iter() {
                let room = row.get();
                let len = room.recent.len();
                let counted = seen.get(&room.channel).copied().unwrap_or(0);
                if active == Some(room.channel) {
                    if unread.remove(&room.channel).is_some() {
                        changed = true;
                    }
                } else if len > counted {
                    let add = u32::try_from(len - counted).unwrap_or(u32::MAX);
                    *unread.entry(room.channel).or_insert(0) += add;
                    changed = true;
                }
                seen.insert(room.channel, len);
            }
            drop(seen);
            if changed {
                wall.unread.set(Rc::new(unread));
            }
        }
    });
    let _unread_effect = StoredValue::new_local(unread_effect);

    view! {
        column(
            class = "watch-wrap",
            on:pointer_move = poke,
            on:pointer_leave = root_leave
        ) {
            row(class = "watch-main") {
                column(class = "video-col") {
                    box(class = "wall-wrap", node_ref = wall_ref) {
                        column(class = "wall-grid", a11y:label = "Stream wall") {
                            if move || members.get().is_empty() {
                                text(class = "empty-row") {
                                    "No live channel to watch yet. Add a live channel in Manage."
                                }
                            }
                            for row_ids in move || {
                                let list = members.get();
                                let cols = layout.get().cols.max(1);
                                list.chunks(cols).map(<[u64]>::to_vec).collect::<Vec<_>>()
                            }, key = |row_ids: &Vec<u64>| row_ids.clone() {
                                WallRow(
                                    ids = row_ids,
                                    state = row_state.clone(),
                                    view = row_view.clone(),
                                    layout = layout
                                )
                            }
                        }
                        box(class = "strip-hover-zone", on:pointer_enter = peek_on_zone) {}
                        control(
                            class = "fs-btn",
                            tabindex = Focus::Sequential,
                            a11y:label = "Toggle fullscreen",
                            on:click = toggle_fs
                        ) {
                            vector(class = "icon fs-expand", prop:svg = ICON_FS_EXPAND)
                            vector(class = "icon fs-compress", prop:svg = ICON_FS_COMPRESS)
                        }
                        control(
                            class = "edge-btn edge-right",
                            tabindex = Focus::Sequential,
                            a11y:label = "Toggle chat",
                            on:click = toggle_chat
                        ) {
                            vector(class = "icon", prop:svg = ICON_CHAT)
                        }
                    }

                    if move || focus.get().is_some() {
                        row(class = "watch-controls") {
                            column(class = "now-playing") {
                                text(class = "now-playing__name") {{move || focus_name.get()}}
                                text(class = "now-playing__meta") {{move || focus_line.get()}}
                            }
                            text(class = "watch-status") {{move || watch_status.get()}}
                            if move || watching.get().is_some() {
                                row(class = "transport") {
                                    control(
                                        class = "btn-quiet",
                                        tabindex = Focus::Sequential,
                                        a11y:label = "Back 30 seconds",
                                        on:click = move |_| seek_rel.run(-30_000)
                                    ) {"-30s"}
                                    control(
                                        class = "btn-quiet",
                                        tabindex = Focus::Sequential,
                                        a11y:label = "Forward 30 seconds",
                                        on:click = move |_| seek_rel.run(30_000)
                                    ) {"+30s"}
                                    control(
                                        class = "btn-quiet",
                                        class:on = move || catch_up_state.get(),
                                        tabindex = Focus::Sequential,
                                        a11y:label = "Catch up to live edge",
                                        on:click = toggle_catch_up
                                    ) {
                                        text {{move || if catch_up_state.get() {
                                                    format!("Catch-up {:.2}×", catch_up_speed_state.get())
                                                } else {
                                                    "Catch up".to_owned()
                                                }}}
                                    }
                                    control(
                                        class = "btn",
                                        tabindex = Focus::Sequential,
                                        on:click = move |_| seek_live.run(())
                                    ) {"Go live"}
                                    control(
                                        class = "btn",
                                        tabindex = Focus::Sequential,
                                        on:click = move |_| stop_player.run(())
                                    ) {"Stop"}
                                }
                            } else {
                                control(
                                    class = "btn btn-dark",
                                    tabindex = Focus::Sequential,
                                    on:click = move |_| {
                                        if let Some(id) = focus.get_untracked() {
                                            start_watch.run(id);
                                        }
                                    }
                                ) {"Watch"}
                            }
                        }
                    }

                    column(
                        class = "functional-strip",
                        on:pointer_enter = peek_on_strip,
                        on:pointer_leave = peek_off_strip
                    ) {
                        row(class = "strip-row", class:is-hidden = move || members.get().is_empty()) {
                            box(class = "strip-label") {
                                text(class = "strip-label__text") {"On the wall"}
                            }
                            row(class = "wall-chips") {
                                for id in move || members.get(), key = |id: &u64| *id {
                                    WallChip(
                                        id = id,
                                        state = chip_state.clone(),
                                        view = chip_view.clone(),
                                        selectable = several
                                    )
                                }
                            }
                        }
                        row(class = "strip-row", class:is-hidden = move || !can_sync.get()) {
                            box(class = "strip-label") {
                                text(class = "strip-label__text") {"Sync"}
                            }
                            row(class = "groups-row", class:is-hidden = move || groups_sig.get().is_empty()) {
                                for group in move || groups_sig.get(), key = |group: &SyncGroup| {
                                    (group.id, group.synced, group.syncing, group.members.clone())
                                } {
                                    GroupChip(
                                        group = group,
                                        state = group_state.clone(),
                                        view = group_view.clone()
                                    )
                                }
                            }
                            box(class = "rowb-status") {
                                text(class = "rowb-status__text") {{move || last_action_sig.get()}}
                            }
                            control(
                                class = "btn btn-tray",
                                class:disabled = move || sync_disabled.get(),
                                tabindex = Focus::Sequential,
                                on:click = commit
                            ) {
                                text {{move || sync_label.get()}}
                            }

                            control(
                                class = "btn-quiet",
                                class:is-hidden = move || group_sel_sig.get().is_empty(),
                                tabindex = Focus::Sequential,
                                on:click = clear_selection
                            ) {"Clear"}
                        }
                        if move || syncing_any.get() {
                            box(class = "sync-progress") {
                                box(class = "sync-progress__i") {}
                            }
                        }
                        row(class = "strip-row", class:is-hidden = move || candidates.get().is_empty()) {
                            box(class = "strip-label") {
                                text(class = "strip-label__text") {
                                    {move || if full.get() { "Wall full (9)" } else { "Add to wall" }}
                                }
                            }
                            row(class = "cand-scroll") {
                                for id in move || candidates.get(), key = |id: &u64| *id {
                                    CandidateCard(
                                        id = id,
                                        state = cand_state.clone(),
                                        view = cand_view.clone()
                                    )
                                }
                            }
                        }
                    }
                }

                column(class = "chat-dock", a11y:label = "Chat") {
                    column(class = "chat-head") {
                        text(class = "chat-title") {"Chat"}
                        row(class = "chat-pills", class:is-hidden = move || !several.get()) {
                            for item in move || members.get().into_iter().enumerate().collect::<Vec<_>>(), key = |item: &(usize, u64)| *item {
                                ChatPill(
                                    id = item.1,
                                    index = item.0,
                                    state = pill_state.clone(),
                                    view = pill_view.clone(),
                                    active = active_chat
                                )
                            }
                        }
                    }
                    row(class = "points-bar", class:is-hidden = move || points_balance.get().is_none() && claimable.get().is_none()) {
                        if move || points_balance.get().is_some() {
                            text(class = "pb-balance") {{move || balance_label.get().unwrap_or_default()}}
                        }
                        if move || active_streak.get().is_some() {
                            text(class = "pb-streak") {{move || format!("🔥 {}", active_streak.get().unwrap_or_default())}}
                        }
                        if move || points_balance.get().is_some() {
                            text(class = "pb-earning") {
                                {move || if active_points.get().is_some_and(|points| points.credited) { "Earning" } else { "Not earning" }}
                            }
                        }
                        if move || claimable.get().is_some() {
                            control(
                                class = "btn",
                                tabindex = Focus::Sequential,
                                on:click = {
                                    let claim_points = Rc::clone(&claim_points);
                                    move |_| claim_points()
                                }
                            ) {"Claim bonus"}
                        }
                    }
                    ChatDockBody(
                        state = dock_state,
                        view = dock_view,
                        active = active_chat
                    )
                }
            }
        }
    }
}

#[component]
#[allow(clippy::needless_pass_by_value, clippy::redundant_clone)]
fn WallRow(
    ids: Vec<u64>,
    state: UiState,
    view: ViewState,
    layout: Signal<WallLayout, LocalStorage>,
) -> impl IntoView {
    // The key carries a hash of the whole membership/order: a list
    // rebuild recreates existing tiles' DOM nodes without rebinding
    // their surface `NodeRef`s (measured: the anchor tile's surface
    // unbound when a second tile was added, its rect vanished and the
    // tile stayed black while its decoder kept putting frames). A new
    // key remounts every tile on any membership/order change, and the
    // remount rebinds; a resize changes no ids and does not remount.
    let generation = ids
        .iter()
        .fold(0_u64, |acc, id| acc.wrapping_mul(31).wrapping_add(*id))
        ^ (ids.len() as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    view! {
        row(class = "wall-row") {
            for id in move || ids.clone(), key = move |id: &u64| (generation, *id) {
                WallTile(
                    id = id,
                    state = state.clone(),
                    view = view.clone(),
                    layout = layout
                )
            }
        }
    }
}

#[component]
#[allow(
    clippy::needless_pass_by_value,
    clippy::redundant_clone,
    clippy::too_many_lines
)]
fn WallTile(
    id: u64,
    state: UiState,
    view: ViewState,
    layout: Signal<WallLayout, LocalStorage>,
) -> impl IntoView {
    let channels = state.channels;
    let wall = view.wall.clone();
    let display_name = Signal::derive_local(move || {
        channels
            .get()
            .iter()
            .find(|row| row.with_untracked(|channel| channel.id == id))
            .map_or_else(|| format!("#{id}"), |row| row.with(channel_display_name))
    });
    let hue = Signal::derive_local(move || {
        channels
            .get()
            .iter()
            .find(|row| row.with_untracked(|channel| channel.id == id))
            .map_or_else(
                || fallback_hue(id),
                |row| row.with(|channel| chat_hue(channel.chat_color)),
            )
    });
    let watching_sig = view.watching;
    let playing =
        Signal::derive_local(move || watching_sig.get().is_some_and(|key| key.channel == id));
    // Every tile binds its own surface handle from the wall registry;
    // the tick publishes each tile's bounds for the renderer's
    // per-tile video passes.
    let surface_ref = wall.surface_for(id);
    let background = Signal::derive_local(move || {
        if playing.get() {
            // The decoded frame composites underneath this box; paint
            // nothing (see `.wall-video.playing` for the bg color).
            "none".to_owned()
        } else {
            let hue = hue.get();
            format!(
                "linear-gradient(to bottom, oklch(0.19 0.03 {hue:.1}), oklch(0.17 0.026 {hue:.1}))"
            )
        }
    });
    let edge_color = Signal::derive_local(move || {
        channels
            .get()
            .iter()
            .find(|row| row.with_untracked(|channel| channel.id == id))
            .map_or_else(
                || format!("oklch(0.592 0.156 {:.1})", hue.get()),
                |row| row.with(|channel| chat_css_color(channel.chat_color)),
            )
    });
    let groups_sig = wall.groups;
    let group_color = Signal::derive_local(move || {
        groups_sig.get().iter().find_map(|group| {
            group
                .members
                .contains(&id)
                .then(|| GROUP_COLORS[group.color_index % GROUP_COLORS.len()].to_owned())
        })
    });
    let start_watch = view.start_watch;
    let promote = {
        move |_: &mut EventCx<'_, events::Click>| {
            // Promotes this tile to anchor (focused; every wall strip
            // keeps its own mixer routing and transport).
            start_watch.run(id);
        }
    };

    view! {
        column(
            class = "wall-tile",
            class:playing = move || playing.get(),
            style:width = move || Some(format!("{:.0}px", layout.get().tile_w)),
            style:height = move || Some(format!("{:.0}px", layout.get().tile_h + 1.0))
        ) {
            control(
                class = "wall-body",
                tabindex = Focus::Sequential,
                a11y:label = move || format!("Make {} the anchor", display_name.get()),
                on:click = promote
            ) {
                box(
                    class = "wall-video",
                    class:playing = move || playing.get(),
                    node_ref = surface_ref,
                    style:background-image = move || Some(background.get())
                ) {
                    if move || !playing.get() {
                        column(class = "tile-idle") {
                            box(class = "tile-idle__play") {
                                vector(class = "icon", prop:svg = ICON_PLAY)
                            }
                            text(class = "tile-idle__name") {{move || display_name.get()}}
                        }
                    }
                }
            }
            if move || group_color.get().is_some() {
                row(class = "tile-underline") {
                    box(
                        class = "tile-bar",
                        style:width = move || Some("14px".to_owned()),
                        style:background-color = move || group_color.get()
                    ) {}
                    box(
                        class = "tile-bar tile-bar--rest",
                        style:background-color = move || Some(edge_color.get())
                    ) {}
                }
            } else {
                box(class = "tile-underline") {}
            }
        }
    }
}

#[component]
#[allow(
    clippy::needless_pass_by_value,
    clippy::redundant_clone,
    clippy::too_many_lines
)]
fn GroupChip(group: SyncGroup, state: UiState, view: ViewState) -> impl IntoView {
    let wall = view.wall.clone();
    let channels = state.channels;
    let id = group.id;
    let editing_sig = wall.editing;
    let color = GROUP_COLORS[group.color_index % GROUP_COLORS.len()].to_owned();
    let editing = Signal::derive_local(move || editing_sig.get() == Some(id));
    let names = Signal::derive_local({
        let members = group.members.clone();
        move || {
            let list = channels.get();
            members
                .iter()
                .map(|member| display_name_for(&list, *member))
                .collect::<Vec<_>>()
                .join(" + ")
        }
    });
    let status_text = if group.syncing {
        "Listening."
    } else if group.synced {
        "Synced"
    } else {
        "Not synced"
    };
    let sync_label = if group.syncing {
        "Listening."
    } else if group.synced {
        "Unsync"
    } else {
        "Sync"
    };
    let syncing = group.syncing;
    let synced = group.synced;
    let load = {
        let wall = wall.clone();
        move |_: &mut EventCx<'_, events::Click>| {
            let list = channels.get_untracked();
            wall.load_group(&list, id);
        }
    };
    let sync_click = {
        let wall = wall.clone();
        let timers = Timers::current();
        move |_: &mut EventCx<'_, events::Click>| {
            if syncing {
                return;
            }
            if synced {
                wall.unsync_group(id);
            } else {
                begin_listening(&wall, channels, id, timers.clone());
            }
        }
    };
    let delete_click = {
        let wall = wall.clone();
        move |_: &mut EventCx<'_, events::Click>| wall.delete_group(id)
    };

    view! {
        row(class = "group-chip-unit") {
            control(
                class = "group-chip",
                class:editing = move || editing.get(),
                tabindex = Focus::Sequential,
                var:--gcolor = Some(color.clone()),
                on:click = load
            ) {
                box(class = "group-bar", style:background-color = Some(color.clone())) {}
                text(class = "group-names") {{move || names.get()}}
                text(class = "group-status", class:synced = move || synced) {{status_text}}
            }
            control(
                class = "group-sync-btn",
                class:disabled = move || syncing,
                tabindex = Focus::Sequential,
                on:click = sync_click
            ) {
                text {{sync_label}}
            }
            control(
                class = "group-del",
                tabindex = Focus::Sequential,
                a11y:label = "Delete group",
                on:click = delete_click
            ) {
                text {"×"}
            }
        }
    }
}

#[component]
#[allow(
    clippy::needless_pass_by_value,
    clippy::redundant_clone,
    clippy::too_many_lines
)]
fn WallChip(
    id: u64,
    state: UiState,
    view: ViewState,
    selectable: Signal<bool, LocalStorage>,
) -> impl IntoView {
    let wall = view.wall.clone();
    let channels = state.channels;
    let group_sel_sig = wall.group_sel;
    let groups_sig = wall.groups;
    let muted_sig = wall.muted;
    let solo_sig = wall.solo;
    let display_name = Signal::derive_local(move || {
        channels
            .get()
            .iter()
            .find(|row| row.with_untracked(|channel| channel.id == id))
            .map_or_else(|| format!("#{id}"), |row| row.with(channel_display_name))
    });
    let hue = Signal::derive_local(move || {
        channels
            .get()
            .iter()
            .find(|row| row.with_untracked(|channel| channel.id == id))
            .map_or_else(
                || fallback_hue(id),
                |row| row.with(|channel| chat_hue(channel.chat_color)),
            )
    });
    let swatch = Signal::derive_local(move || format!("oklch(0.592 0.156 {:.1})", hue.get()));
    let selected = Signal::derive_local(move || group_sel_sig.get().contains(&id));
    let group_color = Signal::derive_local(move || {
        groups_sig.get().iter().find_map(|group| {
            group
                .members
                .contains(&id)
                .then(|| GROUP_COLORS[group.color_index % GROUP_COLORS.len()].to_owned())
        })
    });
    let muted = Signal::derive_local(move || muted_sig.get().get(&id).copied().unwrap_or(false));
    let soloed = Signal::derive_local(move || solo_sig.get().get(&id).copied().unwrap_or(false));
    let toggle_select = {
        let wall = wall.clone();
        move |_: &mut EventCx<'_, events::Click>| wall.toggle_select(id)
    };
    let toggle_mute = {
        let wall = wall.clone();
        move |_: &mut EventCx<'_, events::Click>| {
            let list = channels.get_untracked();
            wall.toggle_mute(&list, id);
        }
    };
    let toggle_solo = {
        let wall = wall.clone();
        move |_: &mut EventCx<'_, events::Click>| wall.toggle_solo(id)
    };
    let gain = RwSignal::new_local(f64::from(wall.gain_for(id)));
    let pan = RwSignal::new_local(f64::from(wall.pan_for(id)));
    let gain_change = {
        let wall = wall.clone();
        UnsyncCallback::new(move |value: f64| wall.set_gain(id, value as f32))
    };
    let pan_change = {
        let wall = wall.clone();
        UnsyncCallback::new(move |value: f64| wall.set_pan(id, value as f32))
    };
    let remove = {
        let wall = wall.clone();
        move |_: &mut EventCx<'_, events::Click>| {
            let list = channels.get_untracked();
            wall.remove(&list, id);
        }
    };

    view! {
           row(class = "wall-chip-unit") {
               control(
                   class = "wall-chip",
                   class:selected = move || selected.get(),
                   tabindex = Focus::Sequential,
                   a11y:label = move || format!("Select {} for grouping", display_name.get()),
                   on:click = toggle_select
               ) {
                   if move || selectable.get() {
                       box(class = "wall-check", class:on = move || selected.get()) {
                           text {{move || if selected.get() { "✓" } else { "" }}}
                       }
                   }
                   box(class = "wall-swatch", style:background-color = move || Some(swatch.get())) {}
                   text(class = "wall-chip-name") {{move || display_name.get()}}
                   if move || group_color.get().is_some() {
                       box(
                           class = "wall-chip-gdot",
                           style:background-color = move || group_color.get()
                       ) {}
                   }
               }
               control(
                   class = "wall-tool",
                   class:is-muted = move || muted.get(),
                   tabindex = Focus::Sequential,
                   a11y:label = move || if muted.get() { "Unmute" } else { "Mute" },
                   on:click = toggle_mute
               ) {
                   if move || muted.get() {
                       vector(class = "icon", prop:svg = ICON_SPEAKER_MUTED)
                   } else {
                       vector(class = "icon", prop:svg = ICON_SPEAKER)
                   }
               }
               Slider(
                   value = gain,
                   min = 0.0,
                   max = 1.5,
                   step = 0.05,
                   label = "Volume",
                   on_change = gain_change,
                   class = "wall-fader",
                   style:width = "72px"
               )
               text(class = "wall-mix-label") {"Pan"}
               Slider(
                   value = pan,
                   min = -1.0,
                   max = 1.0,
                   step = 0.05,
                   label = "Pan",
                   on_change = pan_change,
                   class = "wall-fader wall-fader--pan",
                   style:width = "48px"
               )

                   control(
                       class = "wall-tool wall-solo",
    class:is-hidden = move || !selectable.get(),
                       class:is-solo = move || soloed.get(),
                       tabindex = Focus::Sequential,
                       a11y:label = move || if soloed.get() { "Unsolo" } else { "Solo" },
                       on:click = toggle_solo
                   ) {
                       text {"Solo"}
                   }

               control(
                   class = "wall-tool wall-chip-remove",
                   tabindex = Focus::Sequential,
                   a11y:label = move || format!("Remove {} from wall", display_name.get()),
                   on:click = remove
               ) {
                   text {"×"}
               }
           }
       }
}

#[component]
#[allow(
    clippy::needless_pass_by_value,
    clippy::redundant_clone,
    clippy::too_many_lines
)]
fn CandidateCard(id: u64, state: UiState, view: ViewState) -> impl IntoView {
    let wall = view.wall.clone();
    let start_watch = view.start_watch;
    let channels = state.channels;
    let anchor_sig = wall.anchor;
    let selected_sig = wall.selected;
    let full = Signal::derive_local(move || {
        let list = channels.get();
        compute_wall_members(&list, anchor_sig.get(), &selected_sig.get()).len() >= WALL_CAP
    });
    let display_name = Signal::derive_local(move || {
        channels
            .get()
            .iter()
            .find(|row| row.with_untracked(|channel| channel.id == id))
            .map_or_else(|| format!("#{id}"), |row| row.with(channel_display_name))
    });
    let initials_sig = Signal::derive_local(move || initials(&display_name.get()));
    let hue = Signal::derive_local(move || {
        channels
            .get()
            .iter()
            .find(|row| row.with_untracked(|channel| channel.id == id))
            .map_or_else(
                || fallback_hue(id),
                |row| row.with(|channel| chat_hue(channel.chat_color)),
            )
    });
    let avatar_bg = Signal::derive_local(move || format!("oklch(0.540 0.110 {:.1})", hue.get()));
    let avatar_path = Signal::derive_local(move || {
        let id = channels
            .get()
            .iter()
            .find(|row| row.with_untracked(|channel| channel.id == id))
            .and_then(|row| row.with(|channel| channel.avatar))?;
        state.avatars.with(|paths| paths.get(&id).cloned())
    });
    let viewers = Signal::derive_local(move || {
        channels
            .get()
            .iter()
            .find(|row| row.with_untracked(|channel| channel.id == id))
            .and_then(|row| row.with(|channel| channel.viewers))
    });
    let add = {
        let wall = wall.clone();
        move |_: &mut EventCx<'_, events::Click>| {
            if full.get_untracked() {
                return;
            }
            let list = channels.get_untracked();
            if wall.members(&list).is_empty() {
                // The first stream on an empty wall becomes the anchor
                // and starts playing; later additions join the wall
                // and sound independently; the anchor only drives focus.
                start_watch.run(id);
            } else {
                wall.add(&list, id);
            }
        }
    };

    view! {
        control(
            class = "cand",
            class:disabled = move || full.get(),
            tabindex = Focus::Sequential,
            a11y:label = move || format!("Add {} to wall", display_name.get()),
            on:click = add
        ) {
            box(
                class = "avatar avatar--sm",
                style:background-color = move || Some(avatar_bg.get())
            ) {
                if move || avatar_path.get().is_some() {
                    image(class = "avatar-img", src = move || avatar_path.get())
                } else {
                    text {{move || initials_sig.get()}}
                }
            }
            text(class = "cand-name") {{move || display_name.get()}}
            if move || viewers.get().is_some() {
                text(class = "cand-meta") {
                    {move || viewers.get().map_or_else(String::new, format_count)}
                }
            }
            text(class = "cand-plus") {"+"}
        }
    }
}

#[component]
#[allow(
    clippy::needless_pass_by_value,
    clippy::redundant_clone,
    clippy::too_many_lines
)]
fn ChatPill(
    id: u64,
    index: usize,
    state: UiState,
    view: ViewState,
    active: Signal<Option<u64>, LocalStorage>,
) -> impl IntoView {
    let wall = view.wall.clone();
    let channels = state.channels;
    let display_name = Signal::derive_local(move || {
        channels
            .get()
            .iter()
            .find(|row| row.with_untracked(|channel| channel.id == id))
            .map_or_else(|| format!("#{id}"), |row| row.with(channel_display_name))
    });
    let pill_color = Signal::derive_local(move || {
        let hue = channels
            .get()
            .iter()
            .find(|row| row.with_untracked(|channel| channel.id == id))
            .map_or_else(
                || fallback_hue(id),
                |row| row.with(|channel| chat_hue(channel.chat_color)),
            );
        format!("oklch(0.634 0.156 {hue:.1})")
    });
    let unread = Signal::derive_local({
        let wall = wall.clone();
        move || wall.unread.get().get(&id).copied().unwrap_or(0)
    });
    let choose = {
        let wall = wall.clone();
        move |_: &mut EventCx<'_, events::Click>| {
            // A reply draft names one room's message; switching rooms drops it.
            if wall.active_chat.get_untracked() != Some(id) {
                wall.reply_draft.set(None);
            }
            wall.active_chat.set(Some(id));
        }
    };
    let number = index + 1;

    view! {
        control(
            class = "chat-pill",
            class:active = move || active.get() == Some(id),
            tabindex = Focus::Sequential,
            a11y:label = move || format!("Chat {}", display_name.get()),
            on:click = choose
        ) {
            box(
                class = "pill-num",
                style:background-color = move || Some(pill_color.get())
            ) {
                text {{number.to_string()}}
            }
            text(class = "chat-pill__name") {{move || display_name.get()}}
            if move || unread.get() > 0 {
                box(class = "unread-dot") {
                    text {{move || unread.get().to_string()}}
                }
            }
        }
    }
}

/// A content fingerprint for one message: its text and segment shapes.
/// A deleted flag flip or an emote-image landing (text segment becoming an
/// image segment) changes it, which recreates the keyed row.
fn msg_fingerprint(msg: &ChatMessageView) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |bytes: &[u8]| {
        for &byte in bytes {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    mix(msg.text.as_bytes());
    mix(&[u8::from(msg.deleted)]);
    for segment in &msg.segments {
        match segment {
            ChatSegment::Text(text) => {
                mix(b"t");
                mix(text.as_bytes());
            }
            ChatSegment::Emote {
                image,
                code,
                zero_width,
                effects,
                ..
            } => {
                mix(b"e");
                mix(&image.to_le_bytes());
                mix(code.as_bytes());
                mix(&effects.to_le_bytes());
                mix(&[u8::from(*zero_width)]);
            }
            ChatSegment::Mention { login, .. } => {
                mix(b"m");
                mix(login.as_bytes());
            }
            ChatSegment::Link { host } => {
                mix(b"l");
                mix(host.as_bytes());
            }
        }
    }
    hash
}

/// The short chip label for a badge set, or `None` for a set the dock does
/// not chip (badges render as text in v1).
fn badge_chip(set: &str) -> Option<&'static str> {
    match set {
        "broadcaster" => Some("BC"),
        "moderator" => Some("MOD"),
        "vip" => Some("VIP"),
        "subscriber" => Some("SUB"),
        "founder" => Some("FND"),
        "premium" => Some("PRM"),
        "partner" => Some("PTR"),
        "bits" => Some("BITS"),
        "turbo" => Some("TURBO"),
        "bot-badge" => Some("BOT"),
        _ => None,
    }
}

/// `HH:MM` (UTC) for a ms-epoch timestamp.
fn fmt_clock(ms: i64) -> String {
    let secs = ms.div_euclid(1000).rem_euclid(86_400);
    format!("{:02}:{:02}", secs / 3600, (secs % 3600) / 60)
}

/// Truncates to `n` chars with an ellipsis.
fn truncate(text: &str, n: usize) -> String {
    if text.chars().count() <= n {
        text.to_owned()
    } else {
        let mut out: String = text.chars().take(n).collect();
        out.push('…');
        out
    }
}

/// Builds the render items for a room's ring: thread/highlight/pin facts
/// computed once per rebuild of the list.
fn chat_row_items(
    room: &ChatRoomView,
    account_login: Option<&str>,
    account_id: Option<u64>,
) -> Vec<ChatRowItem> {
    let can_pin_room = room.own_mod || account_id == Some(room.channel);
    let pinned_id = room.pinned.as_ref().map(|pinned| pinned.message.id.clone());
    room.recent
        .iter()
        .map(|msg| {
            let local = msg.id.starts_with("local:");
            let can_pin = can_pin_room && !local && !msg.deleted;
            let is_pinned = pinned_id.as_deref() == Some(msg.id.as_str());
            let has_thread = msg.reply.is_some()
                || room.recent.iter().any(|other| {
                    other.reply.as_ref().is_some_and(|reply| {
                        reply.parent_id == msg.id
                            || reply.thread_root_id.as_deref() == Some(msg.id.as_str())
                    })
                });
            let mention = account_login.is_some_and(|login| {
                !login.is_empty()
                    && (msg.text.to_lowercase().contains(&format!("@{login}"))
                        || msg
                            .reply
                            .as_ref()
                            .is_some_and(|reply| reply.sender_login.eq_ignore_ascii_case(login)))
            });
            let highlight = mention || msg.first_msg;
            ChatRowItem {
                key: (
                    msg.id.clone(),
                    msg_fingerprint(msg),
                    has_thread,
                    can_pin,
                    highlight,
                    is_pinned,
                ),
                msg: msg.clone(),
                has_thread,
                can_pin,
                is_pinned,
                highlight,
            }
        })
        .collect()
}

/// The active room as a signal, from the rooms-by-channel rows.
fn active_room_signal(
    rooms: RwSignal<Rc<Vec<RwSignal<ChatRoomView, LocalStorage>>>, LocalStorage>,
    active: Signal<Option<u64>, LocalStorage>,
) -> Signal<Option<ChatRoomView>, LocalStorage> {
    Signal::derive_local(move || {
        let id = active.get()?;
        rooms
            .get()
            .iter()
            .find(|row| row.with_untracked(|room| room.channel == id))
            .map(|row| row.get())
    })
}

#[component]
#[allow(clippy::needless_pass_by_value, clippy::redundant_clone)]
fn ChatDockBody(
    state: UiState,
    view: ViewState,
    active: Signal<Option<u64>, LocalStorage>,
) -> impl IntoView {
    let wall = view.wall.clone();
    let intents = Rc::clone(&view.intents);
    let room = active_room_signal(state.chat_rooms, active);
    let account_id = Signal::derive_local({
        let auth = state.auth;
        move || auth.with(|auth| auth.account.as_ref().map(|account| account.user_id))
    });
    let account_login = Signal::derive_local({
        let auth = state.auth;
        move || auth.with(|auth| auth.account.as_ref().map(|account| account.login.clone()))
    });
    let show_ts = Signal::derive_local({
        let settings = state.settings;
        move || settings.with(|settings| settings.chat.show_timestamps)
    });
    let images = state.emote_images;
    let send_chat: Rc<dyn Fn()> = {
        let wall = wall.clone();
        let intents = Rc::clone(&intents);
        let state = state.clone();
        Rc::new(move || {
            let Some(channel) = active.get_untracked() else {
                return;
            };
            let text = wall.chat_draft.get_untracked();
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return;
            }
            let reply_to = wall
                .reply_draft
                .get_untracked()
                .map(|draft| draft.parent_id);
            intents.send(Request::ChatSend {
                channel,
                text: trimmed.to_owned(),
                reply_to,
            });
            wall.chat_draft.set(String::new());
            wall.reply_draft.set(None);
            state.clear_chat_notice(channel);
        })
    };
    let chat_edit = Signal::derive_local({
        let auth = state.auth;
        move || auth.with(|auth| auth.chat_edit)
    });
    let needs_chat_login = Signal::derive_local({
        let auth = state.auth;
        move || auth.with(|auth| auth.account.is_some() && !auth.chat_edit)
    });
    let composer_disabled = Signal::derive_local(move || {
        room.get()
            .is_none_or(|room| room.status != ChatRoomStatus::Joined)
            || !chat_edit.get()
    });
    let placeholder = Signal::derive_local(move || match room.get() {
        Some(room) => match room.status {
            ChatRoomStatus::Joined => {
                if chat_edit.get() {
                    "Send a message".to_owned()
                } else {
                    "Log in again to send chat".to_owned()
                }
            }
            ChatRoomStatus::Joining => "Joining chat…".to_owned(),
            ChatRoomStatus::Failed(_) => "Chat unavailable".to_owned(),
            ChatRoomStatus::SignedOut => "Sign in to chat".to_owned(),
        },
        None => "Send a message".to_owned(),
    });
    let notice = Signal::derive_local({
        let notices = state.chat_notices;
        move || {
            let id = active.get()?;
            notices.get().get(&id).cloned()
        }
    });
    let reply_draft_sig = wall.reply_draft;
    let clear_reply: Rc<dyn Fn()> = {
        let wall = wall.clone();
        Rc::new(move || wall.reply_draft.set(None))
    };
    let poll_sig = Signal::derive_local(move || room.get().and_then(|room| room.poll));
    let poll_choice_ids = Signal::derive_local({
        move || {
            poll_sig.get().map_or_else(Vec::new, |poll| {
                poll.choices
                    .iter()
                    .map(|choice| choice.id.clone())
                    .collect()
            })
        }
    });
    let pin_state = state.clone();
    let pin_view = view.clone();
    let pred_state = state.clone();
    let pred_view = view.clone();
    let thread_state = state.clone();
    let thread_view = view.clone();
    let list_state = state.clone();
    let list_view = view.clone();

    view! {
        column(class = "chat-body") {
            ChatPinCard(state = pin_state, view = pin_view, room = room, account_id = account_id)
            ChatPredictionCard(state = pred_state, view = pred_view, room = room)
            if move || poll_sig.get().is_some() {
                column(class = "chat-card chat-poll") {
                    row(class = "card-head") {
                        text(class = "card-title") {{move || poll_sig.get().map_or_else(String::new, |poll| poll.title)}}
                        spacer()
                        text(class = "card-status") {{move || poll_sig.get().map_or_else(String::new, |poll| poll.status)}}
                    }
                    for choice_id in move || poll_choice_ids.get(), key = |id: &String| id.clone() {
                        ChatPollRow(poll = poll_sig, choice_id = choice_id.clone())
                    }
                }
            }
            ChatThreadPanel(state = thread_state, view = thread_view, room = room)
            ScrollArea(class = "chat-messages") {
                column(class = "chat-msg-list") {
                    if move || room.get().is_none() {
                        text(class = "chat-empty") {"Open a stream on the wall to join its chat."}
                    }
                    if move || room.get().is_some_and(|room| room.status == ChatRoomStatus::SignedOut) {
                        text(class = "chat-empty") {"Sign in to read and send chat."}
                    }
                    if move || room.get().is_some_and(|room| matches!(room.status, ChatRoomStatus::Failed(_))) {
                        text(class = "chat-empty") {{move || match room.get() {
                            Some(room) => match room.status {
                                ChatRoomStatus::Failed(reason) => format!("Chat unavailable: {reason}"),
                                _ => String::new(),
                            },
                            None => String::new(),
                        }}}
                    }
                    if move || room.get().is_some_and(|room| room.recent.is_empty())
                        && room.get().is_some_and(|room| room.status == ChatRoomStatus::Joined)
                    {
                        text(class = "chat-empty") {"No messages yet. Say hello."}
                    }
                    for item in move || {
                        let Some(room) = room.get() else {
                            return Vec::new();
                        };
                        chat_row_items(&room, account_login.get().as_deref(), account_id.get())
                    }, key = |item: &ChatRowItem| item.key.clone() {
                        ChatMessageRow(
                            state = list_state.clone(),
                            view = list_view.clone(),
                            item = item.clone(),
                            images = images,
                            show_ts = show_ts
                        )
                    }
                }
            }
            if move || reply_draft_sig.get().is_some() {
                row(class = "chat-reply-strip") {
                    text(class = "chat-reply-label") {{move || reply_draft_sig.get().map_or_else(String::new, |draft| {
                        format!("Replying to {}: {}", draft.sender_display_name, truncate(&draft.body, 48))
                    })}}
                    control(
                        class = "chat-reply-clear",
                        tabindex = Focus::Sequential,
                        a11y:label = "Cancel reply",
                        on:click = {
                            let clear_reply = Rc::clone(&clear_reply);
                            move |_: &mut EventCx<'_, events::Click>| clear_reply()
                        }
                    ) {"Clear"}
                }
            }
            if move || needs_chat_login.get() {
                text(class = "chat-notice") {"Chat sending needs a fresh sign-in (chat:edit)."}
            }
            if move || notice.get().is_some() {
                text(class = "chat-notice") {{move || notice.get().unwrap_or_default()}}
            }
            row(class = "chat-input-row") {
                Input(
                    value = wall.chat_draft,
                    placeholder = placeholder,
                    disabled = composer_disabled,
                    class = "chat-input",
                    on:key_down = {
                        let send_chat = Rc::clone(&send_chat);
                        move |ev| on_enter(ev, || send_chat())
                    }
                )
                control(
                    class = "chat-send",
                    class:disabled = composer_disabled,
                    tabindex = Focus::Sequential,
                    a11y:label = "Send",
                    on:click = {
                        let send_chat = Rc::clone(&send_chat);
                        move |_| send_chat()
                    }
                ) {"Send"}
            }
        }
    }
}

#[component]
#[allow(clippy::needless_pass_by_value, clippy::redundant_clone)]
fn ChatPinCard(
    state: UiState,
    view: ViewState,
    room: Signal<Option<ChatRoomView>, LocalStorage>,
    account_id: Signal<Option<u64>, LocalStorage>,
) -> impl IntoView {
    let wall = view.wall.clone();
    let pinned = Signal::derive_local(move || room.get().and_then(|room| room.pinned));
    let visible = Signal::derive_local({
        let wall = wall.clone();
        move || {
            pinned.get().is_some_and(|pinned| {
                wall.hidden_pin.get().as_deref() != Some(pinned.message.id.as_str())
            })
        }
    });
    let body_state = state.clone();
    let body_view = view.clone();

    view! {
        if move || visible.get() {
            ChatPinCardBody(state = body_state.clone(), view = body_view.clone(), room = room, account_id = account_id)
        }
    }
}

#[component]
#[allow(clippy::needless_pass_by_value, clippy::redundant_clone)]
fn ChatPinCardBody(
    state: UiState,
    view: ViewState,
    room: Signal<Option<ChatRoomView>, LocalStorage>,
    account_id: Signal<Option<u64>, LocalStorage>,
) -> impl IntoView {
    let wall = view.wall.clone();
    let pinned = Signal::derive_local(move || room.get().and_then(|room| room.pinned));
    let can_pin = Signal::derive_local({
        move || {
            room.get()
                .is_some_and(|room| room.own_mod || account_id.get() == Some(room.channel))
        }
    });
    let segments = Signal::derive_local({
        move || {
            pinned
                .get()
                .map_or_else(Vec::new, |pinned| pinned.message.segments)
        }
    });
    let images = state.emote_images;
    let unpin: Rc<dyn Fn()> = {
        let intents = Rc::clone(&view.intents);
        Rc::new(move || {
            if let Some(room) = room.get_untracked() {
                intents.send(Request::ChatUnpin {
                    channel: room.channel,
                });
            }
        })
    };
    let retime: Rc<dyn Fn()> = {
        let intents = Rc::clone(&view.intents);
        Rc::new(move || {
            if let Some(room) = room.get_untracked() {
                intents.send(Request::ChatPinSetDuration {
                    channel: room.channel,
                    duration_secs: Some(900),
                });
            }
        })
    };
    let hide: Rc<dyn Fn()> = {
        let wall = wall.clone();
        Rc::new(move || {
            if let Some(pinned) = pinned.get_untracked() {
                wall.hidden_pin.set(Some(pinned.message.id));
            }
        })
    };

    view! {
        column(class = "chat-pin-card") {
            row(class = "pin-head") {
                text(class = "pin-label") {"Pinned"}
                text(class = "pin-by") {{move || pinned.get().map_or_else(String::new, |pinned| {
                    format!("by {}", pinned.pinned_by_display_name)
                })}}
                spacer()
                if move || can_pin.get() {
                    control(
                        class = "pin-btn",
                        tabindex = Focus::Sequential,
                        a11y:label = "Unpin",
                        on:click = {
                            let unpin = Rc::clone(&unpin);
                            move |_: &mut EventCx<'_, events::Click>| unpin()
                        }
                    ) {"Unpin"}
                    control(
                        class = "pin-btn",
                        tabindex = Focus::Sequential,
                        a11y:label = "Pin for 15 minutes",
                        on:click = {
                            let retime = Rc::clone(&retime);
                            move |_: &mut EventCx<'_, events::Click>| retime()
                        }
                    ) {"15m"}
                }
                control(
                    class = "pin-btn",
                    tabindex = Focus::Sequential,
                    a11y:label = "Hide pinned message",
                    on:click = {
                        let hide = Rc::clone(&hide);
                        move |_: &mut EventCx<'_, events::Click>| hide()
                    }
                ) {"Hide"}
            }
            row(class = "pin-body") {
                text(class = "pin-sender") {{move || pinned.get().map_or_else(String::new, |pinned| {
                    pinned.message.sender.display_name.clone()
                })}}
                ChatSegments(segments = segments, images = images)
            }
            if move || pinned.get().is_some_and(|pinned| pinned.ends_at_ms.is_some()) {
                text(class = "pin-expiry") {{move || pinned.get().and_then(|pinned| pinned.ends_at_ms).map_or_else(String::new, |ends| {
                    format!("until {}", fmt_clock(ends))
                })}}
            }
        }
    }
}

#[component]
#[allow(clippy::needless_pass_by_value, clippy::redundant_clone)]
fn ChatPredictionCard(
    state: UiState,
    view: ViewState,
    room: Signal<Option<ChatRoomView>, LocalStorage>,
) -> impl IntoView {
    let prediction = Signal::derive_local(move || room.get().and_then(|room| room.prediction));
    let signed_in = Signal::derive_local({
        let auth = state.auth;
        move || auth.with(|auth| auth.account.is_some())
    });
    let body_state = state.clone();
    let body_view = view.clone();

    view! {
        if move || prediction.get().is_some() {
            ChatPredictionCardBody(
                state = body_state.clone(),
                view = body_view.clone(),
                room = room,
                signed_in = signed_in
            )
        }
    }
}

#[component]
#[allow(clippy::needless_pass_by_value, clippy::redundant_clone)]
fn ChatPredictionCardBody(
    state: UiState,
    view: ViewState,
    room: Signal<Option<ChatRoomView>, LocalStorage>,
    signed_in: Signal<bool, LocalStorage>,
) -> impl IntoView {
    let wall = view.wall.clone();
    let bet_outcome_sig = wall.bet_outcome;
    let now = view.now;
    let prediction = Signal::derive_local(move || room.get().and_then(|room| room.prediction));
    let outcome_ids = Signal::derive_local({
        move || {
            prediction.get().map_or_else(Vec::new, |prediction| {
                prediction
                    .outcomes
                    .iter()
                    .map(|outcome| outcome.id.clone())
                    .collect()
            })
        }
    });
    let row_view = view.clone();
    let bet_state = state.clone();
    let bet_view = view.clone();

    view! {
        column(class = "chat-card chat-prediction") {
            row(class = "card-head") {
                text(class = "card-title") {{move || prediction.get().map_or_else(String::new, |prediction| prediction.title)}}
                spacer()
                text(class = "card-status") {{move || prediction.get().map_or_else(String::new, |prediction| {
                    use siphon_shared::riffle::PredictionStatus;
                    match prediction.status {
                        PredictionStatus::Active => prediction.locks_at_ms.map_or_else(|| "Live".to_owned(), |locks| {
                            let remaining = locks - now.get();
                            if remaining > 0 {
                                format!("locks in {}", format_duration_ms(u64::try_from(remaining).unwrap_or(0)))
                            } else {
                                "locking…".to_owned()
                            }
                        }),
                        PredictionStatus::Locked => "Locked".to_owned(),
                        PredictionStatus::ResolvePending => "Resolving…".to_owned(),
                        PredictionStatus::Resolved => "Resolved".to_owned(),
                        PredictionStatus::CancelPending => "Cancelling…".to_owned(),
                        PredictionStatus::Canceled => "Cancelled".to_owned(),
                    }
                })}}
            }
            if move || !signed_in.get()
                && prediction.get().is_some_and(|prediction| {
                    prediction.status == siphon_shared::riffle::PredictionStatus::Active
                })
            {
                text(class = "bet-balance") {"Sign in to bet"}
            }
            for outcome_id in move || outcome_ids.get(), key = |id: &String| id.clone() {
                ChatOutcomeRow(
                    view = row_view.clone(),
                    room = room,
                    outcome_id = outcome_id.clone(),
                    signed_in = signed_in
                )
            }
            if move || prediction.get().is_some_and(|prediction| prediction.your_bet.is_some()) {
                text(class = "your-bet") {{move || {
                    let Some(prediction) = prediction.get() else {
                        return String::new();
                    };
                    let Some(bet) = &prediction.your_bet else {
                        return String::new();
                    };
                    let title = prediction.outcomes.iter().find(|outcome| outcome.id == bet.outcome_id).map_or_else(|| "?".to_owned(), |outcome| outcome.title.clone());
                    let outcome_text = match (&bet.result, bet.points_won) {
                        (Some(result), Some(won)) => format!(" · {result} {won}"),
                        (Some(result), None) => format!(" · {result}"),
                        (None, _) => String::new(),
                    };
                    format!("Your pick: {title} · {} pts{outcome_text}", bet.points)
                }}}
            }
            if move || bet_outcome_sig.get().is_some() {
                ChatBetForm(state = bet_state.clone(), view = bet_view.clone(), room = room)
            }
        }
    }
}

#[component]
#[allow(clippy::needless_pass_by_value, clippy::redundant_clone)]
fn ChatBetForm(
    state: UiState,
    view: ViewState,
    room: Signal<Option<ChatRoomView>, LocalStorage>,
) -> impl IntoView {
    let wall = view.wall.clone();
    let intents = Rc::clone(&view.intents);
    let balance = state.points_balance;
    let bet_amount_sig = wall.bet_amount;
    let place: Rc<dyn Fn()> = {
        let wall = wall.clone();
        let intents = Rc::clone(&intents);
        Rc::new(move || {
            let Some((prediction_id, outcome_id)) = wall.bet_outcome.get_untracked() else {
                return;
            };
            let Some(room) = room.get_untracked() else {
                return;
            };
            let Ok(points) = wall.bet_amount.get_untracked().trim().parse::<u64>() else {
                return;
            };
            intents.send(Request::PredictionPlaceBet {
                channel: room.channel,
                prediction_id,
                outcome_id,
                points,
            });
            wall.bet_outcome.set(None);
            wall.bet_amount.set(String::new());
        })
    };

    view! {
        row(class = "bet-form") {
            Input(
                value = bet_amount_sig,
                placeholder = "Points",
                class = "bet-amount"
            )
            for amount in move || ["10", "100", "1000"].into_iter().collect::<Vec<_>>(), key = |amount: &&str| *amount {
                control(
                    class = "pin-btn",
                    tabindex = Focus::Sequential,
                    a11y:label = move || format!("Bet {amount} points"),
                    on:click = {
                        let wall = wall.clone();
                        let amount = (*amount).to_owned();
                        move |_: &mut EventCx<'_, events::Click>| wall.bet_amount.set(amount.clone())
                    }
                ) {{(*amount).to_owned()}}
            }
            control(
                class = "chat-send",
                tabindex = Focus::Sequential,
                a11y:label = "Place bet",
                on:click = {
                    let place = Rc::clone(&place);
                    move |_: &mut EventCx<'_, events::Click>| place()
                }
            ) {"Bet"}
            text(class = "bet-balance") {{move || balance.get().map_or_else(String::new, |balance| format!("of {balance}"))}}
        }
    }
}

#[component]
#[allow(clippy::needless_pass_by_value, clippy::redundant_clone)]
fn ChatOutcomeRow(
    view: ViewState,
    room: Signal<Option<ChatRoomView>, LocalStorage>,
    outcome_id: String,
    signed_in: Signal<bool, LocalStorage>,
) -> impl IntoView {
    let wall = view.wall.clone();
    let outcome = Signal::derive_local({
        let outcome_id = outcome_id.clone();
        move || {
            room.get()
                .and_then(|room| room.prediction)
                .and_then(|prediction| {
                    prediction
                        .outcomes
                        .into_iter()
                        .find(|outcome| outcome.id == outcome_id)
                })
        }
    });
    let totals = Signal::derive_local({
        let outcome_id = outcome_id.clone();
        move || {
            let prediction = room.get().and_then(|room| room.prediction)?;
            let total: u64 = prediction
                .outcomes
                .iter()
                .map(|outcome| outcome.points)
                .sum();
            let outcome = prediction
                .outcomes
                .iter()
                .find(|outcome| outcome.id == outcome_id)?;
            let pct = outcome
                .points
                .checked_mul(100)
                .and_then(|scaled| scaled.checked_div(total))
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0);
            Some((outcome.points, outcome.users, pct))
        }
    });
    let picked = Signal::derive_local({
        let outcome_id = outcome_id.clone();
        move || {
            room.get()
                .and_then(|room| room.prediction)
                .and_then(|prediction| prediction.your_bet)
                .is_some_and(|bet| bet.outcome_id == outcome_id)
        }
    });
    let pick = {
        let wall = wall.clone();
        let outcome_id = outcome_id.clone();
        move |_: &mut EventCx<'_, events::Click>| {
            use siphon_shared::riffle::PredictionStatus;
            if !signed_in.get_untracked() {
                return;
            }
            if let Some(prediction) = room.get_untracked().and_then(|room| room.prediction)
                && prediction.status == PredictionStatus::Active
            {
                wall.bet_outcome
                    .set(Some((prediction.id, outcome_id.clone())));
            }
        }
    };

    view! {
        column(
            class = "chat-outcome",
            class:winner = move || {
                room.get().and_then(|room| room.prediction).is_some_and(|prediction| {
                    prediction.winning_outcome_id.as_deref() == Some(outcome_id.as_str())
                })
            }
        ) {
            row(class = "outcome-head") {
                control(
                    class = "outcome-btn",
                    class:picked = move || picked.get(),
                    class:disabled = move || !signed_in.get(),
                    tabindex = Focus::Sequential,
                    a11y:label = move || outcome.get().map_or_else(String::new, |outcome| outcome.title),
                    on:click = pick
                ) {
                    text {{move || outcome.get().map_or_else(String::new, |outcome| outcome.title)}}
                }
                spacer()
                text(class = "outcome-stats") {{move || totals.get().map_or_else(String::new, |(points, users, pct)| {
                    format!("{points} pts · {users} · {pct}%")
                })}}
            }
            box(class = "outcome-track") {
                box(
                    class = "outcome-fill",
                    style:width = move || Some(format!("{}%", totals.get().map_or(0, |totals| totals.2)))
                ) {}
            }
            if move || outcome.get().is_some_and(|outcome| !outcome.top_predictors.is_empty()) {
                text(class = "outcome-top") {{move || outcome.get().and_then(|outcome| outcome.top_predictors.first().map(|top| {
                    format!("top: {} · {}", top.display_name, top.points)
                })).unwrap_or_default()}}
            }
        }
    }
}

#[component]
#[allow(clippy::needless_pass_by_value, clippy::redundant_clone)]
fn ChatPollRow(
    poll: Signal<Option<siphon_shared::riffle::PollView>, LocalStorage>,
    choice_id: String,
) -> impl IntoView {
    let choice = Signal::derive_local({
        let choice_id = choice_id.clone();
        move || {
            poll.get().and_then(|poll| {
                poll.choices
                    .into_iter()
                    .find(|choice| choice.id == choice_id)
            })
        }
    });
    let pct = Signal::derive_local({
        let choice_id = choice_id.clone();
        move || {
            let poll = poll.get()?;
            let choice = poll.choices.iter().find(|choice| choice.id == choice_id)?;
            choice
                .votes_total
                .checked_mul(100)
                .and_then(|scaled| scaled.checked_div(poll.total_votes))
                .and_then(|n| u32::try_from(n).ok())
                .or(Some(0))
        }
    });

    view! {
        column(class = "chat-outcome") {
            row(class = "outcome-head") {
                text {{move || choice.get().map_or_else(String::new, |choice| choice.title)}}
                spacer()
                text(class = "outcome-stats") {{move || choice.get().map_or_else(String::new, |choice| {
                    format!("{} votes", choice.votes_total)
                })}}
            }
            box(class = "outcome-track") {
                box(
                    class = "outcome-fill",
                    style:width = move || Some(format!("{}%", pct.get().unwrap_or(0)))
                ) {}
            }
        }
    }
}

#[component]
#[allow(clippy::needless_pass_by_value, clippy::redundant_clone)]
fn ChatThreadPanel(
    state: UiState,
    view: ViewState,
    room: Signal<Option<ChatRoomView>, LocalStorage>,
) -> impl IntoView {
    let open_thread_sig = view.wall.open_thread;
    let body_state = state.clone();
    let body_view = view.clone();

    view! {
        if move || open_thread_sig.get().is_some() {
            ChatThreadPanelBody(state = body_state.clone(), view = body_view.clone(), room = room)
        }
    }
}

#[component]
#[allow(clippy::needless_pass_by_value, clippy::redundant_clone)]
fn ChatThreadPanelBody(
    state: UiState,
    view: ViewState,
    room: Signal<Option<ChatRoomView>, LocalStorage>,
) -> impl IntoView {
    let wall = view.wall.clone();
    let account_id = Signal::derive_local({
        let auth = state.auth;
        move || auth.with(|auth| auth.account.as_ref().map(|account| account.user_id))
    });
    let account_login = Signal::derive_local({
        let auth = state.auth;
        move || auth.with(|auth| auth.account.as_ref().map(|account| account.login.clone()))
    });
    let show_ts = Signal::derive_local({
        let settings = state.settings;
        move || settings.with(|settings| settings.chat.show_timestamps)
    });
    let images = state.emote_images;
    let items = Signal::derive_local({
        let wall = wall.clone();
        move || {
            let Some(thread_root_id) = wall.open_thread.get() else {
                return Vec::new();
            };
            let Some(room) = room.get() else {
                return Vec::new();
            };
            chat_row_items(&room, account_login.get().as_deref(), account_id.get())
                .into_iter()
                .filter(|item| {
                    item.msg.id == thread_root_id
                        || item.msg.reply.as_ref().is_some_and(|reply| {
                            reply.parent_id == thread_root_id
                                || reply.thread_root_id.as_deref() == Some(thread_root_id.as_str())
                        })
                })
                .collect()
        }
    });
    let close: Rc<dyn Fn()> = {
        let wall = wall.clone();
        Rc::new(move || wall.open_thread.set(None))
    };
    let row_state = state.clone();
    let row_view = view.clone();

    view! {
        column(class = "chat-thread") {
            row(class = "thread-head") {
                text(class = "card-title") {"Thread"}
                spacer()
                control(
                    class = "pin-btn",
                    tabindex = Focus::Sequential,
                    a11y:label = "Close thread",
                    on:click = {
                        let close = Rc::clone(&close);
                        move |_: &mut EventCx<'_, events::Click>| close()
                    }
                ) {"Close"}
            }
            ScrollArea(class = "thread-scroll") {
                column(class = "chat-msg-list") {
                    for item in move || items.get(), key = |item: &ChatRowItem| item.key.clone() {
                        ChatMessageRow(
                            state = row_state.clone(),
                            view = row_view.clone(),
                            item = item.clone(),
                            images = images,
                            show_ts = show_ts
                        )
                    }
                }
            }
        }
    }
}

/// A click handler shared into conditional blocks (the settings panel's
/// `Rc<dyn Fn()>` pattern, with the event).
type ClickHandler = Rc<dyn Fn(&mut EventCx<'_, events::Click>)>;

#[component]
#[allow(clippy::needless_pass_by_value, clippy::redundant_clone)]
fn ChatMessageRow(
    state: UiState,
    view: ViewState,
    item: ChatRowItem,
    images: RwSignal<Rc<HashMap<u128, String>>, LocalStorage>,
    show_ts: Signal<bool, LocalStorage>,
) -> impl IntoView {
    let _ = state;
    let wall = view.wall.clone();
    let intents = Rc::clone(&view.intents);
    let msg = item.msg.clone();
    let deleted = msg.deleted;
    let is_local = msg.id.starts_with("local:");
    let kind_text = match &msg.kind {
        ChatKind::Normal | ChatKind::Action => None,
        ChatKind::Announcement => Some("Announcement".to_owned()),
        ChatKind::Notice(id) => Some(id.clone()),
    };
    let is_action = msg.kind == ChatKind::Action;
    let sender_name = msg.sender.display_name.clone();
    let sender_color = msg.sender.color.map(|color| color.to_string());
    let badges = msg.sender.badges.clone();
    let segments = msg.segments.clone();
    let segments_sig = Signal::derive_local(move || segments.clone());
    let bits = msg.bits;
    let sent = msg.sent_at_ms;
    let source_login = msg
        .source
        .as_ref()
        .map(|source| source.channel_login.clone());
    let reply_text = msg.reply.as_ref().map(|reply| {
        format!(
            "Reply to {}: {}",
            reply.sender_display_name,
            truncate(&reply.body, 64)
        )
    });
    let chips: Vec<(usize, String)> = badges
        .iter()
        .filter_map(|badge| badge_chip(&badge.set).map(str::to_owned))
        .enumerate()
        .collect();
    let reply_cond = reply_text.clone();
    let kind_cond = kind_text.clone();
    let source_cond = source_login.clone();
    let source_text = source_login.map_or_else(String::new, |source| format!("({source})"));
    let thread_root = msg
        .reply
        .as_ref()
        .and_then(|reply| reply.thread_root_id.clone())
        .unwrap_or_else(|| msg.id.clone());
    let reply_click: ClickHandler = {
        let wall = wall.clone();
        let msg = msg.clone();
        Rc::new(move |_: &mut EventCx<'_, events::Click>| {
            wall.reply_draft.set(Some(ChatReplyDraft {
                parent_id: msg.id.clone(),
                sender_display_name: msg.sender.display_name.clone(),
                body: msg.text.clone(),
            }));
        })
    };
    let thread_click: ClickHandler = {
        let wall = wall.clone();
        let thread_root = thread_root.clone();
        Rc::new(move |_: &mut EventCx<'_, events::Click>| {
            wall.open_thread.set(Some(thread_root.clone()));
        })
    };
    let pin_click: ClickHandler = {
        let intents = Rc::clone(&intents);
        let msg = msg.clone();
        Rc::new(move |_: &mut EventCx<'_, events::Click>| {
            intents.send(Request::ChatPin {
                channel: msg.channel,
                message_id: msg.id.clone(),
                duration_secs: None,
            });
        })
    };
    let unpin_click: ClickHandler = {
        let intents = Rc::clone(&intents);
        let channel = msg.channel;
        Rc::new(move |_: &mut EventCx<'_, events::Click>| {
            intents.send(Request::ChatUnpin { channel });
        })
    };

    view! {
        column(
            class = "chat-msg",
            class:deleted = move || deleted,
            class:highlight = move || item.highlight,
            class:action = move || is_action
        ) {
            if move || reply_cond.is_some() {
                text(class = "chat-reply-quote") {{reply_text.as_ref().map_or_else(String::new, Clone::clone)}}
            }
            row(class = "chat-msg-line") {
                if move || show_ts.get() {
                    text(class = "chat-time") {{fmt_clock(sent)}}
                }
                if move || kind_cond.is_some() {
                    text(class = "chat-kind") {{kind_text.as_ref().map_or_else(String::new, Clone::clone)}}
                }
                for chip in move || chips.clone(), key = |chip: &(usize, String)| chip.0 {
                    text(class = "chat-badge") {{chip.1.clone()}}
                }
                text(
                    class = "chat-sender",
                    style:color = move || sender_color.clone()
                ) {{sender_name}}
                if move || source_cond.is_some() {
                    text(class = "chat-source") {{source_text.clone()}}
                }
                text(class = "chat-colon") {":"}
                if move || deleted {
                    text(class = "chat-deleted") {"message deleted"}
                } else {
                    ChatSegments(segments = segments_sig, images = images)
                }
                if move || bits.is_some() {
                    text(class = "chat-bits") {{format!("◆{}", bits.unwrap_or(0))}}
                }
            }
            if move || !deleted && !is_local {
                row(class = "chat-msg-actions") {
                    control(
                        class = "msg-action",
                        tabindex = Focus::Sequential,
                        a11y:label = "Reply",
                        on:click = {
                            let reply_click = Rc::clone(&reply_click);
                            move |ev: &mut EventCx<'_, events::Click>| reply_click(ev)
                        }
                    ) {"Reply"}
                    control(
                        class = "msg-action",
                        class:hidden = move || !item.has_thread,
                        tabindex = Focus::Sequential,
                        a11y:label = "View thread",
                        on:click = {
                            let thread_click = Rc::clone(&thread_click);
                            move |ev: &mut EventCx<'_, events::Click>| thread_click(ev)
                        }
                    ) {"Thread"}
                    control(
                        class = "msg-action",
                        class:hidden = move || !item.is_pinned,
                        tabindex = Focus::Sequential,
                        a11y:label = "Unpin",
                        on:click = {
                            let unpin_click = Rc::clone(&unpin_click);
                            move |ev: &mut EventCx<'_, events::Click>| unpin_click(ev)
                        }
                    ) {"Unpin"}
                    control(
                        class = "msg-action",
                        class:hidden = move || item.is_pinned || !item.can_pin,
                        tabindex = Focus::Sequential,
                        a11y:label = "Pin",
                        on:click = {
                            let pin_click = Rc::clone(&pin_click);
                            move |ev: &mut EventCx<'_, events::Click>| pin_click(ev)
                        }
                    ) {"Pin"}
                }
            }
        }
    }
}

/// One render unit of a message body: a lone segment, or an emote stack —
/// a base emote plus the zero-width emotes that overlay it (WideAlert and
/// kin, which 7TV renders centered on top of the previous emote).
#[derive(Clone)]
enum SegmentGroup {
    Single(ChatSegment),
    Stack(Vec<ChatSegment>),
}

/// Groups zero-width emote segments onto the emote before them. A
/// zero-width emote with nothing to stack on (message start, after text)
/// stays a lone segment and renders at its natural wide size.
fn group_segments(segments: &[ChatSegment]) -> Vec<SegmentGroup> {
    let mut out: Vec<SegmentGroup> = Vec::new();
    let mut stack: Option<Vec<ChatSegment>> = None;
    for segment in segments {
        let zero_width = matches!(
            segment,
            ChatSegment::Emote {
                zero_width: true,
                ..
            }
        );
        if zero_width && let Some(stack) = stack.as_mut() {
            stack.push(segment.clone());
            continue;
        }
        if let Some(stack) = stack.take() {
            out.push(SegmentGroup::Stack(stack));
        }
        if matches!(
            segment,
            ChatSegment::Emote {
                zero_width: false,
                ..
            }
        ) {
            stack = Some(vec![segment.clone()]);
        } else {
            out.push(SegmentGroup::Single(segment.clone()));
        }
    }
    if let Some(stack) = stack.take() {
        out.push(SegmentGroup::Stack(stack));
    }
    out
}

#[component]
#[allow(clippy::needless_pass_by_value, clippy::redundant_clone)]
fn ChatSegments(
    segments: Signal<Vec<ChatSegment>, LocalStorage>,
    images: RwSignal<Rc<HashMap<u128, String>>, LocalStorage>,
) -> impl IntoView {
    view! {
        row(class = "chat-segments") {
            for item in move || group_segments(&segments.get()).into_iter().enumerate().collect::<Vec<_>>(), key = |item: &(usize, SegmentGroup)| item.0 {
                ChatSegmentGroupView(group = item.1.clone(), images = images)
            }
        }
    }
}

#[component]
#[allow(clippy::needless_pass_by_value, clippy::redundant_clone)]
fn ChatSegmentGroupView(
    group: SegmentGroup,
    images: RwSignal<Rc<HashMap<u128, String>>, LocalStorage>,
) -> impl IntoView {
    view! {
        { match group {
            SegmentGroup::Single(segment) => view! {
                box(class = "chat-seg") {
                    ChatSegmentView(segment = segment, images = images)
                }
            },
            SegmentGroup::Stack(segments) => view! {
                box(class = "emote-stack") {
                    for item in move || segments.iter().cloned().enumerate().collect::<Vec<_>>(), key = |item: &(usize, ChatSegment)| item.0 {
                        ChatStackSegmentView(segment = item.1.clone(), images = images)
                    }
                }
            },
        } }
    }
}

/// FFZ effect transforms: horizontal/vertical flips and doubled width
/// (`ffzX`, `ffzY`, `ffzW`) as one scale so combined modifiers compose.
fn emote_effects_transform(effects: u32) -> Option<String> {
    let mut sx = 1.0f32;
    let mut sy = 1.0f32;
    if effects & FFZ_EFFECT_FLIP_X != 0 {
        sx = -sx;
    }
    if effects & FFZ_EFFECT_FLIP_Y != 0 {
        sy = -sy;
    }
    if effects & FFZ_EFFECT_GROW_X != 0 {
        sx *= 2.0;
    }
    if (sx - 1.0).abs() < f32::EPSILON && (sy - 1.0).abs() < f32::EPSILON {
        None
    } else {
        Some(format!("scale({sx}, {sy})"))
    }
}

/// FFZ effect filters (`ffzCursed`, `ffzHyper`, greyscale/sepia).
fn emote_effects_filter(effects: u32) -> Option<String> {
    if effects & FFZ_EFFECT_CURSED != 0 {
        Some("grayscale(1) brightness(0.7) contrast(2.5)".to_owned())
    } else if effects & FFZ_EFFECT_HYPER_RED != 0 {
        Some("brightness(0.2) sepia(1) brightness(2.2) contrast(3) saturate(8)".to_owned())
    } else if effects & FFZ_EFFECT_GREYSCALE != 0 {
        Some("grayscale(1)".to_owned())
    } else if effects & FFZ_EFFECT_SEPIA != 0 {
        Some("sepia(1)".to_owned())
    } else {
        None
    }
}

/// One emote inside a stack: the base renders in flow; zero-width ones
/// overlay it centered (see `.emote-stack .chat-emote.zw` in css.rs).
#[component]
#[allow(clippy::needless_pass_by_value, clippy::redundant_clone)]
fn ChatStackSegmentView(
    segment: ChatSegment,
    images: RwSignal<Rc<HashMap<u128, String>>, LocalStorage>,
) -> impl IntoView {
    view! {
        { match segment {
            ChatSegment::Emote { image, code, zero_width, effects, .. } => view! {
                box(class = "chat-seg") {
                    image(
                        class = "chat-emote",
                        class:zw = move || zero_width,
                        class:fx-rainbow = move || effects & FFZ_EFFECT_RAINBOW != 0,
                        class:fx-rotate = move || effects & FFZ_EFFECT_ROTATE != 0,
                        class:fx-jam = move || effects & FFZ_EFFECT_JAM != 0,
                        class:fx-bounce = move || effects & FFZ_EFFECT_BOUNCE != 0,
                        class:hidden = move || !images.with(|map| map.contains_key(&image)),
                        style:transform = move || emote_effects_transform(effects),
                        style:filter = move || emote_effects_filter(effects),
                        src = move || images.with(|map| map.get(&image).cloned())
                    )
                    text(
                        class = "chat-emote-fallback",
                        class:hidden = move || images.with(|map| map.contains_key(&image))
                    ) {{code}}
                }
            },
            other => view! {
                box(class = "chat-seg") {
                    ChatSegmentView(segment = other, images = images)
                }
            },
        } }
    }
}

#[component]
#[allow(clippy::needless_pass_by_value, clippy::redundant_clone)]
fn ChatSegmentView(
    segment: ChatSegment,
    images: RwSignal<Rc<HashMap<u128, String>>, LocalStorage>,
) -> impl IntoView {
    view! {
        { match segment {
            ChatSegment::Text(text) => view! { box(class = "chat-seg") { text {{text}} } },
            ChatSegment::Mention { display_name, .. } => view! {
                box(class = "chat-seg") {
                    text(class = "chat-mention") {{format!("@{display_name}")}}
                }
            },
            ChatSegment::Link { host } => view! {
                box(class = "chat-seg") {
                    text(class = "chat-link") {{host}}
                }
            },
            ChatSegment::Emote { image, code, zero_width, effects, .. } => view! {
                box(class = "chat-seg") {
                    image(
                        class = "chat-emote",
                        class:zw = move || zero_width,
                        class:fx-rainbow = move || effects & FFZ_EFFECT_RAINBOW != 0,
                        class:fx-rotate = move || effects & FFZ_EFFECT_ROTATE != 0,
                        class:fx-jam = move || effects & FFZ_EFFECT_JAM != 0,
                        class:fx-bounce = move || effects & FFZ_EFFECT_BOUNCE != 0,
                        class:hidden = move || !images.with(|map| map.contains_key(&image)),
                        style:transform = move || emote_effects_transform(effects),
                        style:filter = move || emote_effects_filter(effects),
                        src = move || images.with(|map| map.get(&image).cloned())
                    )
                    text(
                        class = "chat-emote-fallback",
                        class:hidden = move || images.with(|map| map.contains_key(&image))
                    ) {{code}}
                }
            },
        } }
    }
}

fn begin_listening(
    wall: &Wall,
    channels: RwSignal<Rc<Vec<RwSignal<ChannelView, LocalStorage>>>, LocalStorage>,
    id: u64,
    timers: Option<Timers>,
) {
    let Some(group) = wall
        .groups
        .get_untracked()
        .into_iter()
        .find(|group| group.id == id)
    else {
        return;
    };
    if group.members.len() < 2
        || group.syncing
        || wall
            .groups
            .get_untracked()
            .iter()
            .any(|group| group.syncing)
    {
        return;
    }
    let members = group.members;
    let seq = wall.listen_seq.get() + 1;
    wall.listen_seq.set(seq);
    let list = channels.get_untracked();
    let mut missing = Vec::new();
    {
        let taps = wall.taps.borrow();
        for member in &members {
            let Some(tap) = taps.get(member) else {
                missing.push(display_name_for(&list, *member));
                continue;
            };
            let target = (f64::from(tap.capture_rate()) * align::CAPTURE_SECS).ceil() as usize;
            tap.begin_capture(seq, target);
        }
    }
    if !missing.is_empty() {
        wall.groups.update(|groups| {
            if let Some(group) = groups.iter_mut().find(|group| group.id == id) {
                group.syncing = false;
                group.synced = false;
                group.shifts_ms.clear();
            }
        });
        wall.last_action.set(format!(
            "Could not sync: {} not playing on the wall.",
            missing.join(", ")
        ));
        return;
    }
    wall.groups.update(|groups| {
        if let Some(group) = groups.iter_mut().find(|group| group.id == id) {
            group.syncing = true;
        }
    });
    wall.last_action
        .set("Listening. Comparing audio.".to_owned());
    tracing::debug!(target: "media", group = id, streams = members.len(), "sync group listening");
    let finish = {
        let wall = wall.clone();
        move || {
            if wall.listen_seq.get() != seq {
                {
                    let taps = wall.taps.borrow();
                    for member in &members {
                        if let Some(tap) = taps.get(member) {
                            let _ = tap.take_capture(seq);
                        }
                    }
                }
                wall.groups.update(|groups| {
                    if let Some(group) = groups.iter_mut().find(|group| group.id == id) {
                        group.syncing = false;
                    }
                });
                return;
            }
            let list = channels.get_untracked();
            let mut captures: Vec<(u64, Vec<f32>, u32)> = Vec::new();
            let mut failures = Vec::new();
            {
                let taps = wall.taps.borrow();
                for member in &members {
                    let name = display_name_for(&list, *member);
                    let Some(tap) = taps.get(member) else {
                        failures.push(format!("{name} is not playing"));
                        continue;
                    };
                    let rate = tap.capture_rate();
                    let audio = tap.take_capture(seq).unwrap_or_default();
                    let needed = (f64::from(rate) * align::CAPTURE_SECS * 0.7) as usize;
                    if audio.len() < needed {
                        failures.push(format!("{name} had no audio"));
                        continue;
                    }
                    captures.push((*member, audio, rate));
                }
            }
            let mut delays: Vec<(u64, u64)> = Vec::new();
            if failures.is_empty() && captures.len() >= 2 {
                let reference_name = display_name_for(&list, captures[0].0);
                let reference = &captures[0].1;
                let rate = captures[0].2;
                let mut lags: Vec<(u64, i64)> = vec![(captures[0].0, 0)];
                for (member, samples, _) in captures.iter().skip(1) {
                    let name = display_name_for(&list, *member);
                    let Some((lag, _peak)) = align::find_lag(reference, samples, rate) else {
                        failures.push(format!(
                            "no shared audio between {reference_name} and {name}"
                        ));
                        continue;
                    };
                    let lag_ms = lag.saturating_mul(1000) / i64::from(rate);
                    lags.push((*member, lag_ms));
                }
                if failures.is_empty() {
                    let latest = lags.iter().map(|(_, lag)| *lag).max().unwrap_or(0);
                    for (member, lag) in &lags {
                        let delay_ms = u64::try_from((latest - lag).max(0)).unwrap_or(0);
                        delays.push((*member, delay_ms));
                    }
                }
            } else if failures.is_empty() {
                failures.push("need at least two streams with audio".to_owned());
            }
            let mut sentence = String::new();
            let mut applied = false;
            wall.groups.update(|groups| {
                if let Some(group) = groups.iter_mut().find(|group| group.id == id) {
                    applied = true;
                    group.syncing = false;
                    if failures.is_empty() {
                        group.synced = true;
                        group.shifts_ms.clone_from(&delays);
                        let base = std::time::Instant::now();
                        let mut parts = Vec::new();
                        let taps = wall.taps.borrow();
                        for (member, delay_ms) in &delays {
                            if let Some(tap) = taps.get(member) {
                                if *delay_ms == 0 {
                                    tap.clear_delay();
                                } else {
                                    tap.delay_until(base + Duration::from_millis(*delay_ms));
                                }
                            }
                            tracing::debug!(
                                target: "media",
                                group = id,
                                member,
                                delay_ms,
                                "group sync delay"
                            );
                            if *delay_ms > 0 {
                                let name = display_name_for(&list, *member);
                                parts.push(format!(
                                    "{name} delayed by {:.2} s.",
                                    *delay_ms as f64 / 1000.0
                                ));
                            }
                        }
                        drop(taps);
                        sentence = if parts.is_empty() {
                            "Group synced: already aligned.".to_owned()
                        } else {
                            format!("Group synced. {}", parts.join(" "))
                        };
                    } else {
                        group.synced = false;
                        group.shifts_ms.clear();
                        sentence = format!("Could not sync: {}.", failures.join("; "));
                    }
                }
            });
            if applied {
                tracing::debug!(target: "media", group = id, result = %sentence, "sync group result");
                wall.last_action.set(sentence);
            }
        }
    };
    if let Some(timers) = timers {
        let handle =
            timers.set_timeout(Duration::from_secs_f64(align::CAPTURE_SECS + 0.25), finish);
        std::mem::forget(handle);
    } else {
        finish();
    }
}

/// What the wall shows, in order: the anchor, then selected live streams.
/// One line about a live stream for the player bar: title, game, viewers.
fn stream_line(channel: &ChannelView) -> String {
    let filled = |text: &Option<String>| text.clone().filter(|text| !text.is_empty());
    let viewers = channel.viewers.map(|count| {
        let plural = if count == 1 { "" } else { "s" };
        format!("{} viewer{plural}", format_count(count))
    });
    [filled(&channel.title), filled(&channel.game), viewers]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

fn compute_wall_members(
    channels: &[RwSignal<ChannelView, LocalStorage>],
    anchor: Option<u64>,
    selected: &[u64],
) -> Vec<u64> {
    let live: Vec<u64> = channels
        .iter()
        .filter_map(|row| row.with(|channel| channel.live.then_some(channel.id)))
        .collect();
    let anchor = anchor
        .filter(|id| live.contains(id))
        .or_else(|| live.first().copied());
    let mut out = Vec::new();
    if let Some(anchor) = anchor {
        out.push(anchor);
    }
    for id in selected {
        if out.len() >= WALL_CAP {
            break;
        }
        if Some(*id) != anchor && live.contains(id) && !out.contains(id) {
            out.push(*id);
        }
    }
    out
}

fn is_muted(wall: &Wall, _members: &[u64], id: u64) -> bool {
    wall.muted
        .get_untracked()
        .get(&id)
        .copied()
        .unwrap_or(false)
}

/// The wall members whose audio should be audible right now: unmuted, and
/// either nobody is soloed or this member is soloed (DAW mixer routing).
fn audible_ids(wall: &Wall, members: &[u64]) -> Vec<u64> {
    let muted = wall.muted.get_untracked();
    let solo = wall.solo.get_untracked();
    let any_solo = members
        .iter()
        .any(|member| solo.get(member).copied().unwrap_or(false));
    members
        .iter()
        .copied()
        .filter(|member| {
            !muted.get(member).copied().unwrap_or(false)
                && (!any_solo || solo.get(member).copied().unwrap_or(false))
        })
        .collect()
}

const fn grid_dims(count: usize) -> (usize, usize) {
    match count {
        0 | 1 => (1, 1),
        2 => (2, 1),
        3 | 4 => (2, 2),
        5 | 6 => (2, 3),
        _ => (3, 3),
    }
}

fn display_name_for(channels: &[RwSignal<ChannelView, LocalStorage>], id: u64) -> String {
    channels
        .iter()
        .find(|row| row.with_untracked(|channel| channel.id == id))
        .map_or_else(
            || format!("#{id}"),
            |row| row.with_untracked(channel_display_name),
        )
}

fn channel_display_name(channel: &ChannelView) -> String {
    if channel.display_name.is_empty() {
        channel.login.clone()
    } else {
        channel.display_name.clone()
    }
}

const fn fallback_hue(id: u64) -> f32 {
    ((id.wrapping_mul(137)) % 360) as f32
}

/// The streamer's actual chat color as CSS: the exact RGB Twitch
/// reports for channels that picked one, or the stored generated color
/// (its own lightness/chroma) for channels that never did. Row bars and
/// the recording indicator wear this color; flattening it to a shared
/// lightness/chroma made every channel the same palette swatch.
fn chat_css_color(color: ChatColor) -> String {
    match color {
        ChatColor::Twitch(rgb) => format!(
            "rgb({},{},{})",
            (rgb >> 16) & 0xff,
            (rgb >> 8) & 0xff,
            rgb & 0xff
        ),
        ChatColor::Generated {
            lightness_milli,
            chroma_milli,
            hue,
        } => format!(
            "oklch({:.3} {:.3} {})",
            f32::from(lightness_milli) / 1000.0,
            f32::from(chroma_milli) / 1000.0,
            hue
        ),
    }
}

fn chat_hue(color: ChatColor) -> f32 {
    match color {
        ChatColor::Generated { hue, .. } => f32::from(hue),
        ChatColor::Twitch(rgb) => rgb_hue(rgb),
    }
}

#[allow(clippy::cast_precision_loss)]
fn rgb_hue(rgb: u32) -> f32 {
    let r = ((rgb >> 16) & 0xff) as f32 / 255.0;
    let g = ((rgb >> 8) & 0xff) as f32 / 255.0;
    let b = (rgb & 0xff) as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    if delta <= 0.001 {
        return (rgb % 360) as f32;
    }
    let hue = if (max - r).abs() < f32::EPSILON {
        60.0 * (((g - b) / delta) % 6.0)
    } else if (max - g).abs() < f32::EPSILON {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    if hue < 0.0 { hue + 360.0 } else { hue }
}

/// Comma-grouped points balance: `12,340`.
fn format_balance(amount: u64) -> String {
    let digits = amount.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

const fn is_recorded(pipeline: &PipelineView) -> bool {
    pipeline.recording || pipeline.disk.is_some()
}

/// Whether a pipeline is writing right now, unlike [`is_recorded`], which
/// also counts a finished recording that is still listed.
fn is_recording(pipeline: &PipelineView) -> bool {
    pipeline.recording || pipeline.disk.as_ref().is_some_and(|disk| disk.active)
}

/// The login, when it says something the display name does not.
fn login_note(channel: &ChannelView) -> Option<String> {
    (!channel.display_name.is_empty()
        && channel.display_name.to_lowercase() != channel.login.to_lowercase())
    .then(|| channel.login.clone())
}

/// The one line under an offline channel's name: its last title and game.
fn offline_line(channel: &ChannelView) -> String {
    let parts: Vec<&str> = [channel.title.as_deref(), channel.game.as_deref()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    if parts.is_empty() {
        "No title".to_owned()
    } else {
        parts.join(" · ")
    }
}

/// The login of a channel, for display: pipelines are keyed by channel id.
fn login_for(
    channels: RwSignal<Rc<Vec<RwSignal<ChannelView, LocalStorage>>>, LocalStorage>,
    channel: u64,
) -> String {
    channels
        .get()
        .iter()
        .find(|row| row.get().id == channel)
        .map_or_else(String::default, |row| row.get().login)
}

fn recordings(
    pipelines: &[RwSignal<PipelineView, LocalStorage>],
) -> Vec<RwSignal<PipelineView, LocalStorage>> {
    pipelines
        .iter()
        .filter(|pipeline| pipeline.with_untracked(is_recorded))
        .copied()
        .collect()
}

/// The first failure that belongs to a pipeline: the disk recorder's, the
/// stream's, or a scheduler that gave up.
fn pipeline_error(pipeline: &PipelineView) -> Option<String> {
    pipeline
        .disk
        .as_ref()
        .and_then(|disk| disk.last_error.clone())
        .or_else(|| pipeline.last_error.clone())
        .or_else(|| (pipeline.state == PipelineState::Failed).then(|| "pipeline failed".to_owned()))
}

/// Every failure the row knows about: the channel's own refresh and whatever
/// its pipelines say.
fn channel_error(
    channel: &ChannelView,
    pipelines: &[RwSignal<PipelineView, LocalStorage>],
) -> Option<String> {
    if let Some(error) = &channel.error {
        return Some(error.clone());
    }
    pipelines.iter().find_map(|pipeline| {
        pipeline.with(|pipeline| {
            if pipeline.key.channel == channel.id {
                pipeline_error(pipeline)
            } else {
                None
            }
        })
    })
}

const fn conn_label(conn: ConnHealth) -> &'static str {
    match conn {
        ConnHealth::Connected => "connected",
        ConnHealth::Connecting => "connecting…",
        ConnHealth::NoChannels => "no channels",
    }
}

/// Enter in a one-line field does what the field's button does.
fn on_enter(ev: &EventCx<'_, events::KeyDown>, run: impl Fn()) {
    if matches!(ev.key, Key::Named(NamedKey::Enter)) && !ev.modifiers.shift() {
        run();
        ev.prevent_default();
    }
}

/// Whether a channel belongs in the list under the filter box.
fn matches_filter(channel: &ChannelView, needle: &str) -> bool {
    needle.is_empty()
        || channel.login.to_lowercase().contains(needle)
        || channel.display_name.to_lowercase().contains(needle)
}

fn initials(display_name: &str) -> String {
    let mut initials = display_name
        .split_whitespace()
        .filter_map(|part| part.chars().next())
        .take(2)
        .collect::<String>();
    if initials.is_empty() {
        initials = display_name.chars().take(2).collect();
    }
    initials.to_uppercase()
}

const ICON_MINIMIZE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><path d="M0 5.5H10" stroke="currentColor" stroke-width="1" fill="none"/></svg>"#;
const ICON_MAXIMIZE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect x="0.5" y="0.5" width="9" height="9" rx="0.75" stroke="currentColor" stroke-width="1" fill="none"/></svg>"#;
const ICON_RESTORE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect x="2.7" y="0.7" width="6.6" height="6.6" stroke="currentColor" stroke-width="1" fill="none"/><rect x="0.7" y="2.7" width="6.6" height="6.6" stroke="currentColor" stroke-width="1" fill="#090e14"/></svg>"##;
const ICON_CLOSE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><path d="M1 1L9 9M9 1L1 9" stroke="currentColor" stroke-width="1.1" stroke-linecap="round" fill="none"/></svg>"#;
const ICON_PIN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M9.5 2.5h5V9l4.5 6H5L9.5 9zM11 15h2v6.5h-2z" stroke="currentColor" stroke-width="1.5" fill="none"/></svg>"#;
const ICON_PIN_FILLED: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M9.5 2.5h5V9l4.5 6H5L9.5 9zM11 15h2v6.5h-2z" stroke="currentColor" stroke-width="1.5" fill="currentColor"/></svg>"#;
const ICON_PLAY: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12"><path d="M2 1.5L10.5 6L2 10.5Z" fill="currentColor"/></svg>"#;
const ICON_SPEAKER: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M4 9v6h4l5 4V5L8 9H4z" fill="currentColor"/><path d="M16 8.5a5 5 0 0 1 0 7M18.5 6a8.5 8.5 0 0 1 0 12" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" fill="none"/></svg>"#;
const ICON_SPEAKER_MUTED: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M4 9v6h4l5 4V5L8 9H4z" fill="currentColor"/><path d="M4 4l16 16" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" fill="none"/></svg>"#;
const ICON_FS_EXPAND: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M6 1H1v5M10 1h5v5M15 10v5h-5M6 15H1v-5" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" fill="none"/></svg>"#;
const ICON_FS_COMPRESS: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M1 6h5V1M15 6h-5V1M10 15v-5h5M6 15v-5H1" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" fill="none"/></svg>"#;
const ICON_CHAT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M21 11.5a8.38 8.38 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.38 8.38 0 0 1-3.8-.9L3 21l1.9-5.7a8.38 8.38 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.38 8.38 0 0 1 3.8-.9h.5a8.48 8.48 0 0 1 8 8z" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" fill="none"/></svg>"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn named(login: &str, display_name: &str) -> ChannelView {
        ChannelView {
            id: 1,
            login: login.to_owned(),
            display_name: display_name.to_owned(),
            chat_color: ChatColor::Twitch(0),
            avatar: None,
            live: false,
            title: None,
            game: None,
            game_id: None,
            viewers: None,
            collaboration_viewers: None,
            stream_start_ms: None,
            last_live_ms: None,
            stream_id: None,
            error: None,
            record: false,
            points: None,
        }
    }

    #[test]
    fn a_login_shows_only_when_it_differs_from_the_name() {
        assert_eq!(login_note(&named("nosiiree", "Nosiiree")), None);
        assert_eq!(login_note(&named("nosiiree", "")), None);
        assert_eq!(
            login_note(&named("hanako", "花子")).as_deref(),
            Some("hanako")
        );
    }

    #[test]
    fn a_stream_line_skips_what_is_missing() {
        let mut channel = named("a", "A");
        assert_eq!(stream_line(&channel), "");
        channel.viewers = Some(1);
        channel.title = Some(String::new());
        assert_eq!(stream_line(&channel), "1 viewer");
        channel.title = Some("chill".to_owned());
        channel.game = Some("Art".to_owned());
        channel.viewers = Some(12);
        assert_eq!(stream_line(&channel), "chill · Art · 12 viewers");
    }

    #[test]
    fn an_offline_line_skips_what_is_missing() {
        let mut channel = named("a", "A");
        assert_eq!(offline_line(&channel), "No title");
        channel.game = Some("Art".to_owned());
        assert_eq!(offline_line(&channel), "Art");
        channel.title = Some(" chill ".to_owned());
        assert_eq!(offline_line(&channel), "chill · Art");
    }

    #[test]
    fn zero_width_emotes_group_onto_their_base() {
        let emote = |image: u128, zero_width: bool| ChatSegment::Emote {
            image,
            code: format!("e{image}"),
            animated: false,
            zero_width,
            effects: 0,
        };
        // Base + overlay stack into one group; a zero-width with no base
        // stays a lone segment (rendered wide); text breaks a stack.
        let groups = group_segments(&[
            ChatSegment::Text("hi ".to_owned()),
            emote(1, false),
            emote(2, true),
            emote(3, true),
            ChatSegment::Text(" ".to_owned()),
            emote(4, true),
            ChatSegment::Text(" tail".to_owned()),
        ]);
        assert_eq!(groups.len(), 5);
        assert!(matches!(
            &groups[0],
            SegmentGroup::Single(ChatSegment::Text(_))
        ));
        match &groups[1] {
            SegmentGroup::Stack(stack) => {
                assert_eq!(stack.len(), 3);
                assert!(matches!(
                    &stack[0],
                    ChatSegment::Emote {
                        image: 1,
                        zero_width: false,
                        ..
                    }
                ));
                assert!(matches!(
                    &stack[2],
                    ChatSegment::Emote {
                        image: 3,
                        zero_width: true,
                        ..
                    }
                ));
            }
            SegmentGroup::Single(_) => panic!("expected a stack"),
        }
        assert!(matches!(
            &groups[2],
            SegmentGroup::Single(ChatSegment::Text(_))
        ));
        assert!(matches!(
            &groups[3],
            SegmentGroup::Single(ChatSegment::Emote {
                image: 4,
                zero_width: true,
                ..
            })
        ));
        assert!(matches!(
            &groups[4],
            SegmentGroup::Single(ChatSegment::Text(_))
        ));
    }

    #[test]
    fn ffz_effects_combine_into_transform_and_filter() {
        assert_eq!(
            emote_effects_transform(FFZ_EFFECT_FLIP_X),
            Some("scale(-1, 1)".to_owned())
        );
        assert_eq!(
            emote_effects_transform(FFZ_EFFECT_FLIP_X | FFZ_EFFECT_GROW_X),
            Some("scale(-2, 1)".to_owned())
        );
        assert_eq!(emote_effects_transform(0), None);
        assert!(
            emote_effects_filter(FFZ_EFFECT_CURSED)
                .expect("cursed filter")
                .contains("grayscale(1)")
        );
        assert!(emote_effects_filter(FFZ_EFFECT_FLIP_X).is_none());
    }
}
