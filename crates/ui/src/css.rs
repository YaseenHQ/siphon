//! The window styling: the zgui-ui theme tokens and the application sheet.
//!
//! `THEME_CSS` is the token block every zgui-ui control reads; `SHEET` is the
//! hand-written CSS for the classes in `app.rs`. The colors and shapes follow
//! the dark theme of Cloudflare's Kumo design system, with the app's semantic
//! colors (live red, recording violet, error amber) on top.

use zgui::prelude::*;

/// The token block the zgui-ui controls read. It is laid over the dark preset
/// rather than written as a second style sheet so the provider owns the cascade
/// and every control is themed by one palette.
pub const THEME_CSS: &str = r"
    --zui-color-background: oklch(0.1 0 0);
    --zui-color-foreground: oklch(0.97 0 0);
    --zui-color-card: oklch(0.17 0 0);
    --zui-color-card-foreground: oklch(0.97 0 0);
    --zui-color-popover: oklch(0.17 0 0);
    --zui-color-popover-foreground: oklch(0.97 0 0);
    --zui-color-primary: oklch(0.5195 0.2092 260);
    --zui-color-primary-foreground: oklch(1 0 0);
    --zui-color-secondary: oklch(0.269 0 0);
    --zui-color-secondary-foreground: oklch(0.97 0 0);
    --zui-color-muted: oklch(0.21 0.006 285.9);
    --zui-color-muted-foreground: oklch(0.556 0 0);
    --zui-color-accent: oklch(0.269 0 0);
    --zui-color-accent-foreground: oklch(0.97 0 0);
    --zui-color-destructive: oklch(0.577 0.245 27.3);
    --zui-color-destructive-foreground: oklch(1 0 0);
    --zui-color-border: oklch(0.32 0 0);
    --zui-color-input: oklch(0.32 0 0);
    --zui-color-ring: oklch(0.5195 0.2092 260);
    --zui-color-tooltip: oklch(0.17 0 0);
    --zui-color-tooltip-foreground: oklch(0.97 0 0);
    --zui-color-tooltip-border: oklch(0.32 0 0);
    --zui-color-control-switch-off: oklch(0.32 0 0);
    --zui-color-control-switch-thumb: oklch(0.97 0 0);
    --zui-color-control-switch-thumb-on: oklch(1 0 0);
    --zui-radius-base: 8px;
    /* The switch/checkbox components declare their own transition-property and
       read this token; Terminal sets it to 0ms. Overriding the token is what
       actually makes the stock transitions run. */
    --zui-motion-duration-normal: 150ms;
    --zui-motion-ease-standard: ease;
    /* A slim bar in a permanently reserved right strip: the engine cannot do
       `scrollbar-gutter`, so the views that scroll reserve their own gutter. */
    --zui-scrollbar-width: 8px;
";

pub const SHEET: &str = css!(
    r####"
:root {
    /* Kumo's dark neutral ramp, in OKLCH. Semantic colors and per-channel
       colors are the only other hues. */
    --ink: oklch(0.97 0 0);
    --ink-2: oklch(0.87 0 0);
    --ink-3: oklch(0.708 0 0);
    --ink-4: oklch(0.556 0 0);
    --paper: oklch(0.1 0 0);
    --panel: oklch(0.17 0 0);
    --raised: oklch(0.269 0 0);
    --dark-3: oklch(0.21 0.006 285.9);
    --line: oklch(0.32 0 0);
    --line-2: oklch(0.269 0 0);
    --recessed: oklch(0.15 0 0);
    --violet: oklch(0.496 0.265 301.9);
    --on-color: oklch(1 0 0);
    --red: oklch(0.577 0.245 27.3);
    --amber: oklch(0.626 0.125 70.4);
    --green: oklch(0.513 0.117 156.4);
    --blue: oklch(0.5195 0.2092 260);
    --error-fg: oklch(0.838 0.090 29.2);
    --ok-fg: oklch(0.716 0.158 153.0);
    --warn-fg: oklch(0.796 0.134 81.4);
    --member-1: oklch(0.714 0.143 254.6);
    --member-2: oklch(0.773 0.153 163.2);
    --member-3: oklch(0.837 0.164 84.4);
    --member-4: oklch(0.725 0.175 349.8);
    --member-5: oklch(0.709 0.159 293.5);
    font-family: UIFont, Archivo, sans-serif;
    font-variation-settings: "wght" 400, "wdth" 92;
    background-color: var(--paper);
    color: var(--ink);
}

.app {
    position: relative;
    width: 100%;
    height: 100%;
    display: flex;
    flex-direction: column;
    min-height: 0;
    overflow: hidden;
    background-color: var(--paper);
    color: var(--ink);
}

/* ============ Top bar (client-side decorations) ============ */
.topbar {
    flex: none;
    height: 44px;
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 0 0 0 14px;
    background-color: var(--paper);
    border-bottom: 1px solid var(--line);
    color: var(--ink);
    position: relative;
    z-index: 30;
}
.topbar-left {
    flex: 1 1 0;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 12px;
    overflow: hidden;
}
.topbar-right {
    flex: 1 1 0;
    min-width: 0;
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 12px;
}
.brand {
    display: flex;
    align-items: center;
    gap: 9px;
    flex: none;
    min-width: 0;
}
.logo-img {
    height: 28px;
    width: 28px;
    display: block;
    flex: none;
    border-radius: 8px;
    object-fit: cover;
}
.brand-name {
    font-family: BrandFont, Chillax, sans-serif;
    font-variation-settings: "wght" 700;
    font-weight: 700;
    letter-spacing: 0.01em;
    font-size: 15px;
    color: var(--ink);
}
.brand-divider {
    width: 1px;
    height: 20px;
    background-color: var(--line);
    flex: none;
}
.topbar-status {
    min-width: 0;
    flex: none;
    display: flex;
    align-items: center;
    justify-content: flex-start;
    gap: 7px;
    font-size: 12px;
    color: var(--ink-2);
    white-space: nowrap;
}
.topbar-status__strong {
    color: var(--ink);
    font-variation-settings: "wght" 700, "wdth" 92;
    font-weight: 700;
}
.status-dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background-color: var(--amber);
    flex: none;
    opacity: 0.9;
    animation: livePulse 1.8s ease-in-out infinite;
}
.status-dot.connected {
    background-color: oklch(0.689 0.187 148.9);
    box-shadow: 0 0 0 3px oklch(0.689 0.187 148.9 / 0.16);
    animation: none;
}
.status-sep {
    width: 1px;
    height: 13px;
    background-color: var(--line);
    flex: none;
}
.seg {
    flex: none;
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 3px;
    background-color: var(--recessed);
    border: 1px solid var(--line-2);
    border-radius: 8px;
}
.seg-btn {
    border: 1px solid transparent;
    background-color: transparent;
    color: var(--ink-3);
    padding: 5px 20px;
    border-radius: 6px;
    font-family: UIFont, Archivo, sans-serif;
    font-variation-settings: "wght" 550, "wdth" 96;
    font-weight: 600;
    font-size: 13.5px;
    letter-spacing: 0.01em;
    display: flex;
    align-items: center;
    justify-content: center;
    white-space: nowrap;
}
.seg-btn:hover {
    color: var(--ink);
}
.seg-btn.on {
    background-color: var(--raised);
    border-color: var(--line);
    color: var(--ink);
}
.account-group {
    display: flex;
    align-items: center;
    gap: 8px;
    flex: none;
}
.account-name {
    font-size: 13px;
    font-weight: 600;
    color: var(--ink);
    white-space: nowrap;
}
.account-avatar {
    width: 28px;
    height: 28px;
    border-radius: 50%;
    background-color: oklch(0.569 0.180 291.8);
    color: var(--ink);
    flex: none;
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 14px;
    font-weight: 800;
    line-height: 1;
}
.account-avatar.signed-out {
    background-color: oklch(0.439 0 0);
}
.caption-btns {
    display: flex;
    align-items: stretch;
    flex: none;
    height: 44px;
    margin-left: 2px;
}
.caption-btn {
    width: 46px;
    height: 44px;
    border: 0;
    background-color: transparent;
    color: var(--ink);
    border-radius: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 0;
    line-height: 1;
    transition-property: background-color, color;
    transition-duration: 120ms;
}
.caption-btn:hover {
    background-color: oklch(0.97 0 0 / 0.09);
}
.caption-btn:active {
    background-color: oklch(0.97 0 0 / 0.17);
}
.caption-close:hover {
    background-color: oklch(0.536 0.191 30.1);
}
.caption-glyph {
    display: block;
    flex: none;
    width: 10px;
    height: 10px;
}
.caption-btn .glyph-restore {
    display: none;
}
.caption-btn.is-maximized .glyph-restore {
    display: block;
}
.caption-btn.is-maximized .glyph-max {
    display: none;
}
@media (max-width: 900px) {
    .status-count {
        display: none;
    }
    .account-name {
        display: none;
    }
}

