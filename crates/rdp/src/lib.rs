//! Desktops of Windows computers, shown by Windows' own Remote Desktop: the control in
//! `mstscax.dll`, which `mstsc` is a window around.
//!
//! What a server sends is read by a large program that is not Lux's. So it runs in a process of its
//! own, which knows the one password it signs in with and nothing else of Lux: not the safe, not
//! the host list, no other connection. Its window sits inside Lux's. [`Desktop`] is Lux's side of
//! it and [`run`] the other one, which the same program file becomes with [`ARGUMENT`].

mod link;
mod still;
mod wire;

#[cfg(windows)]
mod control;
#[cfg(windows)]
mod window;

pub use link::Desktop;
pub use still::{Still, still};
#[cfg(windows)]
pub use window::run;
pub use wire::{Connect, End, News, Order};

/// Makes the program show a desktop, and nothing else, when it is its only argument.
pub const ARGUMENT: &str = "--remote-desktop";

/// Windows' numbers for how a desktop ends, of those that Lux tells apart.
pub mod codes {
    /// The user or password is wrong.
    pub const WRONG: [u32; 2] = [2055, 2567];
    /// Ended here, by the user there, and by the server. None of them is a mistake.
    pub const USUAL: [u32; 3] = [1, 2, 3];
    /// Nothing answers there: no such name, too slow, no connection.
    pub const AWAY: [u32; 6] = [260, 264, 516, 520, 1288, 1540];
}

/// Whether desktops can be shown on this system.
pub const fn is_here() -> bool {
    cfg!(windows)
}
