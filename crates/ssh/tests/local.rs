//! Files of this computer, in temporary folders.

use std::fs;
use std::path::Path;

use tty_ssh::{Entry, Error, Files, Kind, Progress, RemotePath, Replace};

const NOTHING: &(dyn Fn(Progress) + Send + Sync) = &|_| {};

fn at(path: &Path) -> RemotePath {
    let text = path.to_str().unwrap();
    match cfg!(windows) {
        true => RemotePath::windows(text).unwrap(),
        false => RemotePath::absolute(text).unwrap(),
    }
}

fn names(entries: &[Entry]) -> Vec<&str> {
    entries.iter().map(|e| e.name.as_str()).collect()
}

#[tokio::test]
async fn files_are_listed_made_renamed_and_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let (files, top) = (Files::local(), at(dir.path()));
    files.create_folder(&top.join(b"b")).await.unwrap();
    files.create(&top.join(b"A.txt"), b"one").await.unwrap();
    let list = files.list(&top).await.unwrap();
    assert_eq!(names(&list), ["b", "A.txt"]);
    assert_eq!(
        (list[0].kind, list[1].kind, list[1].size),
        (Kind::Folder, Kind::File, 3)
    );

    // Only other letters, which is the same name on Windows and a Mac.
    files
        .rename(&list[1].path, &top.join(b"a.txt"))
        .await
        .unwrap();
    files.create(&top.join(b"c"), b"").await.unwrap();
    let taken = files.rename(&top.join(b"a.txt"), &top.join(b"c")).await;
    assert!(matches!(taken, Err(Error::Exists(_))));
    assert_eq!(names(&files.list(&top).await.unwrap()), ["b", "a.txt", "c"]);
    assert_eq!(files.kind(&top.join(b"none")).await.unwrap(), None);
    let gone = files.list(&top.join(b"none")).await.unwrap_err();
    assert_eq!(gone.to_string(), "No such file or folder");

    fs::write(dir.path().join("b/inside"), "x").unwrap();
    files
        .remove(vec![top.join(b"b"), top.join(b"c")])
        .await
        .unwrap();
    assert_eq!(names(&files.list(&top).await.unwrap()), ["a.txt"]);
}

#[tokio::test]
async fn a_changed_file_is_not_written_over() {
    let dir = tempfile::tempdir().unwrap();
    let (files, path) = (Files::local(), dir.path().join("a"));
    fs::write(&path, "one").unwrap();
    let (content, stamp) = files.read(&at(&path), 100).await.unwrap();
    assert_eq!(content, b"one");
    let (stamp, copy) = files
        .save(&at(&path), b"three", Some(stamp), false)
        .await
        .unwrap();
    assert_eq!(
        (fs::read(&path).unwrap().as_slice(), copy),
        (&b"three"[..], None)
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);

    fs::write(&path, "someone else").unwrap();
    let saved = files.save(&at(&path), b"mine", Some(stamp), false).await;
    assert!(matches!(saved, Err(Error::Changed)));
    let (_, copy) = files.save(&at(&path), b"mine", None, true).await.unwrap();
    assert_eq!(copy, Some(at(&dir.path().join("a.bak"))));
    assert_eq!(fs::read(dir.path().join("a.bak")).unwrap(), b"someone else");
}

