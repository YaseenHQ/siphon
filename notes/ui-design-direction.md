# UI design direction

Status: the `16-manage-b2` design is ported to the ZGUI window
(`crates/ui/src/app.rs`, `crates/ui/src/css.rs`). Manage is the notifier desk;
Watch is the viewing stage. The video decoder/player, Twitch chat and channel
points are not wired yet, so Watch is a shell over live channels with honest
empty states for those three. The follow-ups requested after the port
(TV device-flow login/logout, Preferred quality, 1280x720 default size, real
points/streaks) are specified in `notes/ui-settings-login-points.md`.

The colors and shapes follow the dark theme of Cloudflare's Kumo design system
(`@cloudflare/kumo`, MIT): only its values are copied, there is no dependency.
The target is a dense desktop tool: content sits on the
page and hairlines separate it, with no cards; one blue for the main action,
color where it carries meaning, and functional first. No em dashes in UI copy;
plain tool labels, no explanatory narration.

## System approach

- Keep ZGUI's token system (`ThemeProvider`, `Theme::with_css`). `THEME_CSS`
  themes zgui-ui controls (inputs, selects, switches, tooltips, context menus,
  toasts); `SHEET` styles the hand-written classes. Every color in both is
  OKLCH. No hex literals.
- The palette is Kumo's dark neutral ramp:
  - body / top bar / video surround: canvas `oklch(0.1 0 0)`;
  - panels / chat dock: base `oklch(0.17 0 0)`; segmented tracks: recessed
    `oklch(0.15 0 0)`; inputs and buttons: control `oklch(0.21 0.006 285.9)`;
  - hover, active tab and hairlines: tint `oklch(0.269 0 0)`; borders: line
    `oklch(0.32 0 0)`;
  - text: `oklch(0.97 0 0)`, `oklch(0.87 0 0)`, subtle `oklch(0.708 0 0)`.
- Semantic hues stay distinct: brand blue for the main action (Watch, Sync,
  settings switches), live red, recording violet, error amber, synced green,
  channel hues for avatars and swatches. Channel display names stay neutral.
- No panel has a border or fill of its own. Controls have an 8px radius, small
  ones 6px, badges are pills. Switches are Kumo's: a 36×18 track (32×16 in
  rows), 5px corners, a one pixel ring, and a thumb that fills half the track;
  blue when on, grey when off. The rail uses underline tabs.
- Chrome is drawn client-side (`Decorations::None`): the top bar is the drag
  handle with eight resize grips, custom minimize/maximize/close buttons, and
  the close button replicates the Windows tray-hide veto rather than calling
  `window.close()` there. ZGUI does not expose Snap Layouts.

- Motion marks a change, never a steady state: the daemon dot pulses while
  connecting and is still once connected. Moving parts use a strong ease-out
  (`cubic-bezier(0.23, 1, 0.32, 1)`) under 200ms. Buttons answer a press with a
  darker shade. Ticking numbers use tabular figures.

## Typography

- **Archivo** variable (`UIFont`) for UI text: axes `wght` 100–900 and `wdth`
  62–125, set through `font-variation-settings` because `font-weight` alone
  does not drive the axes. Root is `wght` 400, `wdth` 92; dense metadata uses
  `wdth` 85. Primary Emoji faces are prepended to the fallback stack at runtime
  (see `emoji_family`).
- **Chillax** variable (`BrandFont`, ITF Free Font License 2.0) for the brand
  wordmark only. Tabs and channel names use Archivo.
  `crates/ui/build.rs` downloads it into `OUT_DIR`; `SIPHON_CHILLAX_TTF`
  overrides; it is never committed.

## Top bar