/* ============ Error strip and update banner ============ */
.error {
    flex: none;
    align-items: center;
    gap: 8px;
    padding: 6px 12px;
    border-radius: 0;
    background-color: oklch(0.27 0.045 25);
    color: oklch(0.86 0.08 25);
    font-size: 12px;
}
.error__text {
    flex-grow: 1;
    font-size: 12px;
}
.banner {
    flex: none;
    align-items: center;
    gap: 8px;
    padding: 4px 12px;
    border-radius: 0;
    background-color: oklch(0.25 0.035 155);
    color: oklch(0.84 0.09 155);
    font-size: 12px;
}
.banner__text {
    flex-grow: 1;
    font-size: 12px;
}

/* ============ Shared controls ============ */
.app .zui-input {
    height: 32px;
    padding: 4px 9px;
    border: 1px solid var(--line);
    border-radius: 8px;
    background-color: var(--dark-3);
    color: var(--ink);
    font-family: UIFont, Archivo, sans-serif;
    font-size: 13px;
    line-height: 1.3;
}
.app .zui-input:focus-visible {
    border-color: var(--blue);
    box-shadow: 0 0 0 2px oklch(0.5195 0.2092 260 / 0.35);
}
.app .zui-native-select {
    height: 30px;
    padding: 4px 30px 4px 8px;
    border: 1px solid var(--line);
    border-radius: 7px;
    background-color: var(--dark-3);
    color: var(--ink);
    font-family: UIFont, Archivo, sans-serif;
    font-size: 12.5px;
    line-height: 1.3;
}
.app .zui-native-select:focus-visible {
    border-color: var(--blue);
    box-shadow: 0 0 0 2px oklch(0.5195 0.2092 260 / 0.35);
}
.btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 5px;
    height: 32px;
    padding: 7px 13px;
    border: 1px solid var(--line);
    border-radius: 8px;
    background-color: var(--dark-3);
    color: var(--ink);
    font-family: UIFont, Archivo, sans-serif;
    font-size: 13px;
    font-variation-settings: "wght" 600, "wdth" 92;
    font-weight: 600;
    line-height: 1;
    white-space: nowrap;
}
.btn:hover {
    background-color: var(--raised);
}
.btn-dark {
    background-color: var(--blue);
    color: var(--on-color);
    border-color: var(--blue);
}
.btn-dark:hover {
    background-color: oklch(0.488 0.243 264.4);
}
.btn-ghost-dark {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    height: 32px;
    padding: 7px 13px;
    border: 1px solid var(--line);
    border-radius: 8px;
    background-color: transparent;
    color: var(--ink);
    font-family: UIFont, Archivo, sans-serif;
    font-size: 12.5px;
    font-variation-settings: "wght" 600, "wdth" 92;
    font-weight: 600;
    line-height: 1;
    white-space: nowrap;
}
.btn-ghost-dark:hover {
    background-color: var(--raised);
}
.btn-sync {
    flex: none;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    height: 32px;
    white-space: nowrap;
    border: 0;
    background-color: var(--blue);
    color: var(--on-color);
    border-radius: 8px;
    padding: 7px 16px;
    font-family: UIFont, Archivo, sans-serif;
    font-size: 13px;
    font-variation-settings: "wght" 800, "wdth" 92;
    font-weight: 800;
}
.btn-sync:hover {
    background-color: oklch(0.488 0.243 264.4);
}
.btn-sync.disabled {
    opacity: 0.45;
}
.btn.disabled {
    opacity: 0.5;
}
.btn.on {
    background-color: var(--blue);
    border-color: var(--blue);
    color: var(--on-color);
}
.btn:focus-visible,
.btn-ghost-dark:focus-visible,
.btn-sync:focus-visible,
.seg-btn:focus-visible,
.right-tab-btn:focus-visible,
.watch-row-btn:focus-visible,
.pin-btn:focus-visible,
.row-remove-btn:focus-visible,
.rec-stop-btn:focus-visible {
    box-shadow: 0 0 0 2px oklch(0.685 0.169 237.3);
}
.icon {
    display: block;
    flex: none;
    width: 14px;
    height: 14px;
}
.pin-btn .icon {
    width: 13px;
    height: 13px;
}
.watch-row-btn .icon {
    width: 10px;
    height: 10px;
}
.wall-mute .icon {
    width: 14px;
    height: 14px;
}
.fs-btn .icon {
    width: 16px;
    height: 16px;
}
.edge-btn .icon {
    width: 16px;
    height: 16px;
}

/* A rounded pill switch, matching the prototype's row and settings toggles. */
.app .zui-switch,
.app .zui-switch.zui-switch--sm {
    width: 37px;
    height: 21px;
    border: 0;
    border-radius: 999px;
    background-color: var(--line);
    box-shadow: none;
    padding: 0;
    align-items: center;
    flex: none;
}
.app .zui-switch.zui-switch--sm {
    width: 37px;
    height: 21px;
}
.app .zui-switch:checked,
.app .zui-switch.zui-switch--sm:checked {
    background-color: var(--blue);
}
.app .zui-switch > .zui-switch__thumb,
.app .zui-switch.zui-switch--sm > .zui-switch__thumb {
    width: 16px;
    height: 16px;
    border-radius: 50%;
    margin-left: 3px;
    margin-right: 0;
    background-color: var(--ink);
    box-shadow: 0 1px 2px oklch(0 0 0 / 0.25);
    transform: translateX(0);
    transition-property: transform;
    transition-duration: var(--zui-motion-duration-normal);
    transition-timing-function: cubic-bezier(0.23, 1, 0.32, 1);
}
.app .zui-switch:checked > .zui-switch__thumb,
.app .zui-switch.zui-switch--sm:checked > .zui-switch__thumb {
    background-color: var(--on-color);
    transform: translateX(15px);
}
/* A list of switches is mostly "on", so the rows' tracks stay grey and small:
   colour is left for what is happening now. Record is violet everywhere. */
.app .ch-toggles .zui-switch.zui-switch--sm {
    width: 30px;
    height: 17px;
}
.app .ch-toggles .zui-switch.zui-switch--sm:checked {
    background-color: var(--ink-4);
}
.app .toggle-record .zui-switch.zui-switch--sm:checked {
    background-color: var(--violet);
}
.app .ch-toggles .zui-switch.zui-switch--sm > .zui-switch__thumb {
    width: 13px;
    height: 13px;
    margin-left: 2px;
    background-color: var(--ink-3);
}
.app .ch-toggles .zui-switch.zui-switch--sm:checked > .zui-switch__thumb {
    background-color: var(--on-color);
    transform: translateX(13px);
}

