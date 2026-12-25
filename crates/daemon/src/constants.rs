//! Every tunable and architectural constant, in one place.
//!
//! Format-local values (`INDEX_MAGIC`, `INDEX_VERSION`) stay in `disk.rs` because
//! they describe the on-disk format, which mirrors `index.hexpat`.

// The endpoint accessors read their `OnceLock` in a dev build, so they cannot be
// `const fn`; in a release build their body is only the constant.
#![allow(clippy::missing_const_for_fn)]

use std::time::Duration;

pub const PLAYER_VERSION: &str = "1.58.0-rc.2";

pub const TWITCH_GQL_ENDPOINT: &str = "https://gql.twitch.tv/gql";
pub const TWITCH_OAUTH_ENDPOINT: &str = "https://id.twitch.tv/oauth2/validate";
pub const TWITCH_HLS_BASE: &str = "https://usher.ttvnw.net/api/v2/channel/hls";
/// Hermes pubsub. `SIPHON_HERMES_URL` overrides it; `--debug` does not, because
/// the mock's socket is on its own port.
pub const HERMES_URL: &str = "wss://hermes.twitch.tv/v1?clientId=kimne78kx3ncx6brgo4mv6wki5h1ko";
/// Twitch IRC over WebSocket. `SIPHON_CHAT_URL` overrides it in dev, exactly
/// like `SIPHON_HERMES_URL`, so servermock can stand in.
pub const CHAT_URL: &str = "wss://irc-ws.chat.twitch.tv:443";

/// How long a chat socket may take to say `001` after connecting.
pub const CHAT_WELCOME_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a chat socket may stay silent (no frame of any kind) before it
/// is considered dead. Twitch pings regularly, so this only fires on a
/// genuinely wedged connection.
pub const CHAT_IDLE_TIMEOUT: Duration = Duration::from_secs(90);
/// Messages kept per chat room ring.
pub const CHAT_RING_CAP: usize = 200;
/// Ring messages a snapshot carries per room.
pub const CHAT_SNAPSHOT_RECENT: usize = 100;
/// Concurrent rooms Twitch allows one account; past this the extras stay
/// `Failed` and the daemon logs (the wall caps far below it).
pub const CHAT_ROOM_LIMIT: usize = 100;
/// Global send spacing: Twitch allows 20 messages per 30 s, so one send per
/// 1.5 s stays inside it with the whole window to spare.
pub const CHAT_SEND_GLOBAL_SPACING: Duration = Duration::from_millis(1500);
/// Per-channel send spacing on top of the global gate.
pub const CHAT_SEND_CHANNEL_SPACING: Duration = Duration::from_millis(1000);
/// Sends queued behind the gate: past this a new send is refused outright
/// rather than queued without bound.
pub const CHAT_SEND_QUEUE_CAP: usize = 10;

pub const DEFAULT_CLIENT_ID: &str = "kimne78kx3ncx6brgo4mv6wki5h1ko";

/// The Nintendo Switch app's client id: the device-flow login identity
/// whose tokens carry no integrity (Kasada) gate on the claim mutations.
/// (Android TV's `kd1unb4b3q4t58fwlpcbzcbnm76a8fp` is a passport-login
/// client, not an OAuth device client — the device endpoint answers
/// `invalid client` for it.) See `notes/points-and-drops.md` (Auth).
pub const TV_CLIENT_ID: &str = "ue6666qo983tsx6so1t0vnawi233wa";
/// No client secret: this is a public-client device flow. The token
/// endpoint accepts polls/refreshes carrying the miner-style session
/// headers (`Client-ID`, `X-Device-Id`, a browser UA — see `auth.rs`),
/// probed live 2026-12-14 (`authorization_pending`, no secret demanded).
/// An early scopeless curl probe drew a transient `missing client
/// secret` for that one code; it does not reproduce.
/// Scopes the TV enrollment requests: the set a working TV token was
/// issued with (measured), space-delimited for the device endpoint.
pub const TV_SCOPES: &str = "channel_read chat:edit chat:read user_blocks_edit user_blocks_read user_follows_edit user_read";
pub const TWITCH_DEVICE_ENDPOINT: &str = "https://id.twitch.tv/oauth2/device";
pub const TWITCH_TOKEN_ENDPOINT: &str = "https://id.twitch.tv/oauth2/token";

// `--debug <base>` replays the mock edge instead of Twitch. Dev builds only: a
// release binary has no such mode, and the addresses are the flag's, not these.
// Only the names the mock pretends to serve live here.

/// Admin connections the app loop may have queued before the listener drops
/// one. A connection that cannot be served promptly is better refused than
/// queued; the listener logs and drops on overflow.
pub const ACCEPT_QUEUE: usize = 64;

/// The mock's segments were captured from this channel.
#[cfg(debug_assertions)]
pub const DEBUG_CHANNEL_TITLE: &str = "sunnys";
/// The variants the debug channel pretends the mock offers. `test` keeps them
/// for the release-profile test binary.
#[cfg(any(test, debug_assertions))]
pub const DEBUG_VARIANT_ID: &str = "1080p";
#[cfg(any(test, debug_assertions))]
pub const DEBUG_PORTRAIT_VARIANT_ID: &str = "1080p-portrait";