- 44px, paper background, one hairline bottom border. Left: logo (embedded
  `icons/icon.png` through `ImageBytes`), "Siphon" wordmark, divider, daemon
  status (green dot when connected, pulsing amber while connecting, pipeline
  and recording counts — hidden below 900px). Center: Manage / Watch segmented
  control in a recessed track with the active segment raised. Right: account
  login/avatar from `config.account` (dim grey avatar when signed out), then
  46px minimize / maximize-restore / close caption buttons. The logo/window
  icon source stays in `crates/ui/icons/`.
- Below the bar: the dismissible error strip (`Update::Error`) and update
  banner (`UpdateView`) when present; both run in either mode.

## Manage

- Two bounded columns inside a 1440px max-width wrap: channels panel grows,
  right rail is fixed 360px behind one hairline; both scroll internally, never the page. At
  ≤1020px channel rows wrap (name block first, switches/actions second line).
- Channels panel: one toolbar line (`N live · M total`, filter input —
  login/display-name match only, Escape clears; add-login field capped at 25
  chars and Enter submits; `Add channel`), a column header that names the
  switches once, then the keyed channel list.
- One channel row says each thing once:
  - 32px avatar (cached Twitch picture, else initials on a muted hue circle);
  - name, `@login` only when it differs from the name by more than case, then
    the badges that apply: `Live`, `Recording` (a pipeline is writing now),
    `Error`;
  - live rows add the stream title and game · viewers · streak ·
    `Collab X` · uptime. The points balance is not shown here: the daemon keeps
    one value, from whichever channel it read last;
  - offline rows are two lines, the second being last title · game; error text
    in amber replaces it when the row has an error;
  - `Live alert`, `Title alert`, `Record` switches (per-channel prefs in
    `ui.json`; `Record` is `Request::SetRecord`). Narrow windows drop the
    column header and caption each switch instead;
  - live rows show `▶ Watch` (promotes the stream to the Watch anchor and
    switches mode); offline rows show when the channel was last live; `×`
    removes with an 8s Undo toast (a real re-add; pref switches are kept);
  - pin control on hover/focus (amber and always visible when pinned) plus a
    right-click ContextMenu accelerator for Pin/Remove.
- Right rail pills: **Recordings**, **Notifications**, **Settings**.
  - Recordings: live `PipelineView` rows (channel avatar/edge, title, variant
    or quality, position, bytes, segments, a bar that is full while writing (the end is not known), `16:9` plus `9:16`
    when `config.record_dual_format` is on, status Recording now / Complete /
    Failed, Stop), empty row, and the pinned ad hoc form at the bottom:
    `Record once` login, free-text quality (Twitch variant id, optional; left
    empty for the default), `Portrait also` bound to `SetRecordDualFormat`, and
    Record. The form shows the daemon's config directory requirement error
    through the normal error strip.
  - Notifications: the client's live notices (newest first, sorted with
    relative time; icons for live/title changes) and the daemon log ring as
    `[target] message` monospace lines (error lines amber), with connection,
    pipeline and writing counts in the Logs subhead.
  - Settings: notification-filter chips with add/remove; recording directory
    with inline edit + Save/Disable (`SetRecordDir`, persisted in the daemon's
    `config.json` as `recordDir`); HDR Off/Auto/On and VRR
    (`Display::set`); Title/game changes, Silent notifications (inverse of the
    sound switch), Capture portrait also (`SetRecordDualFormat`); Remote daemon
    pairing (endpoint, daemon key, XXX-XXX code, two-step Pair/Confirm and status
    — the real Riffle pairing flow, no fake local/remote toggle); read-only
    Twitch account row from `config.account`. Preferred quality and Log out are
    pending the protocol/daemon work specified in
    `notes/ui-settings-login-points.md`.

## Watch

- Fullscreen-first stage: video column (flex) plus 320px chat dock (in-flow,
  never an overlay), bottom functional strip, and a 36px fullscreen button at
  the wall's top right. The wall is flex rows (no CSS grid): 1 stream 1×1,
  2 streams 2×1, 3–4 2×2, 5–6 2×3, 7–9 3×3; exact 16:9 tiles sized from the
  wall-wrap border observation, max 9 streams, centered.