/* Custom scroll hosts: engine thumb transparent, ListThumb draws the visible one. */
.scrollable {
    flex-grow: 1;
    min-height: 0;
    background-color: transparent;
}
.scrollable .zui-scroll-area__viewport {
    overflow-y: scroll;
    overflow-x: hidden;
    --zgui-scrollbar-thumb: transparent;
}
.channels {
    background-color: var(--panel);
}
.list-thumb {
    position: absolute;
    top: 0;
    right: 5px;
    width: 6px;
    border-radius: 3px;
    background-color: var(--line);
    pointer-events: none;
}
.list-thumb.chat-emote.fx-rainbow {
    animation: chatEmoteRainbow 2s linear infinite;
}
@keyframes chatEmoteRainbow {
    0% { filter: hue-rotate(0deg); }
    100% { filter: hue-rotate(360deg); }
}
.chat-emote.fx-rotate {
    animation: chatEmoteRotate 1.5s linear infinite;
}
@keyframes chatEmoteRotate {
    0% { transform: rotate(0deg); }
    100% { transform: rotate(360deg); }
}
.chat-emote.fx-jam {
    animation: chatEmoteJam 0.6s linear infinite;
}
@keyframes chatEmoteJam {
    0% { transform: translate(-2px, -2px) rotate(-6deg); }
    30% { transform: translate(3px, 2px) rotate(-6deg); }
    50% { transform: translate(2px, 4px) rotate(3deg); }
    100% { transform: translate(-2px, -2px) rotate(-5deg); }
}
.chat-emote.fx-bounce {
    transform-origin: bottom center;
    animation: chatEmoteBounce 0.5s linear infinite;
}
@keyframes chatEmoteBounce {
    0% { transform: scale(0.8, 1); }
    20% { transform: scale(1, 0.4); }
    50% { transform: scale(-0.8, 1); }
    80% { transform: scale(1, 0.4); }
    100% { transform: scale(0.8, 1); }
}
.hidden {
    display: none;
}

/* ============ Manage: two independent scrolling columns ============ */
.manage-view {
    flex: 1 1 auto;
    min-height: 0;
    display: flex;
    flex-direction: column;
    overflow: hidden;
    background-color: var(--paper);
}
.manage-wrap {
    max-width: 1440px;
    width: 100%;
    margin: 0 auto;
    padding: 10px 14px 14px;
    flex: 1 1 auto;
    min-height: 0;
    display: flex;
    flex-direction: column;
}
.manage-grid {
    display: flex;
    gap: 10px;
    align-items: stretch;
    flex: 1 1 auto;
    min-height: 0;
}
.panel {
    background-color: var(--panel);
    border: 1px solid var(--line);
    border-radius: 10px;
}
.channels-panel {
    flex: 1 1 auto;
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
    overflow: hidden;
}
.desk-right {
    flex: 0 0 352px;
    width: 352px;
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
    overflow: hidden;
}
.right-tabs {
    flex: none;
    display: flex;
    gap: 2px;
    padding: 3px;
    background-color: var(--recessed);
    border: 1px solid var(--line-2);
    border-radius: 8px;
}
.right-tab-btn {
    flex: 1 1 0;
    min-width: 0;
    border: 1px solid transparent;
    background-color: transparent;
    color: var(--ink-3);
    padding: 6px 4px;
    border-radius: 6px;
    font-family: UIFont, Archivo, sans-serif;
    font-variation-settings: "wght" 550, "wdth" 96;
    font-weight: 600;
    font-size: 13px;
    letter-spacing: 0.01em;
    white-space: nowrap;
    display: flex;
    align-items: center;
    justify-content: center;
}
.right-tab-btn:hover {
    color: var(--ink);
}
.right-tab-btn.on {
    background-color: var(--raised);
    border-color: var(--line);
    color: var(--ink);
}
.right-tab-panel {
    flex: 1 1 auto;
    min-height: 0;
    display: flex;
    flex-direction: column;
    overflow: hidden;
    background-color: var(--panel);
    border: 1px solid var(--line);
    border-radius: 10px;
}
.panel-head {
    flex: none;
    display: flex;
    align-items: baseline;
    gap: 10px;
    padding: 8px 12px 7px;
    border-bottom: 1px solid var(--line-2);
}
.panel-title {
    font-size: 14.5px;
    font-variation-settings: "wght" 700, "wdth" 92;
    font-weight: 700;
    color: var(--ink);
}
.head-note {
    font-size: 12px;
    color: var(--ink-3);
    font-weight: 400;
}
.toolbar {
    flex: none;
    display: flex;
    gap: 8px;
    padding: 10px 14px;
    border-bottom: 1px solid var(--line-2);
    flex-wrap: wrap;
    align-items: center;
}
/* Counters that tick must not nudge what sits beside them. */
.head-note,
.topbar-status,
.ch-meta,
.rec-meta,
.notif-time,
.row-status-word {
    font-variant-numeric: tabular-nums;
}
.toolbar .head-note {
    display: block;
    min-width: 96px;
}
.toolbar__title {
    display: flex;
    align-items: center;
    gap: 10px;
    flex: none;
    margin-right: 12px;
}
.app .filter-input {
    flex: 1 1 140px;
    min-width: 0;
    width: auto;
}
.add-form {
    display: flex;
    gap: 8px;
    flex: 1 1 220px;
    min-width: 0;
    align-items: center;
}
.app .add-input {
    flex: 1;
    min-width: 90px;
    width: auto;
}

/* Channel rows */
.channel {
    display: flex;
    flex-direction: column;
}
.channel-row {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 5px 14px;
    border-bottom: 1px solid var(--line-2);
    border-radius: 0;
    min-height: 50px;
    background-color: transparent;
    transition-property: background-color;
    transition-duration: 150ms;
}
.channel-row:hover {
    background-color: var(--raised);
}
.channel-row.is-live {
    background-color: oklch(0.21 0 0);
}
.channel-row.is-live:hover {
    background-color: var(--raised);
}
.channel-head {
    flex: none;
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 7px 29px 7px 14px;
    background-color: oklch(0.12 0 0);
    border-bottom: 1px solid var(--line-2);
    color: var(--ink-3);
    font-size: 12px;
    font-variation-settings: "wght" 500, "wdth" 92;
    white-space: nowrap;
}
.channel-head__name {
    flex: 1;
    min-width: 0;
}
.channel-head__cell {
    display: block;
    width: 62px;
    text-align: center;
}
.channel-head__state {
    display: block;
    flex: none;
    width: 86px;
    text-align: center;
}
.channel-head__end {
    flex: none;
    width: 26px;
    height: 1px;
}
.channel-row.pending {
    opacity: 0.65;
    min-height: 34px;
}
.channel-row.narrow {
    flex-wrap: wrap;
    padding-top: 8px;
    padding-bottom: 8px;
}
.channel-row.narrow .ch-main {
    flex: 1 0 calc(100% - 84px);
}
.channel-row.narrow .ch-name {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
}
.channel-row.narrow .ch-toggles {
    margin-left: auto;
}
.avatar {
    width: 32px;
    height: 32px;
    border-radius: 50%;
    flex: none;
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--ink);
    font-size: 12px;
    font-variation-settings: "wght" 700, "wdth" 92;
    font-weight: 700;
    letter-spacing: 0.02em;
    overflow: hidden;
}
.avatar--sm {
    width: 24px;
    height: 24px;
    font-size: 10px;
}
.avatar-img {
    width: 100%;
    height: 100%;
    border-radius: 50%;
    object-fit: cover;
}
.ch-main {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
}
.ch-name-line {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
}
.status-ball {
    width: 10px;
    height: 10px;
    border-radius: 50%;
    flex: none;
    background-color: oklch(0.439 0 0);
}
@keyframes livePulse {
    0%, 100% {
        opacity: 1;
        transform: scale(1);
    }
    50% {
        opacity: 0.55;
        transform: scale(0.72);
    }
}
.ch-name {
    font-family: UIFont, Archivo, sans-serif;
    font-variation-settings: "wght" 600, "wdth" 96;
    font-weight: 600;
    font-size: 14px;
    color: var(--ink);
    white-space: nowrap;
}
.ch-login {
    color: var(--ink-3);
    font-size: 12px;
    font-weight: 400;
    white-space: nowrap;
}
.pin-btn {
    border: 0;
    background-color: transparent;
    color: var(--ink-3);
    padding: 2px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 18px;
    height: 18px;
    flex: none;
    border-radius: 4px;
    opacity: 0;
    transition-property: opacity, color;
    transition-duration: 120ms;
}
.pin-btn:hover {
    color: oklch(0.85 0.12 75);
}
.pin-btn.is-pinned {
    color: oklch(0.75 0.14 75);
    opacity: 0.9;
}
.badge {
    display: block;
    flex: none;
    padding: 1px 7px;
    border-radius: 999px;
    font-size: 11px;
    font-variation-settings: "wght" 550, "wdth" 92;
    font-weight: 500;
    line-height: 1.4;
    color: var(--on-color);
}
.badge-live {
    background-color: oklch(0.505 0.213 27.5);
}
.badge-rec {
    background-color: var(--violet);
}
.badge-error {
    background-color: oklch(0.353 0.079 65 / 0.6);
    color: var(--warn-fg);
}
.ch-title {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    color: var(--ink-2);
    font-size: 13px;
    margin-top: 1px;
}
.ch-meta {
    color: var(--ink-3);
    font-size: 12px;
    margin-top: 1px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    font-variation-settings: "wght" 400, "wdth" 85;
}
/* An error is read in full, so it wraps instead of being cut. */
.ch-meta.err-meta {
    color: var(--warn-fg);
    white-space: normal;
}
.ch-toggles {
    display: flex;
    gap: 6px;
    flex: none;
    align-items: center;
}
.toggle-unit {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 3px;
    width: 62px;
}
.toggle-caption {
    font-size: 11px;
    color: var(--ink-3);
    white-space: nowrap;
}
.watch-row-btn {
    flex: none;
    border: 1px solid var(--blue);
    background-color: var(--blue);
    color: var(--on-color);
    border-radius: 8px;
    padding: 7px 12px;
    font-family: UIFont, Archivo, sans-serif;
    font-size: 12.5px;
    font-variation-settings: "wght" 600, "wdth" 92;
    font-weight: 600;
    min-width: 86px;
    height: 32px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 5px;
}
.watch-row-btn:hover {
    background-color: oklch(0.488 0.243 264.4);
    border-color: oklch(0.488 0.243 264.4);
}
.row-status-word {
    flex: none;
    min-width: 86px;
    text-align: center;
    font-size: 12px;
    color: var(--ink-3);
}
.row-remove-btn {
    flex: none;
    width: 26px;
    height: 26px;
    border: 1px solid var(--line);
    background-color: transparent;
    color: var(--ink-3);
    border-radius: 6px;
    font-size: 14px;
    line-height: 1;
    padding: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    opacity: 0;
    transition-property: opacity, background-color, color;
    transition-duration: 120ms;
}
.channel-row:hover .pin-btn,
.channel-row:hover .row-remove-btn,
.pin-btn:focus-visible,
.row-remove-btn:focus-visible {
    opacity: 1;
}
.pin-btn.is-pinned {
    opacity: 0.9;
}
.row-remove-btn:hover {
    background-color: oklch(0.285 0.035 19.5);
    color: var(--ink);
}
.empty-row {
    padding: 22px 16px;
    text-align: center;
    color: var(--ink-3);
    font-size: 13px;
}

