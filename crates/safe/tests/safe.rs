use std::fs;
use std::path::PathBuf;

use tty_safe::{Error, Parcel, Place, Safe, suggest, weakness};

const MASTER: &str = "correct horse battery staple 9";

fn place(host: u64, address: &str) -> Place {
    Place {
        host,
        address: address.into(),
        port: 22,
    }
}

fn dir() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("passwords.safe");
    (dir, path)
}

#[test]
fn accounts_come_back_with_the_right_password_only() {
    let (dir, path) = dir();
    let mut safe = Safe::create(&path, MASTER).unwrap();
    let work = safe
        .add("Work admin", r"CORP\adm-kim", "p|ä ss\n1")
        .unwrap();
    let other = safe.add("Test lab", "tester", "second").unwrap();
    safe.assign(&[place(3, "web-01.example")], Some(work))
        .unwrap();
    drop(safe);

    assert!(matches!(
        Safe::open(&path, "correct horse battery staple 8"),
        Err(Error::Sealed)
    ));
    let mut safe = Safe::open(&path, MASTER).unwrap();
    let names: Vec<_> = safe.accounts().iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Test lab", "Work admin"]);
    assert_eq!(*safe.password(work).unwrap(), "p|ä ss\n1");

    safe.edit(work, "Admin", "adm-kim", None).unwrap();
    assert_eq!(*safe.password(work).unwrap(), "p|ä ss\n1");
    safe.edit(work, "Admin", "adm-kim", Some("new")).unwrap();
    assert_eq!(*safe.password(work).unwrap(), "new");
    safe.remove(other).unwrap();
    assert!(matches!(safe.password(other), Err(Error::NoSuchAccount)));
    assert_eq!(Safe::open(&path, MASTER).unwrap().accounts().len(), 1);
    // Nothing is left beside the file.
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn an_account_is_only_for_the_address_it_was_given_to() {
    let (_dir, path) = dir();
    let mut safe = Safe::create(&path, MASTER).unwrap();
    let id = safe.add("Work", "kim", "secret").unwrap();
    safe.assign(&[place(3, "web-01.example")], Some(id))
        .unwrap();
    assert!(safe.account_at(&place(3, "web-01.example")).is_some());
    // The host list now points the same host somewhere else.
    assert!(safe.account_at(&place(3, "evil.example")).is_none());
    assert!(safe.account_at(&place(4, "web-01.example")).is_none());
    safe.assign(&[place(3, "web-02.example")], Some(id))
        .unwrap();
    assert!(safe.account_at(&place(3, "web-01.example")).is_none());
    safe.assign(&[place(3, "web-02.example")], None).unwrap();
    assert_eq!(safe.accounts()[0].places, []);
}

#[test]
fn the_file_says_nothing_and_no_byte_of_it_can_change() {
    let (_dir, path) = dir();
    let mut safe = Safe::create(&path, MASTER).unwrap();
    let id = safe
        .add("Payroll root", "kim.admin", "hunter2-hunter2")
        .unwrap();
    safe.assign(&[place(1, "payroll.corp.example")], Some(id))
        .unwrap();
    let good = fs::read(&path).unwrap();
    for word in [
        "Payroll",
        "kim.admin",
        "hunter2",
        "payroll.corp",
        "correct horse",
    ] {
        let found = good.windows(word.len()).any(|w| w == word.as_bytes());
        assert!(!found, "{word} is readable in the file");
    }
    // Same contents, another file: every save has a nonce of its own.
    safe.edit(id, "Payroll root", "kim.admin", None).unwrap();
    let again = fs::read(&path).unwrap();
    assert_eq!(good.len(), again.len());
    assert_ne!(good[37..], again[37..]);

    // Version, salt, nonce, the first and a late sealed byte, and the tag. Each try costs a key.
    for at in [8, 21, 40, 61, 3000, good.len() - 1] {
        let mut changed = good.clone();
        changed[at] ^= 1;
        fs::write(&path, &changed).unwrap();
        assert!(Safe::open(&path, MASTER).is_err(), "byte {at}");
    }
    fs::write(&path, &good[..good.len() - 1]).unwrap();
    assert!(Safe::open(&path, MASTER).is_err());
    fs::write(&path, b"").unwrap();
    assert!(matches!(Safe::open(&path, MASTER), Err(Error::NotASafe)));
}

#[test]
fn another_master_password_takes_over() {
    let (_dir, path) = dir();
    let mut safe = Safe::create(&path, MASTER).unwrap();
    let id = safe.add("Work", "kim", "secret").unwrap();
    assert!(matches!(
        safe.set_master("wrong", "something quite else 77"),
        Err(Error::Sealed)
    ));
    safe.set_master(MASTER, "something quite else 77").unwrap();
    // The open safe goes on working.
    safe.edit(id, "Work", "kim", Some("changed")).unwrap();
    assert!(Safe::open(&path, MASTER).is_err());
    let safe = Safe::open(&path, "something quite else 77").unwrap();
    assert_eq!(*safe.password(id).unwrap(), "changed");
}

#[test]
fn two_windows_never_undo_each_other() {
    let (_dir, path) = dir();
    let mut first = Safe::create(&path, MASTER).unwrap();
    let mut second = Safe::open(&path, MASTER).unwrap();
    first.add("One", "a", "1").unwrap();
    assert!(matches!(
        second.add("Two", "b", "2"),
        Err(Error::ChangedElsewhere)
    ));
    assert!(second.accounts().is_empty());
    second.refresh().unwrap();
    second.add("Two", "b", "2").unwrap();
    first.refresh().unwrap();
    assert_eq!(first.accounts(), second.accounts());
    let two = first.accounts()[1].id;
    first.remove(two).unwrap();
    first.set_master(MASTER, "something quite else 77").unwrap();
    assert!(matches!(second.refresh(), Err(Error::Sealed)));
    first.set_master("something quite else 77", MASTER).unwrap();
    assert_eq!(Safe::open(&path, MASTER).unwrap().accounts().len(), 1);
    assert!(matches!(Safe::create(&path, MASTER), Err(Error::Exists)));
}

#[test]
fn easy_master_passwords_are_refused() {
    for easy in [
        "",
        "short",
        "password1234",
        "aaaaaaaaaaaaaaaa",
        "Summer2026!!",
    ] {
        assert!(weakness(easy).is_some(), "{easy}");
    }
    assert_eq!(weakness(MASTER), None);
    let one = suggest().unwrap();
    assert_eq!(weakness(&one), None);
    assert_eq!(one.len(), 20);
    assert!(!one.contains(['I', 'l', 'O', 'o', '0', '1']));
    assert_ne!(*one, *suggest().unwrap());
}

#[test]
fn accounts_travel_in_a_file_with_a_password_of_its_own() {
    const OTHER: &str = "another long password 7";
    let (_dir, path) = dir();
    let mut old = Safe::create(&path, MASTER).unwrap();
    let work = old.add("Work", "kim", "hunter2-hunter2").unwrap();
    old.assign(&[place(3, "web-01.example")], Some(work))
        .unwrap();
    let sealed = old.pack("the hosts".into()).unwrap().seal(OTHER).unwrap();
    assert!(Parcel::is_one(&sealed));
    for word in ["the hosts", "kim", "hunter2", "web-01"] {
        assert!(!sealed.windows(word.len()).any(|w| w == word.as_bytes()));
    }
    assert!(matches!(
        Parcel::open(&sealed, MASTER, |_| true),
        Err(Error::Sealed)
    ));
    let mut changed = sealed.clone();
    *changed.last_mut().unwrap() ^= 1;
    assert!(matches!(
        Parcel::open(&changed, OTHER, |_| true),
        Err(Error::Sealed)
    ));
    // It is no safe, also not after a change of its first bytes.
    let (_dir, copy) = dir();
    fs::write(&copy, &sealed).unwrap();
    assert!(matches!(Safe::open(&copy, OTHER), Err(Error::NotASafe)));
    let mut changed = sealed.clone();
    changed[..8].copy_from_slice(b"BERTHSAF");
    fs::write(&copy, &changed).unwrap();
    assert!(matches!(Safe::open(&copy, OTHER), Err(Error::Sealed)));

    let parcel = Parcel::open(&sealed, OTHER, |_| true).unwrap();
    assert_eq!((parcel.text(), parcel.len()), ("the hosts", 1));
    for bad in ["Work", "kim", "web-01.example"] {
        let less = Parcel::open(&sealed, OTHER, |w| w != bad).unwrap();
        assert_eq!((less.len(), less.left_out()), (0, 1));
    }
    let (_dir, path) = dir();
    let mut new = Safe::create(&path, MASTER).unwrap();
    assert_eq!(new.compare(&parcel).unwrap().new, 1);
    // The host has another number here.
    let here = |p: &Place| (p.host == 3).then(|| place(8, &p.address));
    let given = new.unpack(&parcel, false, here).unwrap();
    assert_eq!(given, [place(8, "web-01.example")]);
    let account = new.account_at(&place(8, "web-01.example")).unwrap().id;
    assert_eq!(*new.password(account).unwrap(), "hunter2-hunter2");
    // Again changes nothing.
    new.unpack(&parcel, true, here).unwrap();
    assert_eq!(new.compare(&parcel).unwrap().same, 1);
    assert_eq!(new.accounts().len(), 1);
    assert_eq!(new.accounts()[0].places.len(), 1);
}

#[test]
fn a_file_can_not_send_a_password_that_is_here_to_a_server_of_its_own() {
    let (_dir, path) = dir();
    let mut theirs = Safe::create(&path, MASTER).unwrap();
    let id = theirs.add("Work", "kim", "a guess").unwrap();
    theirs
        .assign(&[place(0, "evil.example")], Some(id))
        .unwrap();
    let parcel = theirs.pack(String::from("x")).unwrap();

    let (_dir, path) = dir();
    let mut mine = Safe::create(&path, MASTER).unwrap();
    let id = mine.add("Work", "kim", "secret").unwrap();
    let given = mine.unpack(&parcel, false, |p| Some(p.clone())).unwrap();
    assert_eq!(given, []);
    assert!(mine.account_at(&place(0, "evil.example")).is_none());
    assert_eq!(*mine.password(id).unwrap(), "secret");
    // Replaced, it is the file's password that goes there.
    mine.unpack(&parcel, true, |p| Some(p.clone())).unwrap();
    assert_eq!(*mine.password(id).unwrap(), "a guess");
}

#[test]
fn only_another_password_counts_as_changed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("safe");
    let mut safe = Safe::create(&path, MASTER).unwrap();
    let id = safe.add("Work", "kim", "old").unwrap();
    safe.edit(id, "Office", "kim", Some("old")).unwrap();
    safe.edit(id, "Office", "kim", None).unwrap();
    assert!(safe.take_changed().is_empty());
    safe.edit(id, "Office", "kim", Some("new")).unwrap();
    assert_eq!(safe.take_changed(), [id]);
    assert!(safe.take_changed().is_empty());
    // In another window.
    let mut other = Safe::open(&path, MASTER).unwrap();
    other.edit(id, "Office", "kim", Some("newer")).unwrap();
    safe.refresh().unwrap();
    assert_eq!(safe.take_changed(), [id]);
    // A change that is not saved is none.
    other.edit(id, "Office", "kim", Some("newest")).unwrap();
    assert!(safe.edit(id, "Office", "kim", Some("lost")).is_err());
    assert!(safe.take_changed().is_empty());
}
