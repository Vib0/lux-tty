//! What the app remembers: hosts in folders, and settings. Passwords are never part of it.

mod found;
mod hosts;
pub mod import;
mod open;
mod order;
mod settings;
pub mod setup;
mod store;
mod tags;
mod theme;
pub mod usage;
mod written;

include!("name.rs");

use found::clean;
pub use found::{
    Finds, Found, Guest, GuestKind, LOOK, LOOK_AS_ROOT, LOOK_AT_SESSIONS, Lxc, Mux, MuxSession,
    Sessions, hides, hides_at_sign_in, look_without, read_look, read_sessions,
};
pub use hosts::{
    ContainerStart, DataBits, FlowControl, Forward, Host, HostId, Library, Parity, Protocol,
    ReceiveNewline, SendNewline, SerialSettings, StopBits, TreeRow, Tunnel, is_here,
};
pub use import::is_elsewhere;
pub use open::{OpenPart, OpenTab, OpenTabs};
pub use order::{Item, Spot};
pub use settings::{
    Accent, Appearance, Blur, EditorKeys, FileSort, Glass, Grays, ImageArea, ImageFit,
    LanguageChoice, LocalSession, Settings,
};
pub use store::{Paths, Shared, StoreError, load, save, write, write_secret};
pub use tags::{Tag, TagColor, clean_tag};
pub use theme::{
    Theme, bad_theme_name, contrast, delete_theme, load_themes, luminance, mix, read_theme,
    save_theme,
};
pub use usage::Usage;