/* ============ Right rail contents ============ */
.merged-subhead {
    display: flex;
    align-items: baseline;
    gap: 10px;
    padding: 9px 12px 7px;
    border-bottom: 1px solid var(--line-2);
    font-size: 12.5px;
    font-variation-settings: "wght" 600, "wdth" 92;
    font-weight: 600;
    color: var(--ink-2);
}
.merged-subhead .head-note {
    font-size: 12px;
    font-weight: 400;
    letter-spacing: 0;
    text-transform: none;
}
.rec-row {
    display: flex;
    gap: 9px;
    padding: 7px 12px;
    border-bottom: 1px solid var(--line-2);
    border-radius: 0;
    align-items: flex-start;
    transition-property: background-color;
    transition-duration: 150ms;
}
.rec-row:hover {
    background-color: var(--raised);
}
.rec-avatar {
    width: 32px;
    height: 32px;
    font-size: 11px;
}
.rec-main {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
}
.rec-title {
    font-variation-settings: "wght" 600, "wdth" 92;
    font-weight: 600;
    font-size: 13px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    color: var(--ink);
}
.rec-meta {
    font-size: 12px;
    color: var(--ink-3);
    margin-top: 1px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
}
.rec-status {
    font-size: 12px;
    font-variation-settings: "wght" 700, "wdth" 92;
    font-weight: 700;
    flex: none;
    padding-top: 2px;
    display: inline-flex;
    align-items: center;
}
.rec-status.done {
    color: var(--ok-fg);
}
.rec-status.writing {
    color: oklch(0.78 0.14 302);
}
.rec-status.gap {
    color: oklch(0.730 0.140 76.3);
}
.rec-status.failed {
    color: var(--amber);
}
.rec-status.idle {
    color: var(--ink-3);
}
.rec-error {
    font-size: 11px;
    color: var(--error-fg);
    margin-top: 2px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
}
.rec-bar {
    height: 5px;
    border-radius: 999px;
    background-color: var(--raised);
    margin-top: 5px;
    overflow: hidden;
    position: relative;
    width: 100%;
}
.rec-bar__fill {
    position: absolute;
    left: 0;
    top: 0;
    bottom: 0;
    background-color: var(--ink-3);
    border-radius: 999px;
}
.rec-bar__fill.writing {
    background-color: var(--violet);
}
.orient-tag {
    display: inline-block;
    font-size: 10px;
    font-variation-settings: "wght" 700, "wdth" 92;
    font-weight: 700;
    color: var(--ink-3);
    border: 1px solid var(--line);
    border-radius: 4px;
    padding: 1px 5px;
    margin-left: 6px;
}
.rec-stop-btn {
    flex: none;
    border: 1px solid var(--line);
    background-color: var(--raised);
    color: var(--ink);
    border-radius: 4px;
    padding: 3px 9px;
    font-size: 11.5px;
    font-variation-settings: "wght" 700, "wdth" 92;
    font-weight: 700;
    margin-top: 2px;
    height: 24px;
    display: inline-flex;
    align-items: center;
}
.rec-stop-btn:hover {
    background-color: var(--line);
}
.adhoc-record-form {
    flex: none;
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    padding: 8px 12px;
    border-top: 1px solid var(--line-2);
    align-items: center;
    background-color: var(--panel);
}
.app .adhoc-input {
    flex: 1 1 150px;
    min-width: 0;
    width: auto;
}
.app .adhoc-quality-input {
    flex: 0 1 92px;
    min-width: 60px;
    width: 92px;
}
.adhoc-portrait {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    font-size: 12.5px;
    font-variation-settings: "wght" 600, "wdth" 92;
    font-weight: 600;
    color: var(--ink);
    flex: none;
}

