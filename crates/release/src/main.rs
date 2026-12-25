//! Prepares a new version, and signs it if GitHub can't (`scripts/sign.sh` does it there). The key is made on
//! the owner's PC, where Windows encrypts it for that one account. This program never shows it.
//!
//! ```text
//! tty-release key                     makes the key, and shows its public half
//! tty-release prepare Lux.exe folder  makes the files of a release, but for the signature
//! tty-release sign folder             adds the signature. Or drop the folder on the program
//! tty-release backup file.safe        copies the key to a file with a password you choose
//! tty-release restore file.safe       takes it back, on a new PC
//! ```

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use data_encoding::HEXLOWER;
use ed25519_dalek::{Signer, SigningKey};
use tty_safe::{Safe, Zeroizing};
use tty_update::{Manifest, Version, WINDOWS, digest, message, protect, unprotect};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Names the account in the backup.
const BACKUP: &str = "Update key";

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let done = match words[..] {
        ["key"] => make(),
        ["prepare", program, folder] => {
            prepare(Path::new(program), Path::new(folder)).map(|text| print!("{text}"))
        }
        ["sign", folder] => sign(Path::new(folder)),
        [folder] if Path::new(folder).is_dir() => dropped(Path::new(folder)),
        ["backup", file] => backup(Path::new(file)),
        ["restore", file] => restore(Path::new(file)),
        _ => Err(
            "Use one of: key, prepare <program> <folder>, sign <folder>, backup <file>, \
                  restore <file>"
                .into(),
        ),
    };
    if let Err(e) = done {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

/// Beside the app's own files, but not in their folder, which people copy around.
fn place() -> Result<PathBuf> {
    let data = std::env::var_os("LOCALAPPDATA").ok_or("The signing key is only kept on Windows")?;
    Ok(PathBuf::from(data).join("Lux release").join("update.key"))
}

fn key() -> Result<SigningKey> {
    let sealed = fs::read(place()?).map_err(|e| format!("There is no key on this PC. {e}"))?;
    let seed = unprotect(&sealed)?;
    Ok(SigningKey::from_bytes(seed.as_slice().try_into()?))
}

fn keep(key: &SigningKey) -> Result<()> {
    let path = place()?;
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let seed = Zeroizing::new(key.to_bytes());
    let sealed = protect(seed.as_slice())?;
    // A key that is there is never written over: every installed version trusts only that one.
    let mut file = fs::File::create_new(&path)
        .map_err(|e| format!("{} was not written. {e}", path.display()))?;
    file.write_all(&sealed)?;
    file.sync_all()?;
    show(key);
    Ok(())
}

fn show(key: &SigningKey) {
    println!("{}", HEXLOWER.encode(key.verifying_key().as_bytes()));
}

fn make() -> Result<()> {
    if place()?.exists() {
        show(&key()?);
        return Ok(());
    }
    let mut seed = Zeroizing::new([0; 32]);
    getrandom::fill(seed.as_mut_slice())?;
    keep(&SigningKey::from_bytes(&seed))
}

/// Needs no key, so it can run anywhere.
fn prepare(program: &Path, folder: &Path) -> Result<String> {
    fs::create_dir_all(folder)?;
    let copy = folder.join(WINDOWS.program);
    fs::copy(program, &copy)?;
    let (size, sha256) = digest(&copy)?;
    let version = Version::parse(env!("CARGO_PKG_VERSION"))?;
    let manifest = Manifest {
        version,
        size,
        sha256,
    }
    .to_text();
    fs::write(folder.join(WINDOWS.manifest), &manifest)?;
    Ok(manifest)
}

/// Signs what `prepare` left in a folder, after a look at whether it still fits together.
fn sign(folder: &Path) -> Result<()> {
    let text = fs::read(folder.join(WINDOWS.manifest))?;
    let manifest = Manifest::parse(&text)?;
    if digest(&folder.join(WINDOWS.program))? != (manifest.size, manifest.sha256) {
        return Err(format!(
            "This {} is not the one that update.toml is about",
            WINDOWS.program
        )
        .into());
    }
    let signature = key()?.sign(&message(&WINDOWS, &text));
    fs::write(
        folder.join(WINDOWS.signature),
        HEXLOWER.encode(&signature.to_bytes()),
    )?;
    println!("Version {} is signed.", manifest.version);
    Ok(())
}

/// The window it opened in would close before anyone could read what it says.
fn dropped(folder: &Path) -> Result<()> {
    if let Err(e) = sign(folder) {
        println!("Not signed. {e}");
    }
    println!("Press Enter to close.");
    std::io::stdin().read_line(&mut String::new())?;
    Ok(())
}

fn backup(file: &Path) -> Result<()> {
    let key = key()?;
    let password = Zeroizing::new(rpassword::prompt_password("Password for the backup: ")?);
    if let Some(why) = tty_safe::weakness(&password) {
        return Err(why.into());
    }
    if *password != *Zeroizing::new(rpassword::prompt_password("The same again: ")?) {
        return Err("The two are not the same".into());
    }
    let seed = Zeroizing::new(HEXLOWER.encode(&*Zeroizing::new(key.to_bytes())));
    Safe::create(file, &password)?.add(BACKUP, "", &seed)?;
    println!("Saved. Keep {} away from this PC.", file.display());
    Ok(())
}

fn restore(file: &Path) -> Result<()> {
    let password = Zeroizing::new(rpassword::prompt_password("Password of the backup: ")?);
    let safe = Safe::open(file, &password)?;
    let account = safe.accounts().iter().find(|a| a.name == BACKUP);
    let account = account.ok_or("There is no update key in this file")?;
    let seed = Zeroizing::new(HEXLOWER.decode(safe.password(account.id)?.as_bytes())?);
    keep(&SigningKey::from_bytes(seed.as_slice().try_into()?))
}
