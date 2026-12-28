//! Is a master password good enough, and a suggestion for one that is.

use tty_lang::t;
use zeroize::Zeroizing;

use crate::Error;
use crate::file::random;

/// The list of BIP 39 (MIT): 2048 common words, no two with the same first four letters.
const WORDS: &str = include_str!("words.txt");
/// Eleven random bits each.
const COUNT: usize = 6;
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
    (estimate.guesses_log10() < ENOUGH).then_some(t("Too weak. Use several random words"))
}

/// Six random words, 66 bits.
pub fn suggest() -> Result<Zeroizing<String>, Error> {
    let words: Vec<&str> = WORDS.lines().collect();
    debug_assert_eq!(words.len(), 2048);
    let mut out = Zeroizing::new(String::with_capacity(COUNT * 9));
    for at in 0..COUNT {
        if at > 0 {
            out.push('-');
        }
        // 2048 divides 65536, so every word is as likely as any other.
        let pick = u16::from_le_bytes(random()?);
        out.push_str(words[usize::from(pick) % words.len()]);
    }
    Ok(out)
}