.notif-row {
    display: flex;
    gap: 9px;
    padding: 7px 12px;
    border-bottom: 1px solid var(--line-2);
    border-radius: 0;
    align-items: flex-start;
    transition-property: background-color;
    transition-duration: 150ms;
}
.notif-row:hover {
    background-color: var(--raised);
}
.notif-icon {
    width: 28px;
    height: 28px;
    border-radius: 50%;
    flex: none;
    display: flex;
    align-items: center;
    justify-content: center;
    background-color: var(--raised);
    color: var(--ink-2);
    font-size: 13px;
}
.notif-icon.live {
    color: oklch(0.72 0.18 29.5);
}
.notif-text {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 1px;
}
.notif-summary {
    font-size: 13px;
    font-variation-settings: "wght" 700, "wdth" 92;
    font-weight: 700;
    color: var(--ink);
}
.notif-body {
    font-size: 12.5px;
    color: var(--ink-2);
    line-height: 1.35;
}
.notif-time {
    font-size: 11.5px;
    color: var(--ink-3);
    flex: none;
    padding-top: 2px;
}
.notif-empty {
    padding: 9px 12px;
    font-size: 12px;
    color: var(--ink-3);
    text-align: center;
}
.utility-body {
    padding: 9px 12px 11px;
    display: flex;
    flex-direction: column;
}
.filter-sub-inline {
    padding-bottom: 10px;
    font-size: 12px;
    color: var(--ink-3);
}
.chips {
    display: flex;
    flex-wrap: wrap;
    gap: 7px;
    margin-bottom: 11px;
}
.chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    background-color: var(--raised);
    border: 1px solid var(--line);
    border-radius: 999px;
    padding: 4px 6px 4px 11px;
    font-size: 12.5px;
    font-variation-settings: "wght" 600, "wdth" 92;
    font-weight: 600;
    color: var(--ink);
}
.chip__text {
    font-size: 12.5px;
    color: var(--ink);
}
.chip__x {
    border: 0;
    background-color: var(--line);
    width: 18px;
    height: 18px;
    border-radius: 50%;
    line-height: 1;
    color: var(--ink);
    font-size: 12px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    padding: 0;
    flex: none;
}
.chip__x:hover {
    background-color: var(--ink);
    color: var(--paper);
}
.inline-add {
    display: flex;
    gap: 8px;
    align-items: center;
}
.app .inline-add__input {
    flex: 1;
    min-width: 0;
    width: auto;
}
.log-lines {
    display: flex;
    flex-direction: column;
}
.log-line {
    font-family: monospace;
    font-size: 11.5px;
    line-height: 1.75;
    color: var(--ink-2);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
}
.log-line.warn {
    color: var(--warn-fg);
}
.setting-row {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 5px 0;
    border-bottom: 1px solid var(--line-2);
    font-size: 13px;
}
.setting-row.last {
    border-bottom: 0;
}
.s-label {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    font-size: 13px;
    color: var(--ink);
}
.s-label__name {
    font-size: 13px;
    color: var(--ink);
}
.s-sub {
    font-size: 11.5px;
    color: var(--ink-3);
    font-weight: 400;
}
.setting-edit {
    display: flex;
    gap: 6px;
    align-items: center;
    padding: 0 0 8px;
    border-bottom: 1px solid var(--line-2);
}
.app .setting-edit__input {
    flex: 1;
    min-width: 0;
    width: auto;
    height: 30px;
}
.settings-subhead {
    padding: 10px 0 2px;
    font-size: 12.5px;
    font-variation-settings: "wght" 600, "wdth" 92;
    font-weight: 600;
    color: var(--ink-2);
}
.remote-daemon {
    border-top: 1px solid var(--line-2);
    margin-top: 9px;
    padding-top: 9px;
    display: flex;
    flex-direction: column;
    gap: 7px;
}
.remote-daemon__title {
    font-size: 12.5px;
    font-variation-settings: "wght" 600, "wdth" 92;
    font-weight: 600;
    color: var(--ink-2);
}
.remote-fields {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
    align-items: center;
}
.app .remote-field {
    flex: 1 1 130px;
    min-width: 0;
    width: auto;
    font-size: 12.5px;
}
.app .remote-field--code {
    flex: 0 1 112px;
}
.remote-status {
    font-size: 12px;
    color: var(--ink-3);
}
.remote-status.bad {
    color: var(--error-fg);
}
.remote-status.good {
    color: var(--ok-fg);
}
.account-row {
    display: flex;
    align-items: center;
    gap: 10px;
    border-top: 1px solid var(--line-2);
    margin-top: 9px;
    padding-top: 11px;
}
.account-row__avatar {
    width: 32px;
    height: 32px;
    border-radius: 50%;
    background-color: oklch(0.569 0.180 291.8);
    color: var(--ink);
    flex: none;
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 14px;
    font-variation-settings: "wght" 800, "wdth" 92;
    font-weight: 800;
    line-height: 1;
}
.account-row__avatar.signed-out {
    background-color: oklch(0.439 0 0);
}
.account-row__main {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
}
.account-row__name {
    font-size: 13px;
    font-variation-settings: "wght" 600, "wdth" 92;
    font-weight: 600;
    color: var(--ink);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
}
.account-row__sub {
    font-size: 11.5px;
    color: var(--ink-3);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
}

/* ============ Watch ============ */
.watch-wrap {
    flex: 1 1 auto;
    min-height: 0;
    display: flex;
    flex-direction: column;
    background-color: var(--paper);
    overflow: hidden;
}
.watch-main {
    flex: 1;
    display: flex;
    min-height: 0;
    position: relative;
}
.video-col {
    position: relative;
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    background-color: var(--paper);
    overflow: hidden;
}
.wall-wrap {
    position: relative;
    flex: 1 1 auto;
    min-height: 0;
    display: flex;
    justify-content: center;
    align-items: flex-start;
    padding: 8px 8px 3px;
    overflow: hidden;
}
.wall-grid {
    display: flex;
    flex-direction: column;
    gap: 2px;
}
.wall-row {
    display: flex;
    gap: 2px;
    justify-content: center;
}
.wall-tile {
    position: relative;
    flex: none;
    display: flex;
    flex-direction: column;
    background-color: oklch(0 0 0);
    border-radius: 0;
}
.wall-body {
    flex: 1;
    min-height: 0;
    display: flex;
    width: 100%;
    padding: 0;
    border: 0;
    background-color: transparent;
    align-items: stretch;
}
.wall-video {
    position: relative;
    display: flex;
    align-items: center;
    justify-content: center;
    width: 100%;
    height: 100%;
    flex: 1;
    border-radius: 0;
    overflow: hidden;
    background-color: oklch(0 0 0);
}

/* The anchor tile while its stream plays: the decoded frame is
   composited underneath the interface by libplacebo, so this box
   paints nothing — transparent texels let the frame through (the
   inline background-image signal also goes to `none`). */
.wall-video.playing {
    background-color: transparent;
}

/* Same hole, one level up: the tile's own black background would
   otherwise show through the transparent video box. */
.wall-tile.playing {
    background-color: transparent;
}

.watch-controls {
    gap: 8px;
    align-items: center;
    padding: 6px 8px;
}

.watch-status {
    color: var(--ink-3);
    font-size: 12px;
}
.pic-initials {
    font-size: 40px;
    font-variation-settings: "wght" 800, "wdth" 92;
    font-weight: 800;
    color: var(--ink);
    opacity: 0.8;
}
.tile-underline {
    flex: none;
    height: 1px;
    width: 100%;
    display: flex;
}
.tile-bar {
    height: 1px;
}
.tile-bar--rest {
    flex: 1;
}
.fs-btn {
    position: absolute;
    top: 10px;
    right: 10px;
    z-index: 20;
    width: 36px;
    height: 36px;
    border-radius: 4px;
    border: 1px solid var(--line);
    background-color: var(--paper);
    color: var(--ink);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 0;
    transition-property: background-color, opacity;
    transition-duration: 120ms;
}
.fs-btn:hover {
    background-color: var(--raised);
}
.fs-btn .fs-compress {
    display: none;
}
.app.immersive .fs-btn .fs-compress {
    display: block;
}
.app.immersive .fs-btn .fs-expand {
    display: none;
}
.edge-btn {
    position: absolute;
    z-index: 15;
    width: 36px;
    height: 36px;
    border-radius: 4px;
    display: none;
    border: 1px solid var(--line);
    background-color: var(--paper);
    color: var(--ink);
    align-items: center;
    justify-content: center;
    padding: 0;
    opacity: 0;
    pointer-events: none;
    transition-property: opacity, background-color;
    transition-duration: 150ms;
}
.edge-btn:hover {
    background-color: var(--raised);
}
.app.immersive .edge-btn {
    display: flex;
}
.app.immersive .wall-wrap:hover .edge-btn {
    opacity: 1;
    pointer-events: auto;
}
.edge-right {
    right: 10px;
    top: 50%;
    transform: translateY(-50%);
}
.app.immersive .topbar {
    display: none;
}
.app.immersive .chat-dock {
    display: none;
}
.app.immersive.chat-open .chat-dock {
    display: flex;
}
.app.immersive .strip-hover-zone {
    display: block;
}
.strip-hover-zone {
    position: absolute;
    left: 0;
    right: 0;
    bottom: 0;
    height: 24px;
    z-index: 12;
    display: none;
}
.app.immersive .functional-strip {
    position: absolute;
    left: 0;
    right: 0;
    bottom: 0;
    z-index: 16;
    transform: translateY(105%);
    transition-property: transform;
    transition-duration: 180ms;
    transition-timing-function: cubic-bezier(0.23, 1, 0.32, 1);
}
.app.immersive.strip-peek .functional-strip {
    transform: translateY(0);
}
.app.immersive.controls-idle .fs-btn {
    opacity: 0;
    pointer-events: none;
}
.app.immersive.controls-idle .wall-wrap .edge-btn {
    opacity: 0;
    pointer-events: none;
}

