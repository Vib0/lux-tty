//! The app: terminals, files and remote desktops in one window.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

mod actions;
mod alt_tab;
mod arguments;
mod arrange;
mod attached;
mod background;
mod below;
mod boxes;
mod cheatsheet;
mod checks;
mod confirms;
#[cfg(feature = "demo")]
mod demo;
mod desktop;
mod dialogs;
mod editor;
mod files;
mod find;
mod fonts;
mod guests;
mod here;
mod hostform;
mod hotkeys;
mod icons;
mod identity;
mod imports;
mod keys;
mod language;
mod layout;
mod links;
mod logos;
mod look;
#[cfg(target_os = "macos")]
mod mac;
mod mark;
mod menus;
mod moving;
mod nano;
mod news;
mod offer;
mod outside;
mod pace;
mod palette;
mod pane;
mod peek;
mod picker;
mod picks;
mod place;
mod ports;
mod prompts;
mod rdp;
mod replace;
mod root;
mod safe;
mod saved;
mod sessions;
mod settings;
mod setup;
mod shells;
mod sidebar;
mod signin;
mod size;
mod start;
mod state;
mod tags;
mod term;
mod themes;
mod together;
mod update;
mod usage;
mod versions;
mod view;
mod vim;
mod visits;

use rune::{App, AppSpec, CloseResponse, Titlebar};
use tty_core::{NAME, Paths, Settings};

use crate::actions::Action;
use crate::state::{Link, Window};

const FONTS: &[&[u8]] = &[
    include_bytes!("../assets/Inter-Regular.ttf"),
    include_bytes!("../assets/Inter-Medium.ttf"),
    include_bytes!("../assets/Inter-SemiBold.ttf"),
    include_bytes!("../assets/JetBrainsMono-Regular.ttf"),
    include_bytes!("../assets/JetBrainsMono-Bold.ttf"),
    include_bytes!("../assets/JetBrainsMono-Italic.ttf"),
    include_bytes!("../assets/JetBrainsMono-BoldItalic.ttf"),
    include_bytes!("../assets/SymbolsNerdFont-Regular.ttf"),
];