/// Downloader tasks pulling from the fetch queue: one per segment in flight.
pub const DOWNLOAD_TASKS: usize = 8;

/// A consumer whose queue holds this many segments is more than ~40 s behind the
/// live edge and gets dropped. The viewer's lane registers as lossy and drops
/// the individual message instead, so this only bites a strict consumer.
pub const MAX_CONSUMER_LAG: usize = 20;

/// Bytes per slot: `188 * 1024`.
///
/// 188 is the mpegts packet size, so a slot boundary never splits a packet; 1024
/// packets also makes it 4 KiB page aligned (`47` pages), so the one-time zeroing
/// maps to whole pages.
pub const SLOT_SIZE: usize = 192_512;

/// Slots per arena (one `u32` free bitmap).
pub const SLOTS_PER_ARENA: usize = 32;

pub const ARENA_ALIGN: usize = 4096;

pub const ARENA_BYTES: usize = SLOTS_PER_ARENA * SLOT_SIZE;

/// Slots one spool — one segment — may hold.
///
/// Twitch caps a source at 8 Mbps, so a 10 s DVR segment is ~10.6 MB and these 64
/// slots are 12.3 MB: room for a spike, but small enough that one lagging consumer
/// cannot pin the pool. Arenas themselves are allocated on demand with no cap, so
/// this is the only way a spool write fails.
pub const SEGMENT_SLOTS_MAX: usize = 64;

/// Slots one DVR chunk spool may hold.
///
/// A 12 Mbps source makes a 10 s DVR chunk ~15 MB, which does not fit the live
/// cap. The disk output gives these spools their own arena, so this cap only
/// bounds one chunk and never competes with live segments.
pub const DVR_SLOTS_MAX: usize = 96;

/// Attempts per segment before giving up.
pub const DOWNLOAD_RETRIES: u32 = 4;

/// How long a downloader waits for a lagging consumer to release slots.
pub const ARENA_BACKOFF: Duration = Duration::from_millis(50);

/// Consecutive slot-arena waits before the segment is abandoned.
pub const ARENA_RETRIES: u32 = 40;

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
pub const IO_TIMEOUT: Duration = Duration::from_secs(15);

/// Socket read staging size: bigger than the socket queue buys no syscalls, and
/// this lands in the measured 64–128 KiB sweet spot.
pub const READ_BUFFER: usize = 64 * 1024;

/// Plaintext bytes encrypted per TLS record.
pub const TLS_WRITE_CHUNK: usize = 16 * 1024;

/// Scratch for one encoded/encrypted record: plaintext plus record overhead.
pub const TLS_OUT_BUFFER: usize = TLS_WRITE_CHUNK + 2 * 1024;

/// Cap on a response head before the request is considered broken.
pub const MAX_HEAD_BYTES: usize = 64 * 1024;

pub const MAX_REDIRECTS: usize = 3;

/// Response headers parsed per response.
pub const MAX_HEADERS: usize = 64;

/// Longest accepted chunk-size / trailer line.
pub const MAX_CHUNK_LINE: usize = 256;

pub const POOL_MAX_IDLE: usize = 8;
pub const POOL_MAX_IDLE_PER_HOST: usize = 4;
pub const POOL_IDLE_AGE: Duration = Duration::from_secs(30);

/// Cap on a media playlist body.
pub const MAX_MANIFEST: usize = 1024 * 1024;

/// Cap on a VOD/DVR playlist body. These cover the whole broadcast, so a long
/// stream can be several megabytes.
pub const MAX_VOD_MANIFEST: usize = 8 * 1024 * 1024;

/// Cap on a GQL / OAuth JSON body.
pub const MAX_JSON: usize = 256 * 1024;

/// Cap on one downloaded installer.
pub const MAX_UPDATE: usize = 64 * 1024 * 1024;

/// Endpoint overrides, set once at startup from `--debug <base>`. Dev builds
/// only: a release binary has no such flag, so the statics are not there and
/// the accessors below are their Twitch constants.
#[cfg(debug_assertions)]
static GQL_ENDPOINT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
#[cfg(debug_assertions)]
static HLS_BASE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
#[cfg(debug_assertions)]
static PUBLIC_ENDPOINT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
#[cfg(debug_assertions)]
static DEVICE_ENDPOINT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
#[cfg(debug_assertions)]
static TOKEN_ENDPOINT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
#[cfg(debug_assertions)]
static MOCK_BASE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

#[must_use]
pub fn gql_endpoint() -> &'static str {
    #[cfg(debug_assertions)]
    {
        if let Some(endpoint) = GQL_ENDPOINT.get() {
            return endpoint;
        }
    }
    TWITCH_GQL_ENDPOINT
}

#[must_use]
pub fn hls_base() -> &'static str {
    #[cfg(debug_assertions)]
    {
        if let Some(base) = HLS_BASE.get() {
            return base;
        }
    }
    TWITCH_HLS_BASE
}