.functional-strip {
    flex: none;
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 7px 10px 8px;
    border-top: 1px solid var(--line);
    background-color: var(--panel);
}
.strip-row {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    flex-wrap: wrap;
}
.strip-label {
    flex: none;
    width: 96px;
    display: flex;
    align-items: center;
}
.strip-label__text {
    font-size: 10px;
    font-variation-settings: "wght" 800, "wdth" 92;
    font-weight: 800;
    letter-spacing: 0.09em;
    color: var(--ink-3);
    text-transform: uppercase;
    white-space: nowrap;
}
.groups-row {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    align-items: center;
    min-width: 0;
}
.groups-empty {
    font-size: 12px;
    color: var(--ink-3);
}
.group-chip-unit {
    display: inline-flex;
    align-items: stretch;
    gap: 4px;
}
.group-chip {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    background-color: var(--dark-3);
    border: 1px solid var(--line);
    border-radius: 6px;
    padding: 4px 8px;
    color: var(--ink);
    font-size: 12px;
    max-width: 340px;
    min-width: 0;
}
.group-chip:hover {
    background-color: var(--raised);
}
.group-chip.editing {
    border-color: var(--gcolor, var(--ink-3));
    box-shadow: inset 0 0 0 1px var(--gcolor, var(--ink-3));
}
.group-bar {
    width: 14px;
    height: 10px;
    flex: none;
    border-radius: 2px;
}
.group-names {
    display: flex;
    align-items: center;
    font-size: 12px;
    white-space: nowrap;
    overflow: hidden;
}
.group-name {
    font-size: 12px;
    font-variation-settings: "wght" 700, "wdth" 92;
    font-weight: 700;
}
.group-sep {
    font-size: 12px;
    color: var(--ink-2);
}
.group-status {
    font-size: 10.5px;
    font-variation-settings: "wght" 700, "wdth" 92;
    font-weight: 700;
    color: var(--ink-3);
    white-space: nowrap;
    flex: none;
}
.group-status.synced {
    color: oklch(0.838 0.121 159.6);
}
.group-sync-btn {
    border: 1px solid var(--line);
    background-color: var(--raised);
    color: var(--ink);
    border-radius: 6px;
    padding: 4px 10px;
    font-size: 11.5px;
    font-variation-settings: "wght" 700, "wdth" 92;
    font-weight: 700;
    flex: none;
    height: 28px;
    display: inline-flex;
    align-items: center;
}
.group-sync-btn:hover {
    background-color: var(--line);
}
.group-sync-btn.disabled {
    opacity: 0.6;
}
.group-del {
    border: 1px solid var(--line);
    background-color: var(--raised);
    color: var(--ink-3);
    border-radius: 6px;
    width: 26px;
    font-size: 13px;
    line-height: 1;
    padding: 0;
    flex: none;
    display: inline-flex;
    align-items: center;
    justify-content: center;
}
.group-del:hover {
    background-color: oklch(0.285 0.035 19.5);
    color: oklch(0.838 0.090 29.2);
}
.rowb-status {
    flex: none;
    width: 285px;
    min-width: 0;
    display: flex;
    align-items: center;
    overflow: hidden;
}
.rowb-status__text {
    width: 100%;
    font-size: 12px;
    color: var(--ink-3);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
}
.wall-chips {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    align-items: center;
    min-width: 0;
}
.wall-chip-unit {
    display: inline-flex;
    flex-direction: column;
    align-items: stretch;
    gap: 4px;
}
.wall-chip-top {
    display: inline-flex;
    align-items: center;
    gap: 3px;
}
.wall-mix {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 0 3px;
}
.wall-mix-label {
    font-family: UIFont, Archivo, sans-serif;
    font-size: 9px;
    font-weight: 700;
    color: var(--ink-3);
    width: 8px;
    flex: none;
    text-align: center;
}
.wall-fader {
    width: 68px;
    flex: none;
    height: 14px;
}
.wall-chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    background-color: var(--paper);
    border: 1px solid var(--line);
    border-radius: 999px;
    padding: 4px 9px;
    font-size: 12px;
    transition-property: background-color, border-color;
    transition-duration: 150ms;
}
.wall-chip:hover {
    border-color: oklch(0.438 0.030 265.3);
}
.wall-chip.selected {
    background-color: var(--raised);
    border-color: var(--ink);
    box-shadow: inset 0 0 0 1px var(--ink);
}
.wall-swatch {
    width: 10px;
    height: 10px;
    border-radius: 2px;
    flex: none;
}
.wall-chip-name {
    font-family: BrandFont, Chillax, sans-serif;
    font-variation-settings: "wght" 700;
    font-weight: 700;
    white-space: nowrap;
    font-size: 12px;
}
.wall-chip-check {
    width: 13px;
    flex: none;
    font-weight: 800;
    color: oklch(0.838 0.121 159.6);
    text-align: center;
    font-size: 11px;
}
.wall-chip-gdot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    flex: none;
}
.wall-mute {
    width: 22px;
    height: 22px;
    border: 1px solid var(--line);
    background-color: var(--dark-3);
    border-radius: 4px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: var(--ink);
    padding: 0;
    flex: none;
    margin-left: 3px;
}
.wall-mute.is-muted {
    color: var(--ink-3);
}
.wall-solo {
    width: 22px;
    height: 22px;
    border: 1px solid var(--line);
    background-color: var(--dark-3);
    border-radius: 4px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: var(--ink-3);
    padding: 0;
    flex: none;
    margin-left: 3px;
    font-family: UIFont, Archivo, sans-serif;
    font-size: 11px;
    font-weight: 800;
    line-height: 1;
}
.wall-solo.is-solo {
    background-color: oklch(0.80 0.13 85);
    border-color: oklch(0.80 0.13 85);
    color: oklch(0.20 0.01 285);
}
.wall-chip-remove {
    width: 20px;
    height: 20px;
    border: 1px solid var(--line);
    background-color: var(--raised);
    color: var(--ink-3);
    border-radius: 4px;
    font-size: 12px;
    line-height: 1;
    padding: 0;
    flex: none;
    display: inline-flex;
    align-items: center;
    justify-content: center;
}
.wall-chip-remove:hover {
    background-color: oklch(0.285 0.035 19.5);
    color: oklch(0.838 0.090 29.2);
}
.sync-progress {
    height: 3px;
    background-color: var(--raised);
    border-radius: 0;
    overflow: hidden;
    position: relative;
}
.sync-progress__i {
    position: absolute;
    left: 0;
    top: 0;
    bottom: 0;
    width: 38%;
    background-color: oklch(0.837 0.164 84.4);
    animation: progSlide 900ms ease-in-out infinite;
}
@keyframes progSlide {
    from {
        transform: translateX(-110%);
    }
    to {
        transform: translateX(270%);
    }
}
.candidate-strip {
    flex: none;
    display: flex;
    align-items: flex-start;
    gap: 10px;
    padding-top: 6px;
    border-top: 1px solid var(--line);
    min-width: 0;
}
.cand-label {
    flex: none;
    width: 80px;
    padding-top: 26px;
    font-size: 10px;
    font-variation-settings: "wght" 800, "wdth" 92;
    font-weight: 800;
    letter-spacing: 0.09em;
    color: var(--ink-3);
    text-transform: uppercase;
    line-height: 1.5;
}
.cand-label.full {
    color: oklch(0.837 0.164 84.4);
    width: 118px;
}
.cand-scroll {
    flex: 1 1 auto;
    min-width: 0;
    height: 118px;
    display: flex;
    overflow-x: scroll;
    overflow-y: hidden;
    --zgui-scrollbar-thumb: oklch(0.32 0 0);
}
.cand-row {
    display: flex;
    gap: 10px;
    min-width: 0;
    padding-bottom: 2px;
    align-items: flex-start;
}
.cand {
    position: relative;
    flex: none;
    width: 128px;
    display: flex;
    flex-direction: column;
}
.cand-video {
    display: flex;
    width: 128px;
    height: 72px;
    border-radius: 0;
    overflow: hidden;
    position: relative;
    padding: 0;
    border: 0;
    align-items: center;
    justify-content: center;
    transition-property: transform, filter;
    transition-duration: 150ms;
}
.cand-video:hover {
    transform: translateY(-1px);
    filter: brightness(1.12);
}
.cand-video .pic-initials {
    font-size: 22px;
}
.cand-underline {
    height: 1px;
    width: 128px;
}
.cand-name-line {
    display: flex;
    align-items: baseline;
    gap: 4px;
    padding-top: 4px;
    min-width: 0;
}
.cand-name {
    font-size: 11.5px;
    font-variation-settings: "wght" 700, "wdth" 92;
    font-weight: 700;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
}
.cand-meta {
    font-size: 11.5px;
    color: var(--ink-3);
    font-weight: 400;
    white-space: nowrap;
    flex: none;
}
.cand-add {
    display: flex;
    width: 128px;
    height: 22px;
    margin-top: 3px;
    border: 1px solid var(--line);
    border-radius: 0;
    background-color: var(--raised);
    color: var(--ink);
    font-size: 11.5px;
    font-variation-settings: "wght" 700, "wdth" 92;
    font-weight: 700;
    padding: 0;
    align-items: center;
    justify-content: center;
    line-height: 1;
}
.cand-add:hover {
    background-color: var(--line);
}
.cand-add.disabled {
    opacity: 0.45;
}

