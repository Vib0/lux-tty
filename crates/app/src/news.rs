//! What's new: after an update, a line in the sidebar that opens the release's page in the browser.

use std::path::Path;

use rune::{El, Tx, el, icon, row, text};
use tty_core::Paths;
use tty_lang::{t, tf};
use tty_update::Version;

use crate::icons;
use crate::look::{BODY, Look};
use crate::state::Window;
use crate::view::{icon_button, pressed};

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Whether Lux ran here before. Asked before the window exists, as that may already save something.
pub fn ran_before(paths: Option<&Paths>) -> bool {
    // Every version writes at least one of these in use, also those from before the note.
    paths.is_some_and(|p| {
        [&p.settings, &p.hosts, &p.window, &p.found]
            .iter()
            .any(|file| file.exists())
    })
}

/// Whether the note is due. `read` is the newest version whose note was put away.
fn is_new(read: Option<&str>, ran_before: bool) -> bool {
    let read = read.and_then(|r| Version::parse(r.trim()).ok());
    match (read, Version::parse(VERSION)) {
        (Some(read), Ok(this)) => read < this,
        // 0.1.5 and earlier left no version behind.
        _ => ran_before,
    }
}

/// A failure only means that the note shows again.
fn put_away(file: &Path) {
    let _ = tty_core::write(file, VERSION.as_bytes());
}

impl Window {
    /// Call once, with what [`ran_before`] said.
    pub fn check_news(&mut self, ran_before: bool) {
        let Some(paths) = &self.paths else {
            return;
        };
        let read = std::fs::read_to_string(&paths.news).ok();
        self.news = is_new(read.as_deref(), ran_before);
        // A new installation has nothing to tell.
        if !self.news && read.is_none() {
            put_away(&paths.news);
        }
    }

    pub fn dismiss_news(&mut self) {
        self.news = false;
        if let Some(paths) = &self.paths {
            put_away(&paths.news);
        }
    }

    pub fn show_news(&mut self, tx: &mut Tx) {
        let page = format!("https://github.com/Vib0/lux-tty/releases/tag/v{VERSION}");
        self.dismiss_news();
        self.visit(&page, tx);
    }
}

/// A line in the sidebar, until it is opened or dismissed.
pub fn line(s: &Window, l: &Look) -> Option<El> {
    if !s.news {
        return None;
    }
    let words = tf!("What's new in {version}", version = VERSION);
    let open = row()
        .key("news")
        .h(30.0)
        .grow(1.0)
        .min_w(0.0)
        .px(8.0)
        .gap(9.0)
        .items_center()
        .radius(6.0)
        .hover_fill(l.hover)
        .role("button")
        .label(&words)
        .child(icon(&icons::GITHUB, 14.0).color(l.muted))
        .child(text(words).font(BODY).color(l.text).truncate().grow(1.0))
        .on_press(Window::show_news);
    let dismiss = icon_button(l, "news-dismiss", &icons::CLOSE, t("Dismiss"))
        .on_press(|s: &mut Window, _: &mut Tx| s.dismiss_news());
    let line = row()
        .key("news-line")
        .w_full()
        .px(8.0)
        .pt(5.0)
        .gap(2.0)
        .items_center()
        .child(pressed(open, l.press))
        .child(el().child(dismiss));
    Some(line)
}

#[cfg(test)]
mod tests {
    use rune::{App, AppSpec, Env, Runtime};
    use tty_core::NAME;

    use super::*;
    use crate::state::Link;

    fn window(threads: &tokio::runtime::Runtime, paths: &Paths) -> Runtime<Window> {
        let size = (1180.0, 760.0);
        let app = App::new(AppSpec::without_init(NAME, size, crate::view::view));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let ran = ran_before(Some(paths));
        let mut s = Window::new(link, Some(paths.clone()));
        s.check_news(ran);
        let mut run = app.with_state(s).headless_runtime(size, Env::default());
        (0..30).for_each(|_| _ = run.frame(0.016));
        run
    }

    #[test]
    fn a_new_installation_says_nothing() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::in_dir(dir.path());
        let run = window(&threads, &paths);
        assert!(run.presented("news").is_none());
        assert_eq!(std::fs::read_to_string(&paths.news).unwrap(), VERSION);
    }

    #[test]
    fn an_update_from_before_the_note_shows_it_until_dismissed() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::in_dir(dir.path());
        std::fs::write(&paths.window, "width = 900.0\nheight = 700.0\n").unwrap();
        // Neither a start nor a second one puts it away.
        assert!(window(&threads, &paths).presented("news").is_some());
        let mut run = window(&threads, &paths);
        run.click("news-dismiss");
        (0..30).for_each(|_| _ = run.frame(0.016));
        assert!(run.presented("news").is_none());
        assert!(window(&threads, &paths).presented("news").is_none());
    }

    #[test]
    fn only_a_newer_version_is_news() {
        assert!(is_new(Some("0.0.9\n"), true));
        assert!(!is_new(Some(VERSION), true));
        assert!(!is_new(Some("999.0.0"), true));
        assert!(is_new(Some("nonsense"), true));
        assert!(!is_new(None, false));
    }
}