- A tile that is not playing is a dark channel-hue surface with a play mark and
  the name. A tile in a sync group has a 14px group-color segment and a
  channel-hue line under it. Clicking a tile promotes it to anchor. The first
  live channel is the fallback anchor.
- Player bar under the wall: name and `title · game · viewers` of the stream
  that is playing (else the first tile), then the status and transport while
  something plays, or one `Watch` button while nothing does.
- Local wall state (`Wall` in `app.rs`): anchor + selected live channels, sync
  groups (multiple independent groups, each with a color, members, synced and
  syncing flags, shift table; `Sync as group` / `Update group` / `Sync` /
  `Unsync` / delete / load group, 900ms `Listening. Comparing audio.` pass,
  then `Group synced. X shifted by N seconds.`), selection for grouping,
  per-stream mute override (non-anchor streams mute by default), last action
  status, active chat pill.
- Functional strip: labelled rows on one grid, each shown only when it applies.
  `On the wall` has one mixer line per stream (name, mute, volume, pan, `×`;
  with two or more streams also a tick box for grouping and `Solo`). `Sync`
  appears from the second stream: groups, status, `Sync as group`/`Update
  group`, `Clear`. `Add to wall` lists live off-wall channels as avatar, name,
  viewers and `+`, disabled at 9 with `Wall full (9)`.
  The guest-login form from the prototype is omitted: the daemon has no
  watch-without-following API.
- Chat dock: header, a numbered pill switcher from the second stream (active
  follows the anchor unless chosen), a points bar once points are known, the
  messages, and the composer.
- Fullscreen uses `window.set_fullscreen(Some(FullscreenMode::Borderless))`
  and observes `window.fullscreen()` to drive the `immersive` class:
  top bar/chat/strip hide; the strip is translated below the bottom edge and
  peeks up when the pointer enters the 24px hover zone; an edge button appears
  on wall hover to reopen the chat dock in flow (shrinking the wall); the
  fullscreen and edge buttons fade after 2.5s without pointer movement.
  Escape closes the chat first, then exits fullscreen; exiting fullscreen
  resets chat/peek/idle state. The hover strip auto-hides with no pin control.

## ZGUI notes for this window

- `vector` elements with `prop:svg` need explicit width/height (for example
  `.icon { width:14px; height:14px }`); unstyled vectors collapse to nothing.
- `row`/`column` are flex; `text` defaults inline, so width/ellipsis rules
  belong on a block/box wrapper (strip label and action status do this).
- `:has()` is out of reach in this revision; keep the hover-strip behaviour in
  signals (`strip_peek`). `background-position` animation is unread, so the
  recording bar is a solid amber fill rather than a moving stripe.
- Do not animate `scale()` on glyphs; status pulses are on drawn boxes, and
  title motion is translation-only. The old hover-scroll title marquee is not
  part of this port.
- The channel row status ball, settings switches, selects, tooltips and
  context menus come from zgui-ui; their overrides are scoped with `.app ...`
  and the toast overrides use the portal's class directly.

## Iteration loop

Visual changes do not need a rebuild. `app::run` reads `SIPHON_SHEET` and
`SIPHON_THEME_CSS` at startup as replacement CSS text, and `SIPHON_FONT_UI` /
`SIPHON_FONT_BRAND` register local font files. A checkpoint is: edit the dev
CSS (extract `SHEET` from `css.rs`), restart the binary, screenshot. Only
view-structure, Rust state or data-model changes need a compile.

## Open

- Real video decode/player in Watch tiles (see `video-decode.md`); real audio
  sync for sync groups; Twitch chat and points/streak data in the chat dock
  (see `points-and-drops.md` and `ui-settings-login-points.md`); a
  guest/watch-without-following API; account TV device-flow login/logout and
  Preferred quality (see `ui-settings-login-points.md`); the 1280x720 default
  window size; any texture/pattern pass is still not started.