/* Chat dock */
.chat-dock {
    flex: 0 0 320px;
    width: 320px;
    border-left: 1px solid var(--line);
    background-color: var(--panel);
    border-radius: 10px;
    display: flex;
    flex-direction: column;
    min-height: 0;
    overflow: hidden;
}
.chat-head {
    padding: 9px 12px 8px;
    border-bottom: 1px solid var(--line);
    flex: none;
    display: flex;
    flex-direction: column;
}
.chat-title {
    font-size: 12px;
    font-variation-settings: "wght" 800, "wdth" 92;
    font-weight: 800;
    letter-spacing: 0.09em;
    text-transform: uppercase;
    color: var(--ink-3);
    display: block;
    margin-bottom: 9px;
}
.chat-pills {
    display: flex;
    flex-wrap: wrap;
    gap: 7px;
}
.chat-pill {
    border: 1.5px solid var(--line);
    background-color: var(--dark-3);
    color: var(--ink-3);
    border-radius: 999px;
    padding: 5px 12px;
    font-size: 12.5px;
    font-variation-settings: "wght" 700, "wdth" 92;
    font-weight: 700;
    display: inline-flex;
    gap: 6px;
    align-items: center;
}
.chat-pill:hover {
    color: var(--ink);
}
.chat-pill.active {
    color: var(--ink);
    background-color: var(--raised);
}
.pill-num {
    min-width: 17px;
    height: 17px;
    border-radius: 99px;
    background-color: var(--line);
    color: var(--ink);
    font-size: 10.5px;
    font-variation-settings: "wght" 800, "wdth" 92;
    font-weight: 800;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    padding: 0 4px;
}
.points-bar {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 8px 12px 0;
    padding: 9px 11px;
    background-color: var(--raised);
    border: 1px solid var(--line);
    border-radius: 6px;
    font-size: 12.5px;
    flex: none;
    min-height: 35px;
}
.pb-guest {
    color: var(--ink-3);
    font-size: 12.5px;
}
.pb-balance {
    font-weight: 700;
}
.pb-streak {
    color: var(--ink-2);
}
.pb-earning {
    color: var(--ink-3);
}
.chat-messages {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 10px 12px;
    display: flex;
    flex-direction: column;
}
.chat-empty {
    padding: 18px 8px;
    font-size: 12.5px;
    color: var(--ink-3);
    text-align: center;
}
.chat-input-row {
    display: flex;
    gap: 8px;
    padding: 9px 12px;
    border-top: 1px solid var(--line);
    flex: none;
    align-items: center;
}
.app .chat-input {
    flex: 1;
    min-width: 0;
    width: auto;
    height: 40px;
    background-color: var(--dark-3);
    border: 1px solid var(--line);
    border-radius: 9px;
    color: var(--ink);
    padding: 8px 12px;
    font-size: 13.5px;
}
.chat-send {
    border: 0;
    background-color: var(--ink);
    color: var(--paper);
    border-radius: 9px;
    padding: 9px 16px;
    font-family: UIFont, Archivo, sans-serif;
    font-size: 13px;
    font-variation-settings: "wght" 700, "wdth" 92;
    font-weight: 700;
    height: 40px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: none;
}
.chat-send.disabled {
    opacity: 0.45;
}
.chat-body {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
}
.chat-msg-list {
    display: flex;
    flex-direction: column;
    gap: 3px;
}
.chat-msg {
    display: flex;
    flex-direction: column;
    border-radius: 4px;
    padding: 1px 2px;
}
.chat-msg.highlight {
    background-color: oklch(0.42 0.09 80 / 0.35);
}
.chat-msg.deleted {
    opacity: 0.45;
}
.chat-msg.action .chat-sender {
    font-style: italic;
}
.chat-msg-line {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 2px;
    font-size: 12.5px;
    line-height: 1.35;
}
.chat-time {
    color: var(--ink-3);
    font-size: 10.5px;
    margin-right: 2px;
}
.chat-kind {
    color: var(--ink-3);
    font-size: 10px;
    font-weight: 700;
    letter-spacing: 0.04em;
}
.chat-badge {
    font-size: 8.5px;
    font-weight: 800;
    letter-spacing: 0.03em;
    color: var(--paper);
    background-color: var(--ink-3);
    border-radius: 3px;
    padding: 1px 4px;
}
.chat-sender {
    font-weight: 700;
}
.chat-source {
    color: var(--ink-3);
    font-size: 11px;
}
.chat-colon {
    color: var(--ink-3);
    margin-right: 2px;
}
.chat-segments {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 1px;
}
.chat-seg {
    display: inline-flex;
    align-items: center;
}
.chat-emote {
    height: 26px;
    width: auto;
    object-fit: contain;
    vertical-align: middle;
}
.emote-stack {
    position: relative;
    display: inline-flex;
    align-items: center;
    height: 26px;
}
.emote-stack .chat-emote {
    height: 26px;
}
/* A zero-width emote overlays its base emote, centered: the stack box is
   the base emote's size, the overlay keeps its own aspect at that height
   and bleeds past the base's sides when it is wider (WideAlert-style). */