fn app(runtime: tokio::runtime::Handle, paths: Option<Paths>) -> App<Window> {
    // The first frame already needs the chosen font. The rest of the settings are read later, and
    // a file that can't be read is reported then.
    let settings = paths.as_ref().map(|p| tty_core::load(&p.settings));
    let settings: Settings = settings.and_then(Result::ok).unwrap_or_default();
    language::find_system();
    language::settle(settings.language);
    let mono = fonts::terminal(&settings.font).leak();
    let saved = size::Size::saved(paths.as_ref());
    let opening = saved.size(size::SMALLEST).unwrap_or(size::USUAL);
    let spec = AppSpec {
        min_size: Some(size::SMALLEST),
        fonts: FONTS,
        families: (fonts::INTERFACE, mono),
        #[cfg(feature = "demo")]
        scenes: demo::SCENES,
        ..AppSpec::without_init(NAME, opening, view::view)
    };
    let app = App::new(spec);
    let link = Link {
        app: app.handle(),
        runtime,
    };
    let caught = link.app.clone();
    let listening = tty_capture::listen(move |event| {
        caught.update(move |s, _| s.caught_key(event));
    });
    let ran_before = news::ran_before(paths.as_ref());
    // Read before the window opens, so it opens in the right colours.
    let mut window = Window::new(link, paths);
    if tty_capture::is_here() && !listening {
        window.say(tty_lang::t("Alt+Tab capture could not start"));
    }
    window.size = size::Size::opened_with(saved);
    window.watch_updates();
    window.check_news(ran_before);
    window.open_remembered();
    window.check_hosts();
    window.sweep_copies();
    // Example pictures have arguments of their own.
    if !cfg!(feature = "demo") {
        let wanted = arguments::read(start::arguments());
        window
            .link
            .app
            .update(move |s, tx| s.open_wanted(wanted, tx));
    }
    let appearance = window.settings.appearance;
    let (transparent, backdrop) = themes::frame(&window.settings);
    #[cfg(target_os = "macos")]
    let own = window.settings.hotkeys.clone();
    let app = app.init(move || window);
    #[cfg(target_os = "macos")]
    let app = mac::menus(app, &own);
    // The window's own icon, which Alt+Tab shows: the one in the program, by the number
    // `build.rs` gives it.
    #[cfg(windows)]
    rune::set_app_icon_resource(1);
    // The name of the desktop entry, where Linux finds the icon.
    #[cfg(target_os = "linux")]
    let app = app.app_id("lux-tty");
    #[cfg(target_os = "linux")]
    let app = app
        .on_modifiers(|s, mods, _| s.linux_capture_modifiers(mods))
        .on_key_up_capture(|s, event, _| s.linux_capture_key_up(event));
    app.titlebar(Titlebar::new(look::BAR).own_frame(true))
        .color_scheme(themes::scheme(appearance))
        .transparent(transparent)
        .window_backdrop(backdrop)
        .on_ime(|s, ime, _| s.ime(ime))
        .on_focus(|s, front, _| s.note_window_focus(front))
        .on_key_capture(|s, event, tx| {
            s.safe.touch();
            let busy = s.dialog.is_some() || !s.questions.is_empty();
            if s.takes_hotkey() {
                s.press_hotkey(event, tx);
                return true;
            }
            #[cfg(target_os = "linux")]
            if s.linux_capture_key(event, tx.key_repeat(), tx.key_modifier_state().alt_graph()) {
                return true;
            }
            match hotkeys::action(&s.settings.hotkeys, event, keys::MAC) {
                // A compositor may reserve this chord; when delivered, toggle only once.
                #[cfg(target_os = "linux")]
                Some(Action::CaptureKeys) if !busy && !tx.key_modifier_state().alt_graph() => {
                    if !tx.key_repeat() {
                        s.act(Action::CaptureKeys, tx);
                    }
                    true
                }
                #[cfg(target_os = "linux")]
                Some(Action::CaptureKeys) => false,
                Some(Action::Bigger | Action::Smaller | Action::NormalSize | Action::Settings)
                    if !busy && s.is_for_desktop(event) =>
                {
                    false
                }
                Some(action) if !busy && keys::MAC && !s.takes_on_mac(action) => false,
                Some(action) if !busy => {
                    s.act(action, tx);
                    true
                }
                _ => false,
            }
        })
        .maximized(saved.maximized)
        .on_window_geometry(Window::window_changed)
        .on_placement(Window::window_placed)
        .on_quit(|s, _| {
            s.drop_copies();
            s.remember_size();
            s.remember_at_end();
        })
        .on_open_failed(|_, error, _| start::failed(error))
        // Rune also closes a window that it can no longer draw, and says so only here.
        .on_close(|s, _| {
            if let Some(error) = s.link.app.window_error() {
                s.remember_at_end();
                start::failed(&error);
            }
        })
        .on_close_request(|s, tx| match s.may_close(tx) {
            true => CloseResponse::Close,
            false => CloseResponse::Defer,
        })
}

fn main() {
    // The one that asks the desktop for a file dialog. It holds nothing, and stays open to it.
    #[cfg(target_os = "linux")]
    if std::env::args_os().skip(1).eq([picker::helper::ARGUMENT]) {
        return picker::helper::run();
    }
    // Before anything secret is in it.
    tty_safe::shield_process();
    // Lux starts itself again for each remote desktop in a tab. That one does nothing else, and
    // leaves everything of Lux alone.
    #[cfg(windows)]
    if std::env::args_os().skip(1).eq([tty_rdp::ARGUMENT]) {
        tty_lang::set_from_parent();
        return tty_rdp::run();
    }
    // The same for each connection whose graphical programs get an X server of their own.
    #[cfg(target_os = "linux")]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == tty_x11::ARGUMENT)
    {
        return tty_x11::run();
    }
    // An update on a Mac asks the new version before it takes the place of this one.
    #[cfg(target_os = "macos")]
    if std::env::args_os().skip(1).eq(["--version"]) {
        return println!("{}", env!("CARGO_PKG_VERSION"));
    }
    tty_safe::take_all_back();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("the system can start threads");
    start::run(|| app(runtime.handle().clone(), Paths::user()).try_run());
    // A disk in the network that is gone may never answer.
    runtime.shutdown_timeout(std::time::Duration::from_secs(2));
}
