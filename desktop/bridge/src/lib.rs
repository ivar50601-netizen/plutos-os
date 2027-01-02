//! The typed bridge: the only way Pikko's web surfaces (menu bar, dock,
//! control centre, command bar…) can ask the shell host for anything.
//!
//! It is a security boundary. A message is at most [`MAX_MESSAGE_BYTES`],
//! decodes into a Rust enum with unknown fields rejected, and is checked
//! against the sending surface's permission list. No call runs a command,
//! opens an arbitrary path or reaches the network, and no call carries a
//! secret: secrets are typed into native fields, never into web code.
//!
//! TypeScript types are generated with ts-rs into `desktop/ui/src/gen/` by
//! `cargo test -p pikko-bridge`, and committed; `bridge/run-tests.sh` fails if
//! the committed copy is stale. ts-rs resolves `export_to` against its export
//! base, `./bindings` under this crate, hence `"../../ui/src/gen/"`.

mod call;
mod decode;
mod event;
mod home;
mod surface;
mod teach;

pub use call::{
    AccessSetting, AiPlaces, Call, CaptureMode, Envelope, GreeterPowerAction, NativeSlot,
    PlugChoice, PowerAction, Rect, ResultAction, RingAnswer, SearchMode, ShellTarget, Side,
    ToastChoice, WindowAction,
};
pub use decode::{BridgeError, MAX_MESSAGE_BYTES, decode};
pub use event::{
    AccessView, AgentCard, AppGridItem, AppGroup, AppKind, BackgroundView, BatteryView, BinItem,
    BringState, BringView, BundleChoice, ClipKind, ClipView, DEFAULT_APPROVE_LABEL, DockApp, Event,
    FirstPlugView, FirstRunStep, FirstRunView, GreeterAuth, GreeterState, IndicatorKind,
    IndicatorView, KeyboardLayoutView, LockAuthState, LockCard, MediaAction, MediaState, MediaView,
    MenuGroup, MenuItem, MissedView, MovedItem, NetworkKind, NotificationAction, NotificationView,
    OpenWithApp, OsdKind, PapReadingView, PowerView, Reply, ResultGroup, ResultItem, ResultKind,
    RingKind, RingView, RingingView, SleptCardView, SleptKind, SnippetView, SoundOutput, SpaceTile,
    SpaceWindow, TextScale, TierGroup, TierKind, TimelineEntry, TrayMenuRow, TrayView, UserTile,
    WallpaperScreen, WhereTs, WifiNet, WifiView, WindowView,
};
pub use home::{
    HomeAssistantMode, HomeChange, HomeClockAct, HomeClockRow, HomeConflict, HomeDay, HomeFile,
    HomeJob, HomeJobAct, HomeJobEventKind, HomeJobSpec, HomeJobState, HomeLineState,
    HomeOfferAnswer, HomeOfferKind, HomeOpenWith, HomeReview, HomeReviewAsk, HomeReviewLine,
    HomeReviewState, HomeSchedule, HomeScope,
};
pub use pikko_syscore::canned::CannedAsk;
pub use surface::{Namespace, Surface, allowed, pap_surface_name};
pub use teach::{TeachKind, TeachMark, TeachRect};
