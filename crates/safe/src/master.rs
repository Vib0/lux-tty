//! Is a master password good enough, and a suggestion for one that is.

use tty_lang::t;
use zeroize::Zeroizing;

use crate::Error;
use crate::file::random;

/// Letters, digits and signs, without the ones that look alike: I, l, O, o, 0 and 1.
const SIGNS: &[u8; 64] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz23456789!#%+-=?@";
/// Six random bits each.
const COUNT: usize = 20;
/// Guesses, as a power of ten. Each one takes 256 MiB of memory for its whole time, so even a
/// thousand a second is a lot, and then 10^12 are thirty years.
const ENOUGH: f64 = 12.0;

/// What is wrong with a master password, for the user. Whoever has the file can try as many as
/// they like, so an easy one is not accepted.
pub fn weakness(master: &str) -> Option<&'static str> {
    if master.is_empty() {
        return Some("");
    }
    if master.chars().count() < 12 {
        return Some(t("Use at least 12 characters"));
    }
    let estimate = zxcvbn::zxcvbn(master, &["lux", "safe", "master"]);
    (estimate.guesses_log10() < ENOUGH)
        .then_some(t("Too easy to guess. Use a longer or less common password"))
}

/// Twenty random characters, 120 bits.
pub fn suggest() -> Result<Zeroizing<String>, Error> {
    let bytes = Zeroizing::new(random::<COUNT>()?);
    let mut out = Zeroizing::new(String::with_capacity(COUNT));
    // 64 divides 256, so every character is as likely as any other.
    out.extend(bytes.iter().map(|b| char::from(SIGNS[usize::from(b % 64)])));
    Ok(out)
}