#[must_use]
pub fn public_endpoint() -> &'static str {
    #[cfg(debug_assertions)]
    {
        if let Some(endpoint) = PUBLIC_ENDPOINT.get() {
            return endpoint;
        }
    }
    TWITCH_OAUTH_ENDPOINT
}

#[must_use]
pub fn device_endpoint() -> &'static str {
    #[cfg(debug_assertions)]
    {
        if let Some(endpoint) = DEVICE_ENDPOINT.get() {
            return endpoint;
        }
    }
    TWITCH_DEVICE_ENDPOINT
}

#[must_use]
pub fn token_endpoint() -> &'static str {
    #[cfg(debug_assertions)]
    {
        if let Some(endpoint) = TOKEN_ENDPOINT.get() {
            return endpoint;
        }
    }
    TWITCH_TOKEN_ENDPOINT
}

/// The base `--debug` named, for the paths that are not one endpoint: the mock's
/// playlists and the archive route the registry recognizes. `None` when this
/// build has no `--debug` or the flag was not given.
#[cfg(debug_assertions)]
#[must_use]
pub fn mock_base() -> Option<&'static str> {
    MOCK_BASE.get().map(String::as_str)
}

/// Points GQL, usher and OAuth at `base`. Called once, from `main`, and
/// compiled into dev builds only. Hermes is not derived from it: the mock's
/// socket is on its own port, so `SIPHON_HERMES_URL` names that.
#[cfg(debug_assertions)]
pub fn use_edge(base: &str) {
    let base = base.trim_end_matches('/');
    let _ = MOCK_BASE.set(base.to_owned());
    let _ = GQL_ENDPOINT.set(format!("{base}/gql"));
    let _ = HLS_BASE.set(format!("{base}/api/v2/channel/hls"));
    let _ = PUBLIC_ENDPOINT.set(format!("{base}/oauth2/validate"));
    let _ = DEVICE_ENDPOINT.set(format!("{base}/oauth2/device"));
    let _ = TOKEN_ENDPOINT.set(format!("{base}/oauth2/token"));
}

/// Segments kept per pipeline for `ListSegments` and the UI ring.
pub const SEGMENT_RING: usize = 64;

/// Event-log lines a snapshot carries.
pub const LOG_CAP: usize = 512;

/// Manifest poll bounds while the playlist is at the live edge.
pub const EDGE_POLL_MIN: Duration = Duration::from_millis(200);
pub const EDGE_POLL_MAX: Duration = Duration::from_secs(5);
pub const EDGE_CATCHUP_POLL: Duration = Duration::from_millis(100);

/// Scheduler restart backoff after a failed poll.
pub const SCHEDULER_BACKOFF_MIN: Duration = Duration::from_millis(200);
pub const SCHEDULER_BACKOFF_MAX: Duration = Duration::from_secs(5);

/// How long a Hermes connection may take to say `welcome`.
pub const HERMES_WELCOME_TIMEOUT: Duration = Duration::from_secs(10);
/// Missed keepalives before the socket is considered dead.
pub const HERMES_KEEPALIVE_MISSES: u64 = 2;
/// Longest reconnect backoff.
pub const HERMES_MAX_RECONNECT_DELAY: Duration = Duration::from_secs(15);
/// How long a connection must stay up before a later failure resets the
/// backoff. Shorter than this and it is treated as a flapping connection.
pub const HERMES_STABLE_UP: Duration = Duration::from_secs(30);

/// How often a failed GQL baseline is retried while Hermes is not healthy.
pub const HERMES_BASELINE_RETRY: Duration = Duration::from_secs(60);
/// Delays before re-asking GQL for a broadcast `stream-up` announced but
/// GQL had not caught up with yet. Bounded: the announcement itself does not
/// wait on these (it already happened, ID-less), they only backfill the
/// broadcast id/title/start into the row — and measure the metadata lag.
pub const HERMES_LIVE_RETRY_DELAYS: &[Duration] = &[
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(20),
    Duration::from_secs(40),
    Duration::from_secs(80),
    Duration::from_secs(120),
];
/// How long after a socket closes its `recoveryUrl` may still resume the
/// session (the official client uses 60s, then falls back to a fresh one).
pub const HERMES_RECOVERY_WINDOW: Duration = Duration::from_secs(60);
/// Envelope ids remembered for cross-socket dedupe during a make-before-break
/// swap (the official client caches 1000).
pub const HERMES_ENVELOPE_CACHE: usize = 1000;
/// Counter flush cadence while a UI is connected.
pub const TELEMETRY_INTERVAL: Duration = Duration::from_secs(1);

/// Update check cadence, request timeout and the release feed.
pub const UPDATE_CHECK_INTERVAL: Duration = Duration::from_hours(6);
pub const UPDATE_TIMEOUT: Duration = Duration::from_secs(15);
pub const RELEASES_URL: &str = "https://api.github.com/repos/ozeniken/siphon/releases/latest";

/// How often the QUIC verifier's trust snapshot is re-read from `peers.json`
/// and `pairing.json`. The verifier itself never touches a file, so this is
/// what bounds how long an operator's edit — or a revocation — takes to apply.
pub const TRUST_REFRESH: Duration = Duration::from_secs(1);