#[tokio::test]
async fn copies_never_end_in_themselves() {
    let dir = tempfile::tempdir().unwrap();
    let (files, top) = (Files::local(), dir.path());
    fs::create_dir_all(top.join("a/b")).unwrap();
    fs::write(top.join("a/x"), "content").unwrap();
    let copy = async |item: &str, to: &str, replace| {
        let (items, to) = ([top.join(item)], at(&top.join(to)));
        files.upload(&items, &to, replace, NOTHING).await
    };
    let error = copy("a", "a/b", Replace::Never).await.unwrap_err();
    assert_eq!(error.to_string(), "A folder can't be copied into itself");
    let error = copy("a/x", "a", Replace::Yes).await.unwrap_err();
    assert_eq!(error.to_string(), "Already in this folder");
    copy("a/x", "a/b", Replace::Never).await.unwrap();
    assert!(matches!(
        copy("a/x", "a/b", Replace::Never).await,
        Err(Error::Exists(_))
    ));

    // The same file under another name.
    fs::remove_file(top.join("a/b/x")).unwrap();
    fs::hard_link(top.join("a/x"), top.join("a/b/x")).unwrap();
    let _ = copy("a/x", "a/b", Replace::Yes).await;
    assert_eq!(fs::read(top.join("a/x")).unwrap(), b"content");
    let large = vec![b'y'; 900_000];
    fs::write(top.join("a/x"), &large).unwrap();
    copy("a/x", "a/b", Replace::Yes).await.unwrap_err();
    assert_eq!(fs::read(top.join("a/x")).unwrap(), large);
    assert_eq!(fs::read_dir(top.join("a/b")).unwrap().count(), 1);

    copy("a", "", Replace::Yes).await.unwrap_err();
    fs::create_dir(top.join("c")).unwrap();
    copy("a", "c", Replace::Never).await.unwrap();
    assert_eq!(fs::read(top.join("c/a/b/x")).unwrap(), large);
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
    #[cfg(target_os = "linux")]
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::time::Duration;

    #[tokio::test]
    async fn links_are_deleted_and_never_followed() {
        let dir = tempfile::tempdir().unwrap();
        let (files, top) = (Files::local(), dir.path());
        fs::create_dir_all(top.join("kept/deep")).unwrap();
        fs::write(top.join("kept/deep/x"), "x").unwrap();
        fs::create_dir_all(top.join("gone/in")).unwrap();
        symlink(top.join("kept"), top.join("gone/in/to")).unwrap();
        symlink(top.join("kept"), top.join("link")).unwrap();
        symlink("nowhere", top.join("broken")).unwrap();
        let list = files.list(&at(top)).await.unwrap();
        let kinds: Vec<_> = list
            .iter()
            .map(|e| (e.name.as_str(), e.kind, e.link))
            .collect();
        let folder = |name, link| (name, Kind::Folder, link);
        let broken = ("broken", Kind::Other, true);
        let all = [
            folder("gone", false),
            folder("kept", false),
            folder("link", true),
            broken,
        ];
        assert_eq!(kinds, all);
        let paths = ["gone", "link", "broken"].map(|n| at(&top.join(n)));
        files.remove(paths.to_vec()).await.unwrap();
        assert_eq!(names(&files.list(&at(top)).await.unwrap()), ["kept"]);
        assert!(top.join("kept/deep/x").exists());
    }

    #[tokio::test]
    async fn saving_keeps_the_file_its_rights_and_its_other_names() {
        let dir = tempfile::tempdir().unwrap();
        let (files, path) = (Files::local(), dir.path().join("run.sh"));
        fs::write(&path, "one").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o750)).unwrap();
        fs::hard_link(&path, dir.path().join("other")).unwrap();
        let before = fs::metadata(&path).unwrap();
        let (_, copy) = files.save(&at(&path), b"two", None, true).await.unwrap();
        let after = fs::metadata(&path).unwrap();
        let of = |m: &fs::Metadata| (m.ino(), m.mode(), m.uid(), m.gid());
        assert_eq!(of(&before), of(&after));
        assert_eq!(fs::read(dir.path().join("other")).unwrap(), b"two");
        let copy = fs::metadata(copy.unwrap().to_string()).unwrap();
        assert_eq!(copy.mode() & 0o7777, 0o750);

        // A copy of a program still is one.
        fs::create_dir(dir.path().join("to")).unwrap();
        let to = at(&dir.path().join("to"));
        files
            .upload(&[path], &to, Replace::Never, NOTHING)
            .await
            .unwrap();
        let copied = fs::metadata(dir.path().join("to/run.sh")).unwrap();
        assert_eq!(copied.mode() & 0o777, 0o750);
    }

    #[tokio::test]
    async fn names_need_not_be_text() {
        let dir = tempfile::tempdir().unwrap();
        let name = OsStr::from_bytes(b"caf\xe9");
        // A Mac's disk refuses them.
        if fs::write(dir.path().join(name), "x").is_err() {
            return;
        }
        let (files, top) = (Files::local(), at(dir.path()));
        let list = files.list(&top).await.unwrap();
        assert_eq!(names(&list), ["caf\u{fffd}"]);
        assert_eq!(files.read(&list[0].path, 9).await.unwrap().0, b"x");
        files.create_folder(&top.join(b"to")).await.unwrap();
        let items = [dir.path().join(name)];
        files
            .upload(&items, &top.join(b"to"), Replace::Never, NOTHING)
            .await
            .unwrap();
        assert!(dir.path().join("to").join(name).exists());
        files.remove(vec![list[0].path.clone()]).await.unwrap();
        assert!(!dir.path().join(name).exists());
    }

    #[tokio::test]
    async fn a_change_within_the_same_second_is_noticed() {
        let dir = tempfile::tempdir().unwrap();
        let (files, path) = (Files::local(), dir.path().join("a"));
        fs::write(&path, "one").unwrap();
        let (_, stamp) = files.read(&at(&path), 9).await.unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
        fs::write(&path, "two").unwrap();
        let saved = files.save(&at(&path), b"mine", Some(stamp), false).await;
        assert!(matches!(saved, Err(Error::Changed)));
    }

    #[tokio::test]
    async fn pipes_are_left_out_of_a_copy() {
        let dir = tempfile::tempdir().unwrap();
        let (files, top) = (Files::local(), dir.path());
        fs::create_dir(top.join("from")).unwrap();
        fs::create_dir(top.join("to")).unwrap();
        fs::write(top.join("from/x"), "x").unwrap();
        run("mkfifo", &["from/pipe"], top);
        let (items, to) = ([top.join("from")], at(&top.join("to")));
        let copy = files.upload(&items, &to, Replace::Never, NOTHING);
        let copied = tokio::time::timeout(Duration::from_secs(10), copy).await;
        let Err(Error::Partly { failed, .. }) = copied.expect("it waits for the pipe") else {
            panic!("it was not said that something was left out");
        };
        assert!(
            failed.len() == 1 && failed[0].0.ends_with("from/pipe"),
            "{failed:?}"
        );
        assert!(top.join("to/from/x").exists());
    }

    #[tokio::test]
    async fn a_folder_that_leads_into_the_source_is_not_filled() {
        let dir = tempfile::tempdir().unwrap();
        let (files, top) = (Files::local(), dir.path());
        fs::create_dir_all(top.join("docs/sub")).unwrap();
        fs::create_dir(top.join("b")).unwrap();
        symlink(top.join("docs/sub"), top.join("b/docs")).unwrap();
        let (items, to) = ([top.join("docs")], at(&top.join("b")));
        let error = files
            .upload(&items, &to, Replace::Yes, NOTHING)
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "A folder can't be copied into itself");
        assert_eq!(fs::read_dir(top.join("docs/sub")).unwrap().count(), 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_copy_is_never_open_to_more_people() {
        let dir = tempfile::tempdir().unwrap();
        let (files, top) = (Files::local(), dir.path().to_owned());
        let mode = |name: &str| fs::metadata(top.join(name)).map(|m| m.mode() & 0o777);
        fs::create_dir(top.join("from")).unwrap();
        fs::create_dir(top.join("to")).unwrap();
        fs::write(top.join("from/key"), vec![1; 60_000_000]).unwrap();
        let rights = |name: &str, mode| {
            fs::set_permissions(top.join(name), fs::Permissions::from_mode(mode)).unwrap();
        };
        rights("from/key", 0o400);
        rights("from", 0o700);
        let (items, to) = ([top.join("from")], at(&top.join("to")));
        let copy = async move { files.upload(&items, &to, Replace::Never, NOTHING).await };
        let copy = tokio::spawn(copy);
        let mut seen = 0;
        while !copy.is_finished() {
            if let Ok(mode) = mode("to/from/key.part") {
                assert_eq!(mode, 0o400);
                seen += 1;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        copy.await.unwrap().unwrap();
        assert!(seen > 0);
        assert_eq!(mode("to/from").unwrap(), 0o700);
        assert_eq!(mode("to/from/key").unwrap(), 0o400);
    }

    fn run(program: &str, args: &[&str], within: &Path) -> bool {
        let mut command = Command::new(program);
        let command = command.args(args).current_dir(within).stderr(Stdio::null());
        command.status().is_ok_and(|s| s.success())
    }

    /// Something mounted on a folder of a test, until it is dropped. Only root may do that.
    #[cfg(target_os = "linux")]
    struct Mount(PathBuf);

    #[cfg(target_os = "linux")]
    impl Mount {
        fn new(how: &[&str], top: &Path, on: &str) -> Option<Mount> {
            let done = run("mount", &[how, &[on]].concat(), top);
            if !done {
                eprintln!("skipped: nothing can be mounted here");
            }
            done.then(|| Mount(top.join(on)))
        }
    }

    #[cfg(target_os = "linux")]
    impl Drop for Mount {
        fn drop(&mut self) {
            run("umount", &[self.0.to_str().unwrap()], Path::new("/"));
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn deleting_stops_at_what_is_mounted() {
        let dir = tempfile::tempdir().unwrap();
        let (files, top) = (Files::local(), dir.path());
        fs::create_dir(top.join("real")).unwrap();
        for how in [&["--bind", "real"][..], &["-t", "tmpfs", "none"]] {
            fs::create_dir_all(top.join("project/a/mnt")).unwrap();
            fs::write(top.join("project/a/x"), "x").unwrap();
            let Some(mount) = Mount::new(how, top, "project/a/mnt") else {
                return;
            };
            let kept = mount.0.join("kept");
            fs::write(&kept, "x").unwrap();
            let Err(Error::Partly { failed, .. }) =
                files.remove(vec![at(&top.join("project"))]).await
            else {
                panic!("it was not said that something stays");
            };
            assert_eq!(failed.len(), 1, "{failed:?}");
            assert!(kept.exists() && !top.join("project/a/x").exists());
            files.remove(vec![at(&mount.0)]).await.unwrap_err();
            files
                .rename(&at(&mount.0), &at(&top.join("new")))
                .await
                .unwrap_err();
            assert!(kept.exists());
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_full_disk_leaves_no_half_file_and_keeps_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        let (files, top) = (Files::local(), dir.path());
        fs::create_dir(top.join("small")).unwrap();
        let large = vec![1; 200_000];
        fs::write(top.join("doc"), &large).unwrap();
        let how = ["-t", "tmpfs", "-o", "size=128k", "none"];
        let Some(disk) = Mount::new(&how, top, "small") else {
            return;
        };
        let count = || fs::read_dir(&disk.0).unwrap().count();
        let (items, to) = ([top.join("doc")], at(&disk.0));
        let error = files
            .upload(&items, &to, Replace::Never, NOTHING)
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "Disk full");
        assert!(!disk.0.join("doc").exists());
        // The unfinished one goes behind that.
        let begin = std::time::Instant::now();
        while count() > 0 {
            assert!(
                begin.elapsed() < Duration::from_secs(5),
                "something is left"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        files.create(&to.join(b"new"), &large).await.unwrap_err();
        assert_eq!(count(), 0);
        fs::write(disk.0.join("a"), "old").unwrap();
        let saved = files.save(&to.join(b"a"), &large, None, false).await;
        assert!(matches!(saved, Err(Error::Unsaved { .. })));
        assert_eq!(
            (fs::read(disk.0.join("a")).unwrap().as_slice(), count()),
            (&b"old"[..], 1)
        );
    }

    /// `/dev/full` takes a file and none of its content, as a full disk does.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn what_fails_says_why() {
        let full = RemotePath::absolute("/dev/full").unwrap();
        let files = Files::local();
        assert_eq!(files.kind(&full).await.unwrap(), Some(Kind::Other));
        let missing = RemotePath::absolute("/proc/new").unwrap();
        assert!(files.create(&missing, b"x").await.is_err());
    }
}