.emote-stack .chat-emote.zw {
    position: absolute;
    top: 0;
    left: 50%;
    transform: translateX(-50%);
    height: 26px;
    width: auto;
    pointer-events: none;
}
.chat-emote.fx-rainbow {
    animation: chatEmoteRainbow 2s linear infinite;
}
@keyframes chatEmoteRainbow {
    0% { filter: hue-rotate(0deg); }
    100% { filter: hue-rotate(360deg); }
}
.chat-emote.fx-rotate {
    animation: chatEmoteRotate 1.5s linear infinite;
}
@keyframes chatEmoteRotate {
    0% { transform: rotate(0deg); }
    100% { transform: rotate(360deg); }
}
.chat-emote.fx-jam {
    animation: chatEmoteJam 0.6s linear infinite;
}
@keyframes chatEmoteJam {
    0% { transform: translate(-2px, -2px) rotate(-6deg); }
    30% { transform: translate(3px, 2px) rotate(-6deg); }
    50% { transform: translate(2px, 4px) rotate(3deg); }
    100% { transform: translate(-2px, -2px) rotate(-5deg); }
}
.chat-emote.fx-bounce {
    transform-origin: bottom center;
    animation: chatEmoteBounce 0.5s linear infinite;
}
@keyframes chatEmoteBounce {
    0% { transform: scale(0.8, 1); }
    20% { transform: scale(1, 0.4); }
    50% { transform: scale(-0.8, 1); }
    80% { transform: scale(1, 0.4); }
    100% { transform: scale(0.8, 1); }
}
.hidden {
    display: none;
}
.msg-action.hidden,
.chat-emote.hidden,
.chat-emote-fallback.chat-emote.fx-rainbow {
    animation: chatEmoteRainbow 2s linear infinite;
}
@keyframes chatEmoteRainbow {
    0% { filter: hue-rotate(0deg); }
    100% { filter: hue-rotate(360deg); }
}
.chat-emote.fx-rotate {
    animation: chatEmoteRotate 1.5s linear infinite;
}
@keyframes chatEmoteRotate {
    0% { transform: rotate(0deg); }
    100% { transform: rotate(360deg); }
}
.chat-emote.fx-jam {
    animation: chatEmoteJam 0.6s linear infinite;
}
@keyframes chatEmoteJam {
    0% { transform: translate(-2px, -2px) rotate(-6deg); }
    30% { transform: translate(3px, 2px) rotate(-6deg); }
    50% { transform: translate(2px, 4px) rotate(3deg); }
    100% { transform: translate(-2px, -2px) rotate(-5deg); }
}
.chat-emote.fx-bounce {
    transform-origin: bottom center;
    animation: chatEmoteBounce 0.5s linear infinite;
}
@keyframes chatEmoteBounce {
    0% { transform: scale(0.8, 1); }
    20% { transform: scale(1, 0.4); }
    50% { transform: scale(-0.8, 1); }
    80% { transform: scale(1, 0.4); }
    100% { transform: scale(0.8, 1); }
}
.hidden {
    display: none;
}
.chat-mention {
    color: var(--ink);
    font-weight: 700;
}
.chat-link {
    color: var(--accent, var(--ink));
    text-decoration: underline;
}
.chat-bits {
    color: oklch(0.75 0.12 85);
    font-weight: 700;
    margin-left: 3px;
}
.chat-deleted {
    color: var(--ink-3);
    font-style: italic;
}
.chat-reply-quote {
    color: var(--ink-3);
    font-size: 11px;
    border-left: 2px solid var(--line);
    padding-left: 6px;
    margin-bottom: 1px;
}
.chat-msg-actions {
    display: flex;
    gap: 4px;
    margin-left: 2px;
}
.msg-action {
    font-size: 10.5px;
    font-weight: 700;
    color: var(--ink-3);
    border-radius: 4px;
    padding: 1px 5px;
    display: inline-flex;
    align-items: center;
}
.msg-action:hover {
    color: var(--ink);
    background-color: var(--raised);
}
.chat-pin-card {
    margin: 8px 12px 0;
    padding: 8px 10px;
    background-color: var(--raised);
    border: 1px solid var(--line);
    border-radius: 6px;
    display: flex;
    flex-direction: column;
    gap: 3px;
    flex: none;
}
.pin-head {
    display: flex;
    align-items: center;
    gap: 6px;
}
.pin-label {
    font-size: 10px;
    font-weight: 800;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--ink-3);
}
.pin-by {
    font-size: 11px;
    color: var(--ink-2);
}
.pin-btn {
    font-size: 11px;
    font-weight: 700;
    color: var(--ink-2);
    border: 1px solid var(--line);
    border-radius: 5px;
    padding: 2px 7px;
    display: inline-flex;
    align-items: center;
}
.pin-btn:hover {
    color: var(--ink);
    background-color: var(--dark-3);
}
.pin-body {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 3px;
    font-size: 12.5px;
}
.pin-sender {
    font-weight: 700;
}
.pin-expiry {
    font-size: 10.5px;
    color: var(--ink-3);
}
.chat-card {
    margin: 8px 12px 0;
    padding: 8px 10px;
    background-color: var(--raised);
    border: 1px solid var(--line);
    border-radius: 6px;
    display: flex;
    flex-direction: column;
    gap: 5px;
    flex: none;
}
.card-head {
    display: flex;
    align-items: center;
    gap: 6px;
}
.card-title {
    font-size: 12.5px;
    font-weight: 800;
}
.card-status {
    font-size: 11px;
    color: var(--ink-3);
}
.chat-outcome {
    display: flex;
    flex-direction: column;
    gap: 2px;
}
.chat-outcome.winner .outcome-btn {
    outline: 1px solid oklch(0.75 0.12 85);
}
.outcome-head {
    display: flex;
    align-items: center;
    gap: 6px;
}
.outcome-btn {
    font-size: 12.5px;
    font-weight: 700;
    border-radius: 5px;
    padding: 2px 8px;
    background-color: var(--dark-3);
    display: inline-flex;
    align-items: center;
}
.outcome-btn.picked {
    outline: 1px solid var(--ink-2);
}
.outcome-btn.disabled {
    opacity: 0.55;
}
.outcome-stats {
    font-size: 11px;
    color: var(--ink-2);
}
.outcome-track {
    height: 5px;
    border-radius: 3px;
    background-color: var(--dark-3);
    overflow: hidden;
}
.outcome-fill {
    height: 100%;
    background-color: var(--ink-2);
    border-radius: 3px;
}
.outcome-top {
    font-size: 11px;
    color: var(--ink-3);
}
.your-bet {
    font-size: 12px;
    font-weight: 700;
}
.bet-form {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
}
.app .bet-amount {
    width: 84px;
    height: 32px;
    background-color: var(--dark-3);
    border: 1px solid var(--line);
    border-radius: 7px;
    color: var(--ink);
    padding: 4px 8px;
    font-size: 12.5px;
}
.bet-balance {
    font-size: 11px;
    color: var(--ink-3);
}
.chat-thread {
    margin: 8px 12px 0;
    border: 1px solid var(--line);
    border-radius: 6px;
    padding: 7px 9px;
    display: flex;
    flex-direction: column;
    gap: 5px;
    flex: none;
    max-height: 46%;
}
.thread-head {
    display: flex;
    align-items: center;
    gap: 6px;
}
.thread-scroll {
    overflow-y: auto;
    min-height: 0;
}
.chat-reply-strip {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 5px 12px;
    border-top: 1px solid var(--line);
    background-color: var(--raised);
    flex: none;
}
.chat-reply-label {
    font-size: 11.5px;
    color: var(--ink-2);
    flex: 1;
    min-width: 0;
}
.chat-reply-clear {
    font-size: 11px;
    font-weight: 700;
    color: var(--ink-2);
    display: inline-flex;
    align-items: center;
}
.chat-notice {
    padding: 4px 12px;
    font-size: 11.5px;
    color: oklch(0.72 0.13 35);
    flex: none;
}
.unread-dot {
    min-width: 16px;
    height: 16px;
    border-radius: 99px;
    background-color: oklch(0.62 0.18 25);
    color: var(--paper);
    font-size: 9.5px;
    font-weight: 800;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    padding: 0 4px;
}

/* ============ Toasts ============ */
.zui-toast.zui-toast {
    border-radius: 0;
    background-color: var(--panel);
    border: 1px solid var(--line);
    color: var(--ink);
    font-family: UIFont, Archivo, sans-serif;
    box-shadow: 0 6px 24px oklch(0 0 0 / 0.45);
    padding: 10px 12px;
    gap: 10px;
}
.zui-toast.zui-toast .zui-toast__close {
    display: none;
}
.zui-toast.zui-toast .zui-toast__action {
    border: 1px solid var(--line);
    background-color: var(--dark-3);
    color: var(--ink);
    border-radius: 4px;
    padding: 0 10px;
    height: 26px;
    font-size: 12px;
    font-weight: 700;
}
.zui-toast.zui-toast .zui-toast__action:hover {
    background-color: var(--line);
}

/* ============ Resize grips (client-side decorations) ============ */
.grip {
    position: absolute;
    z-index: 100;
}
.grip--n {
    top: 0;
    left: 6px;
    right: 6px;
    height: 5px;
}
.grip--s {
    bottom: 0;
    left: 6px;
    right: 6px;
    height: 5px;
}
.grip--w {
    left: 0;
    top: 6px;
    bottom: 6px;
    width: 5px;
}
.grip--e {
    right: 0;
    top: 6px;
    bottom: 6px;
    width: 5px;
}
.grip--nw {
    top: 0;
    left: 0;
    width: 10px;
    height: 10px;
}
.grip--ne {
    top: 0;
    right: 0;
    width: 10px;
    height: 10px;
}
.grip--sw {
    bottom: 0;
    left: 0;
    width: 10px;
    height: 10px;
}
.grip--se {
    bottom: 0;
    right: 0;
    width: 10px;
    height: 10px;
}

@media (max-width: 1020px) {
    .rowb-status {
        width: 230px;
        flex: 0 1 230px;
    }
}

/* Pressing answers with a shade, not a scale: glyphs must not be scaled.
   Last in the sheet, so it wins over the hover rules above. */
.btn:active,
.btn-ghost-dark:active,
.rec-stop-btn:active,
.pin-btn:active,
.row-remove-btn:active {
    background-color: var(--line);
}
.btn-dark:active,
.btn-sync:active,
.watch-row-btn:active {
    background-color: oklch(0.424 0.199 265.6);
    border-color: oklch(0.424 0.199 265.6);
}
"####
);
