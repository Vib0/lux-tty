//! Made-up content to look at the window with: `tty-app --snap out.png --scene work`.

use rune::PointerPress;
use tty_core::usage::{Disk, Share, Usage};
use tty_core::{Appearance, Blur, Host, ImageArea, Library, Protocol, Tag, TagColor};
use tty_ghostty::{Point, Screen, Select, Terminal};
use tty_safe::Safe;
use tty_session::Shell;
use tty_ssh::{Ask, Entry, Field, Kind, RemotePath, Whose};

use crate::confirms::Sure;
use crate::desktop::Desktop;
use crate::dialogs::Dialog;
use crate::files::FilesPanel;
use crate::layout::PaneId;
use crate::menus::About;
use crate::palette::Palette;
use crate::picks::Selected;
use crate::signin::Question;
use crate::state::{Run, Source, Window};
use crate::tags::TagsForm;
use crate::usage::Monitor;

type Scene = (&'static str, fn(&mut Window));

pub const SCENES: &[Scene] = &[
    ("import", |s| {
        work(s);
        s.dialog = Some(s.import_dialog(moba()));
    }),
    ("import-marks", |s| {
        hosts(s);
        if let Dialog::Confirm(confirm) = s.import_dialog(moba())
            && let Sure::Import(hosts) = confirm.sure
        {
            for host in hosts {
                s.library.bring(host);
            }
        }
        let backup = s.library.by_title("backup").map(|h| h.id);
        s.sidebar.card.shown = backup.map(|id| (id, [260.0, 330.0]));
    }),
    ("import-edit", |s| {
        work(s);
        let hosts = moba().hosts.into_iter().map(|mut host| {
            host.import_notes = vec![format!("Key file not found: {}", host.key_file)];
            host
        });
        s.dialog = hosts
            .filter(|h| h.name == "backup")
            .map(Dialog::for_host)
            .next();
    }),
    ("readme-files", |s| {
        work(s);
        calm(s);
    }),
    ("readme-editor", |s| {
        site_editor(s, "Default dark");
        s.settings.sidebar_open = false;
    }),
    ("readme-image", |s| {
        s.settings.background_area = ImageArea::Window;
        s.settings.background_blur = Blur::Light;
        dawn(s);
        one(s);
        let shown: String = REQUESTS.lines().take(6).map(|l| format!("{l}\n")).collect();
        let shown = screen(s, 70, 40, &shown, None);
        s.panes.clear();
        s.tabs.clear();
        s.open_picture(remote(s, "web-01"), shown, None);
    }),
    ("readme-light", |s| {
        wear(s, "Catppuccin Latte");
        one(s);
    }),
    ("readme-theme", |s| {
        wear(s, "Nord");
        one(s);
    }),
    ("readme-sessions", sessions),
    ("readme-cover", |s| {
        sessions(s);
        s.panes.clear();
        s.tabs.clear();
        // Its gray is hard to read once a bright scene shows through.
        let log = REQUESTS.replace("\x1b[90m", "\x1b[38;5;247m");
        let shown = screen(s, 70, 40, &log, None);
        s.open_picture(remote(s, "web-01"), shown, None);
    }),
    // The windows of the designs that open the README's recording.
    ("montage-nord", |s| {
        wear(s, "Nord");
        bright(s, REQUESTS);
    }),
    ("montage-nord-files", |s| {
        wear(s, "Nord");
        work(s);
        calm(s);
    }),
    ("montage-gruvbox", |s| {
        wear(s, "Gruvbox Dark");
        // Its bright colours: the others are hard to read where the sky shows through.
        bright(s, &PODS.replace("\x1b[3", "\x1b[9"));
    }),
    ("montage-gruvbox-editor", |s| {
        site_editor(s, "Gruvbox Dark");
        s.settings.sidebar_open = false;
    }),
    ("montage-gruvbox-tiles", |s| {
        site_tiles(s, "Gruvbox Dark");
        s.settings.sidebar_open = false;
        s.tab_room = 500.0;
    }),
    ("montage-light", |s| {
        wear(s, "Ros\u{e9} Pine Dawn");
        one(s);
    }),
    ("montage-light-editor", |s| {
        site_editor(s, "Ros\u{e9} Pine Dawn");
        s.settings.sidebar_open = false;
    }),
    ("montage-image", |s| {
        wear(s, "Tokyo Night");
        s.settings.background_area = ImageArea::Window;
        s.settings.background_blur = Blur::Light;
        aurora(s);
        bright(s, REQUESTS);
    }),
    ("montage-image-files", |s| {
        wear(s, "Tokyo Night");
        work(s);
        calm(s);
        s.settings.sidebar_open = false;
    }),
    ("readme-tiles", |s| {
        site_tiles(s, "Default dark");
        s.settings.sidebar_open = false;
        s.tab_room = 500.0;
    }),
    ("empty", |s| s.library = Library::default()),
    ("start", hosts),
    ("work", work),
    ("work-light", |s| {
        s.dark = false;
        s.settings.appearance = Appearance::Light;
        work(s);
    }),
    ("guests", guests),
    ("guests-light", |s| {
        s.dark = false;
        s.settings.appearance = Appearance::Light;
        guests(s);
    }),
    ("split-light", |s| {
        s.dark = false;
        s.settings.appearance = Appearance::Light;
        split(s);
    }),
    ("prompt-light", |s| {
        s.dark = false;
        s.settings.appearance = Appearance::Light;
        hosts(s);
        let picture = screen(s, 80, 30, PROMPT, None);
        s.open_picture(Source::Local(Shell::at("pwsh")), picture, None);
    }),
    ("htop", |s| busy(s, "Default dark")),
    ("htop-muted", |s| busy(s, "Muted dark")),
    ("theme-nord", |s| themed(s, "Nord")),
    ("theme-mocha", |s| themed(s, "Catppuccin Mocha")),
    ("theme-solarized", |s| themed(s, "Solarized Dark")),
    ("theme-latte", |s| themed(s, "Catppuccin Latte")),
    ("theme-gruvbox-light", |s| themed(s, "Gruvbox Light")),
    ("files", with_files),
    ("files-local", files_local),
    ("files-root", |s| as_root(s, true)),
    ("files-root-shell", |s| as_root(s, false)),
    ("files-root-light", |s| {
        s.dark = false;
        s.settings.appearance = Appearance::Light;
        as_root(s, true);
    }),
    ("files-root-shell-light", |s| {
        s.dark = false;
        s.settings.appearance = Appearance::Light;
        as_root(s, false);
    }),
    ("files-below", files_below),
    ("files-root-below", root_below),
    ("files-lxc-below", lxc_below),
    ("select-menu", select_menu),
    ("select-beside", select_beside),
    ("files-below-folded", |s| {
        files_below(s);
        s.settings.containers_closed = true;
    }),
    ("files-light", |s| {
        s.dark = false;
        s.settings.appearance = Appearance::Light;
        with_files(s);
    }),
    ("files-peek", |s| {
        with_files(s);
        s.show_tab(3, &mut rune::Tx::default());
        s.picture_peek(0, [256.0, 38.0]);
    }),
    ("new", |s| {
        listed(s);
    }),
    ("new-card", |s| {
        listed(s);
        let id = s.library.by_title("web-01").map(|h| h.id);
        s.sidebar
            .card
            .picture(id.unwrap_or_default(), [252.0, 426.0]);
    }),
    ("new-tabs", |s| {
        tabs(s, 10);
    }),
    ("new-light", |s| {
        s.dark = false;
        s.settings.appearance = Appearance::Light;
        tabs(s, 5);
    }),
    ("drag", dragged),
    ("many-tabs", |s| tabs(s, 40)),
    ("long-names", long_names),
    ("container", container),
    ("drag-light", |s| {
        s.dark = false;
        s.settings.appearance = Appearance::Light;
        dragged(s);
    }),
    ("themes", |s| {
        s.palette = Some(Palette::themes(5));
        work(s);
    }),
    ("accent-light", |s| {
        s.dark = false;
        s.settings.appearance = Appearance::Light;
        s.settings.accent = tty_core::Accent::Blue;
        work(s);
        s.dialog = Some(Dialog::Settings);
    }),
    ("grays-neutral", |s| {
        grays(s, tty_core::Grays::Neutral, true)
    }),
    ("grays-cool", |s| grays(s, tty_core::Grays::Cool, true)),
    ("grays-warm", |s| grays(s, tty_core::Grays::Warm, true)),
    ("grays-neutral-light", |s| {
        grays(s, tty_core::Grays::Neutral, false)
    }),
    ("grays-cool-light", |s| {
        grays(s, tty_core::Grays::Cool, false)
    }),
    ("grays-warm-light", |s| {
        grays(s, tty_core::Grays::Warm, false)
    }),
    ("accent-purple", |s| {
        s.settings.accent = tty_core::Accent::Purple;
        work(s);
    }),
    ("accent-nord", |s| {
        s.settings.accent = tty_core::Accent::Orange;
        themed(s, "Nord");
        s.dialog = Some(Dialog::Settings);
    }),
    ("theme-editor", |s| {
        themed(s, "Nord");
        s.picture_theme_editor();
    }),
    ("split", split),
    ("background", |s| background(s, true, Blur::Off, work)),
    ("background-split", |s| {
        background(s, true, Blur::Off, split)
    }),
    ("background-window", |s| {
        s.settings.background_area = ImageArea::Window;
        background(s, true, Blur::Off, split);
    }),
    ("background-light", |s| {
        background(s, false, Blur::Off, work)
    }),
    ("background-blur", |s| {
        background(s, true, Blur::Strong, work)
    }),
    ("background-blur-light", |s| {
        background(s, false, Blur::Light, work)
    }),
    ("background-search", |s| {
        background(s, true, Blur::Off, |s| {
            work(s);
            search(s, "app");
        })
    }),
    ("background-start", |s| {
        background(s, true, Blur::Off, hosts)
    }),
    ("background-settings", |s| {
        background(s, true, Blur::Light, |s| {
            work(s);
            s.dialog = Some(Dialog::Settings);
        })
    }),
    ("page", page),
    ("page-together", |s| {
        page(s);
        s.toggle_together();
    }),
    ("site-editor-dark", |s| site_editor(s, "Default dark")),
    ("site-guests-dark", |s| site_guests(s, "Default dark")),
    ("site-files-dark", |s| {
        wear(s, "Default dark");
        work(s);
        calm(s);
    }),
    ("site-editor-light", |s| site_editor(s, "Default light")),
    ("site-guests-light", |s| site_guests(s, "Default light")),
    ("site-files-light", |s| {
        wear(s, "Default light");
        work(s);
        calm(s);
    }),
    ("site-editor-nord", |s| site_editor(s, "Nord")),
    ("site-guests-nord", |s| site_guests(s, "Nord")),
    ("site-files-nord", |s| {
        wear(s, "Nord");
        work(s);
        calm(s);
    }),
    ("site-editor-mocha", |s| site_editor(s, "Catppuccin Mocha")),
    ("site-guests-mocha", |s| site_guests(s, "Catppuccin Mocha")),
    ("site-files-mocha", |s| {
        wear(s, "Catppuccin Mocha");
        work(s);
        calm(s);
    }),
    ("site-editor-gruvbox", |s| site_editor(s, "Gruvbox Dark")),
    ("site-guests-gruvbox", |s| site_guests(s, "Gruvbox Dark")),
    ("site-files-gruvbox", |s| {
        wear(s, "Gruvbox Dark");
        work(s);
        calm(s);
    }),
    ("site-work", |s| {
        work(s);
        calm(s);
    }),
    ("site-tiles-dark", |s| site_tiles(s, "Default dark")),
    ("site-tiles-light", |s| site_tiles(s, "Default light")),
    ("site-tiles-nord", |s| site_tiles(s, "Nord")),
    ("site-tiles-mocha", |s| site_tiles(s, "Catppuccin Mocha")),
    ("site-tiles-gruvbox", |s| site_tiles(s, "Gruvbox Dark")),
    ("page-light", |s| {
        wear(s, "Default light");
        page(s);
    }),
    ("page-mocha", |s| {
        wear(s, "Catppuccin Mocha");
        page(s);
    }),
    ("page-gruvbox", |s| {
        wear(s, "Gruvbox Dark");
        page(s);
    }),
    ("page-nord", |s| {
        wear(s, "Nord");
        page(s);
    }),
    ("together", |s| {
        split(s);
        s.toggle_together();
    }),
    ("together-eight", eight),
    ("together-light", |s| {
        s.dark = false;
        s.settings.appearance = Appearance::Light;
        eight(s);
    }),
    ("boxes", boxes),
    ("palette", |s| {
        work(s);
        s.palette = Some(Palette::default());
    }),
    ("host", |s| {
        work(s);
        let host = s.library.by_title("db-01").cloned();
        s.dialog = Some(Dialog::for_host(host.unwrap_or_default()));
    }),
    ("host-tags", |s| {
        tags(s);
        let host = s.library.by_title("nas").cloned();
        s.dialog = Some(Dialog::for_host(host.unwrap_or_default()));
    }),
    ("tags", |s| {
        tags(s);
        s.dialog = Some(Dialog::Tags(Box::new(TagsForm::new(&s.library))));
    }),
    ("pinned", |s| {
        work(s);
        s.settings.sidebar_files = false;
        let ids =
            ["bastion", "nas"].map(|t| s.library.by_title(t).map_or(Default::default(), |h| h.id));
        s.library.pin(&ids, true);
    }),
    ("new-tab", |s| {
        work(s);
        s.settings.sidebar_files = false;
        s.open_menu(About::New, PointerPress { x: 900.0, y: 44.0 });
    }),
    ("shell-menu", |s| {
        work(s);
        s.settings.sidebar_files = false;
        let name = "PowerShell".to_owned();
        let at = PointerPress { x: 120.0, y: 160.0 };
        let on = Selected::Shell(name.clone());
        s.line_menu(on, About::Shell(name), at);
    }),
    ("local-shells", |s| {
        work(s);
        s.settings.hidden_shells = vec!["Windows PowerShell".into()];
        s.dialog = Some(Dialog::local_shells());
    }),
    ("first-start", |s| {
        s.library = Library::default();
        s.shells = shells();
    }),
    ("tag-menu", |s| {
        tags(s);
        let id = s.library.by_title("bastion").map(|h| h.id);
        let at = PointerPress { x: 120.0, y: 300.0 };
        s.line_menu(
            Selected::Host(id.unwrap_or_default()),
            About::Host(id.unwrap_or_default()),
            at,
        );
        if let Some(menu) = &mut s.menu {
            menu.tags = true;
        }
    }),
    ("vnc", vnc),
    ("vnc-host", |s| {
        vnc(s);
        let host = s.library.by_title("media-pc").cloned();
        s.dialog = Some(Dialog::for_host(host.unwrap_or_default()));
    }),
    ("vnc-keys", |s| {
        vnc(s);
        let id = s.focused().unwrap_or(PaneId(1));
        s.open_menu(About::Desktop(id), PointerPress { x: 900.0, y: 90.0 });
    }),
    ("settings", |s| {
        work(s);
        s.dialog = Some(Dialog::Settings);
    }),
    ("settings-terminal", |s| {
        work(s);
        s.dialog = Some(Dialog::Settings);
        s.settings_page = crate::settings::Page::Terminal;
    }),
    ("settings-sessions", |s| {
        work(s);
        s.dialog = Some(Dialog::Settings);
        s.settings_page = crate::settings::Page::Sessions;
    }),
    ("settings-hosts", |s| {
        work(s);
        s.dialog = Some(Dialog::Settings);
        s.settings_page = crate::settings::Page::Hosts;
    }),
    ("settings-files", |s| {
        work(s);
        s.dialog = Some(Dialog::Settings);
        s.settings_page = crate::settings::Page::Files;
    }),
    ("hotkeys", |s| {
        work(s);
        s.dialog = Some(Dialog::Hotkeys(Box::default()));
    }),
    ("settings-app", |s| {
        work(s);
        s.dialog = Some(Dialog::Settings);
        s.settings_page = crate::settings::Page::App;
    }),
    ("updates-ready", |s| {
        work(s);
        s.picture_updates(0);
    }),
    ("updates-restart", |s| {
        work(s);
        s.picture_updates(1);
    }),
    ("updates-setting", |s| {
        work(s);
        s.picture_updates(0);
        s.settings_page = crate::settings::Page::App;
        s.dialog = Some(Dialog::Settings);
    }),
    ("search", |s| {
        work(s);
        search(s, "app");
    }),
    ("search-light", |s| {
        s.dark = false;
        s.settings.appearance = Appearance::Light;
        work(s);
        search(s, "app");
    }),
    ("link", |s| {
        links(s);
        s.picture_link(PaneId(1), Point { col: 14, row: 0 });
    }),
    ("link-long", |s| {
        hosts(s);
        let picture = screen(s, 80, 30, &long_link(), None);
        s.open_picture(remote(s, "web-01"), picture, None);
        s.picture_link(PaneId(1), Point { col: 14, row: 0 });
    }),
    ("link-long-hidden", |s| {
        links(s);
        s.dialog = Some(Dialog::hidden_link(&long_link()));
    }),
    ("link-hidden", |s| {
        links(s);
        s.dialog = Some(Dialog::hidden_link("https://b.example/other"));
    }),
    ("setup-export", |s| {
        work(s);
        crate::setup::demo::export(s);
    }),
    ("setup-import", |s| {
        work(s);
        crate::setup::demo::import(s);
    }),
    ("ports", |s| {
        work(s);
        s.picture_ports();
    }),
    ("ports-kept", |s| {
        work(s);
        s.picture_kept_ports();
    }),
    ("commands", |s| {
        work(s);
        let kept = [
            "df -h /var",
            "journalctl -u sshd --since today",
            "sudo dnf check-update",
        ];
        s.settings.commands = kept.map(String::from).to_vec();
        s.palette = Some(Palette::commands());
    }),
    ("host-more", |s| {
        work(s);
        let host = s.library.by_title("db-01").cloned().unwrap_or_default();
        s.dialog = Some(Dialog::for_host(Host {
            start: "sudo -i".into(),
            ..host
        }));
    }),
    ("disks", |s| {
        work(s);
        s.dialog = Some(Dialog::Disks(PaneId(1)));
    }),
    ("paste", |s| {
        work(s);
        let text = "cd /srv/app\ngit pull --ff-only\nsudo systemctl restart app\n";
        s.dialog = Some(Dialog::risky_paste(vec![PaneId(1)], text.into()));
    }),
    ("password", |s| {
        work(s);
        let field = Field {
            label: "Password".into(),
            visible: false,
        };
        let (answer, _) = tokio::sync::oneshot::channel();
        let title = "Sign in to web-01".into();
        let ask = Ask::Secrets {
            title,
            note: String::new(),
            said: None,
            fields: vec![field],
            account: None,
            answer,
        };
        s.questions.push_back(Question::new(PaneId(1), ask));
    }),
    ("sign-in-notice", |s| {
        work(s);
        let (answer, _) = tokio::sync::oneshot::channel();
        let text = "Open the following URL in your browser to login: https://login.example.com/device?user_code=KQXV-7RTM";
        let ask = Ask::Notice {
            title: "Sign in to web-01".into(),
            said: tty_ssh::Said {
                host: "web-01.example.com".into(),
                text: text.into(),
            },
            answer,
        };
        s.questions.push_back(Question::new(PaneId(1), ask));
    }),
    ("sign-in", |s| {
        identities(s);
        ask_password(s);
    }),
    ("sign-in-first", |s| {
        work(s);
        ask_password(s);
    }),
    ("offer", |s| {
        identities(s);
        crate::offer::example(s, "kim", "another");
    }),
    ("offer-first", |s| {
        work(s);
        crate::offer::example(s, "kim", "another");
    }),
    ("offer-desktop", |s| {
        identities(s);
        if let Some(host) = s.library.by_title("web-01").map(|h| h.id)
            && let Some(host) = s.library.host_mut(host)
        {
            host.protocol = Protocol::Rdp;
        }
        crate::offer::example(s, "kim", "another");
    }),
    ("offer-safe", |s| {
        work(s);
        s.dialog = Some(crate::safe::first_one());
    }),
    ("offer-generated", |s| {
        work(s);
        s.dialog = Some(crate::safe::generated_one());
    }),
    ("offer-change", |s| {
        identities(s);
        crate::offer::example(s, "userx", "another");
    }),
    ("offer-use", |s| {
        identities(s);
        crate::offer::example(s, "userx", "second");
    }),
    ("new-key", |s| {
        work(s);
        let (answer, _) = tokio::sync::oneshot::channel();
        s.questions.push_back(Question::new(
            PaneId(1),
            Ask::NewHost {
                host: "web-01.example".into(),
                algorithm: "ssh-ed25519".into(),
                fingerprint: "SHA256:uNiVztksCsDhcc0u9e8BrTZvKdRkUEsNXeM1wGg0Kpk".into(),
                answer,
            },
        ));
    }),
    ("failed", |s| {
        work(s);
        if let Some(pane) = s.panes.get_mut(&PaneId(1)) {
            pane.screen = None;
            pane.files = None;
            pane.run = Run::Failed {
                title: "Host key mismatch: web-01.example".into(),
                detail: "New fingerprint: SHA256:uNiVztksCsDhcc0u9e8BrTZvKdRkUEsNXeM1wGg0Kpk. Server \
                     reinstalled, or the connection is being intercepted. Not connected, no password sent."
                    .into(),
            };
            pane.stranger = Some(crate::state::Stranger {
                host: "web-01.example".into(),
                port: 22,
                file: "known_hosts".into(),
            });
        }
    }),
    ("ended", |s| {
        work(s);
        if let Some(pane) = s.panes.get_mut(&PaneId(1)) {
            pane.run = Run::Ended("The connection was lost".into());
        }
    }),
];

fn grays(s: &mut Window, grays: tty_core::Grays, dark: bool) {
    s.dark = dark;
    s.settings.appearance = match dark {
        true => Appearance::Dark,
        false => Appearance::Light,
    };
    s.settings.grays = grays;
    work(s);
    s.dialog = Some(Dialog::Settings);
}

fn themed(s: &mut Window, name: &str) {
    wear(s, name);
    work(s);
}

fn site_tiles(s: &mut Window, theme: &str) {
    wear(s, theme);
    eight(s);
    calm(s);
    // Four are enough to show it.
    let all: Vec<PaneId> = s.panes.keys().copied().take(4).collect();
    s.panes.retain(|id, _| all.contains(id));
    s.tabs[0].layout = crate::layout::Layout::grid(&all);
    for pane in s.panes.values_mut() {
        pane.pointer.area = Some([tab_room() / 2.0, 300.0]);
    }
    s.tabs[0].focus = all[0];
    s.tabs[0].together = Some(all.iter().copied().collect());
}

/// A config file of a server, open in the editor
fn site_editor(s: &mut Window, theme: &str) {
    wear(s, theme);
    hosts(s);
    calm(s);
    s.tab_room = tab_room();
    let log = screen(s, 70, 40, LOG, None);
    let web = s.open_picture(remote(s, "web-01"), log, None);
    let panel = files(s);
    if let Some(pane) = s.panes.get_mut(&web) {
        pane.files = Some(panel);
        pane.directory = "/srv/app".into();
    }
    for title in ["db-replica", "nas"] {
        let empty = screen(s, 80, 24, "", None);
        s.open_picture(remote(s, title), empty, None);
    }
    let mut tx = rune::Tx::default();
    let conf = "upstream storefront {\n    server 127.0.0.1:8080;\n    keepalive 16;\n}\n\n\
        server {\n    listen 443 ssl;\n    server_name shop.example;\n\n    \
        ssl_certificate     /etc/ssl/shop.example.pem;\n    \
        ssl_certificate_key /etc/ssl/shop.example.key;\n\n    location / {\n        \
        proxy_pass http://storefront;\n        proxy_set_header Host $host;\n    }\n\n    \
        # static files straight from disk\n    location /assets/ {\n        \
        root /srv/app/public;\n        expires 30d;\n    }\n}\n";
    s.picture_file(web, "/etc/nginx/conf.d/shop.conf", conf, &mut tx);
}

/// A Proxmox host with what runs on it, beside three terminals
fn site_guests(s: &mut Window, theme: &str) {
    wear(s, theme);
    guests(s);
    s.tabs.clear();
    s.panes.clear();
    s.tab_room = tab_room();
    calm(s);
    let shown = screen(s, 90, 40, PODS, None);
    s.open_picture(remote(s, "nas"), shown, None);
}

/// No production hosts, so no red frames: the website shows those only where it is about them.
fn calm(s: &mut Window) {
    let marked: Vec<Host> = s
        .library
        .hosts()
        .iter()
        .filter(|h| h.tag == "prod")
        .cloned()
        .collect();
    for mut host in marked {
        host.tag = "".into();
        s.library.put(host);
    }
}

fn wear(s: &mut Window, name: &str) {
    let theme = s.themes.all.iter().find(|t| t.name == name);
    s.dark = theme.is_some_and(tty_core::Theme::is_dark);
    s.settings.appearance = match s.dark {
        true => Appearance::Dark,
        false => Appearance::Light,
    };
    s.settings.dark_theme = name.into();
    s.settings.light_theme = name.into();
}

fn hosts(s: &mut Window) {
    s.library = Library::default();
    let mut add = |folder: &str, name: &str, user: &str, tag: &str, protocol: Protocol| {
        s.library.put(Host {
            name: name.into(),
            folder: folder.into(),
            address: format!("{name}.example"),
            user: user.into(),
            tag: tag.into(),
            protocol,
            ..Host::default()
        });
    };
    let (ssh, rdp, vnc) = (Protocol::Ssh, Protocol::Rdp, Protocol::Vnc);
    add("Work/Web", "web-01", "deploy", "prod", ssh);
    add("Work/Web", "web-02", "deploy", "prod", ssh);
    add("Work/Web", "web-staging", "deploy", "test", ssh);
    add("Work/Databases", "db-01", "postgres", "prod", ssh);
    add("Work/Databases", "db-replica", "postgres", "", ssh);
    add("Work", "office-desktop", "", "", rdp);
    add("Work", "bastion", "ops", "", ssh);
    add("Home", "nas", "me", "home", ssh);
    add("Home", "pi", "me", "home", ssh);
    add("Home", "media-pc", "", "home", vnc);
    s.library.toggle_folder("Work/Databases");
    s.shells = shells();
}

/// As on a PC with two Linux distributions.
fn shells() -> Vec<Shell> {
    let shell = |name: &str, program: &str| Shell {
        name: name.into(),
        ..Shell::at(program)
    };
    vec![
        shell("PowerShell", "pwsh.exe"),
        shell("Windows PowerShell", "powershell.exe"),
        shell("Command Prompt", "cmd.exe"),
        shell("Ubuntu-24.04", "wsl.exe"),
        shell("Debian", "wsl.exe"),
    ]
}

/// Tags of one's own beside two of the first ones.
fn tags(s: &mut Window) {
    work(s);
    let tag = |name: &str, color, production| {
        let name = name.into();
        (
            String::new(),
            Tag {
                name,
                color,
                production,
            },
        )
    };
    let new = [
        tag("prod", TagColor::Red, true),
        tag("test", TagColor::Yellow, false),
        tag("Customer A", TagColor::Teal, true),
        tag("Family", TagColor::Purple, false),
        tag("Old", TagColor::Gray, false),
    ];
    let changed = s.library.change_tags(&new, &["home".into()]);
    debug_assert!(changed.is_ok());
    for (host, tag) in [("bastion", "Customer A"), ("nas", "Family"), ("pi", "Old")] {
        let id = s.library.by_title(host).map(|h| h.id);
        s.library.mark(id.as_slice(), tag);
    }
}

fn screen(s: &Window, cols: u16, rows: u16, text: &str, select: Option<Select>) -> Screen {
    let mut terminal = Terminal::new(cols, rows, &s.look_of_terminals().term).expect("a terminal");
    terminal.write(text.replace('\n', "\r\n").as_bytes());
    if let Some(select) = select {
        terminal.select(select);
    }
    terminal.screen()
}

fn remote(s: &Window, title: &str) -> Source {
    Source::Remote(Box::new(
        s.library.by_title(title).cloned().unwrap_or_default(),
    ))
}

const LOG: &str =
    "\x1b[32mdeploy@web-01\x1b[0m:\x1b[34m/srv/app\x1b[0m$ systemctl status app --no-pager
\x1b[1;32m●\x1b[0m app.service - Storefront
     Loaded: loaded (/etc/systemd/system/app.service; \x1b[1;32menabled\x1b[0m)
     Active: \x1b[1;32mactive (running)\x1b[0m since Tue 2026-12-22 06:14:09 UTC; 1 day 4h ago
   Main PID: 1184 (app)
      Tasks: 23 (limit: 9443)
     Memory: 214.6M
        CPU: 11min 42.318s
     CGroup: /system.slice/app.service
             └─1184 /srv/app/bin/app --listen 127.0.0.1:8080

\x1b[32mdeploy@web-01\x1b[0m:\x1b[34m/srv/app\x1b[0m$ tail -n 6 log/app.log
\x1b[90m10:21:07\x1b[0m \x1b[32mINFO\x1b[0m  GET /cart 200 \x1b[90m12ms\x1b[0m
\x1b[90m10:21:07\x1b[0m \x1b[32mINFO\x1b[0m  GET /api/stock?sku=8814 200 \x1b[90m31ms\x1b[0m
\x1b[90m10:21:09\x1b[0m \x1b[33mWARN\x1b[0m  slow query on \x1b[4morders_by_day\x1b[0m: 812 ms
\x1b[90m10:21:10\x1b[0m \x1b[32mINFO\x1b[0m  POST /checkout 201 \x1b[90m96ms\x1b[0m
\x1b[90m10:21:14\x1b[0m \x1b[31mERROR\x1b[0m mail relay refused the connection, will retry in 30 s
\x1b[90m10:21:15\x1b[0m \x1b[32mINFO\x1b[0m  GET / 200 \x1b[90m9ms\x1b[0m
\x1b[32mdeploy@web-01\x1b[0m:\x1b[34m/srv/app\x1b[0m$ ";

const BOXES: &str = "┌──────────────┬──────────┬─────────┐
│ name         │ state    │   cpu % │
├──────────────┼──────────┼─────────┤
│ app          │ \x1b[32mrunning\x1b[0m  │    12.4 │
│ worker       │ \x1b[33mwaiting\x1b[0m  │     0.3 │
└──────────────┴──────────┴─────────┘
╭─ rounded ─╮  ╔═ double ═╗  ┏━ heavy ━┓
╰───────────╯  ╚══════════╝  ┗━━━━━━━━━┛
▁▂▃▄▅▆▇█ ▏▎▍▌▋▊▉█ ░▒▓█ ▀▄▀▄ ▖▗▘▙▚▛▜▝▞▟
\x1b[44m two \x1b[45m rows \x1b[0m  \x1b[7m inverse \x1b[0m \x1b[1mbold\x1b[0m \x1b[3mitalic\x1b[0m \x1b[4munder\x1b[0m \x1b[9mstrike\x1b[0m
\x1b[44m of  \x1b[45m color\x1b[0m  ünïcödé 日本語 한글 🚀 → λ ≠ == => -> != fi
██████
██████  \x1b[38;5;208m256\x1b[0m \x1b[38;2;200;120;255mtrue colour\x1b[0m";

/// A prompt in the colours of a dark window.
const PROMPT: &str = "-a----  23.12.2026  17:39  251907 .gitconfig  
\x1b[90mgray\x1b[0m \x1b[37mwhite\x1b[0m \x1b[97mbright white\x1b[0m \x1b[93mbright yellow\x1b[0m \x1b[92mbright green\x1b[0m
\x1b[38;2;255;248;240m\u{e0b2}\x1b[48;2;255;248;240m\x1b[38;2;20;24;40m 21:16:52 \x1b[48;2;166;50;60m\x1b[38;2;255;248;240m\u{e0b0} RAM: 72% \x1b[0m\x1b[38;2;166;50;60m\u{e0b0}\x1b[0m
 \x1b[38;2;255;175;215m\u{f07b} home\x1b[0m  \x1b[38;2;0;255;60m\u{f08a}\x1b[0m ";

/// `htop` on a busy machine: it uses most of the sixteen colours.
fn htop() -> String {
    let paint = |code: &str, text: &str| format!("\x1b[{code}m{text}\x1b[0m");
    let bar = |parts: &[(&str, usize)], room: usize, end: &str| {
        let used: usize = parts.iter().map(|p| p.1).sum();
        let bars = parts.iter().map(|(code, n)| paint(code, &"|".repeat(*n)));
        let pad = " ".repeat(room - used - end.len());
        let (open, close) = (paint("1", "["), paint("1", "]"));
        format!(
            "{open}{}{pad}{}{close}",
            bars.collect::<String>(),
            paint("90", end)
        )
    };
    let mut out = String::new();
    for (core, (green, red, load)) in [(3, 2, "5.6%"), (1, 1, "2.5%"), (6, 3, "11.8%")]
        .iter()
        .enumerate()
    {
        let left = bar(&[("32", *green), ("31", *red)], 30, load);
        let right = bar(&[("34", 1), ("32", *red), ("31", *green)], 30, load);
        let (a, b) = (
            paint("36", &format!("{core:>5}")),
            paint("36", &format!("{:>4}", core + 3)),
        );
        out += &format!("{a}{left}{b}{right}\n");
    }
    let memory = bar(
        &[("32", 13), ("35", 1), ("34", 3), ("33", 5)],
        30,
        "18G/31G",
    );
    let tasks = format!(
        "{}{}{}",
        paint("36", "  Tasks: "),
        paint("1;36", "580"),
        paint("36", ", 4 running")
    );
    out += &format!("{}{memory}{tasks}\n", paint("36", "  Mem"));
    let load = format!(
        "{}{} {}",
        paint("36", "  Load average: "),
        paint("1", "0.61"),
        paint("1;36", "0.63")
    );
    let swap = bar(&[("31", 22)], 30, "6.6G/8G");
    out += &format!("{}{swap}{load}\n\n", paint("36", "  Swp"));
    out += &format!(
        " {} {}\n",
        paint("30;42", " Main "),
        paint("30;44", " I/O ")
    );
    let line = |pid: &str, user: &str, size: &str, state: &str, cpu: &str, time: &str| {
        format!("{pid:>7} {user:<9}{size:>6} {state} {cpu:>5} {time:>9} ")
    };
    let head = line("PID", "USER", "RES", "S", "CPU%", "TIME+") + "Command";
    out += &format!("{}\n", paint("30;42", &format!("{head:<76}")));
    let own = line("2619197", "root", "8212", "R", "8.0", "0:02.19") + "htop";
    out += &format!("{}\n", paint("30;46", &format!("{own:<76}")));
    for (pid, user, size, cpu, time, command, thread) in [
        (
            "7238",
            "root",
            "12.1G",
            "4.3",
            "2d09h52m",
            "/usr/bin/kvm -id 116 -name k3s",
            true,
        ),
        (
            "7244",
            "root",
            "12.1G",
            "4.3",
            "2d08h54m",
            "/usr/bin/kvm -id 116 -name k3s",
            true,
        ),
        (
            "1842",
            "root",
            "37980",
            "3.7",
            "5h10:15",
            "pve-firewall",
            false,
        ),
        (
            "7239",
            "root",
            "12.1G",
            "3.1",
            "2d09h30m",
            "/usr/bin/kvm -id 116 -name k3s",
            true,
        ),
        (
            "4265",
            "100000",
            "14148",
            "0.6",
            "1:07.79",
            "/usr/bin/containerd",
            true,
        ),
        (
            "12499",
            "100000",
            "50200",
            "0.6",
            "1:41.40",
            "/usr/bin/dockerd -H fd://",
            true,
        ),
        (
            "14336",
            "100999",
            "5052",
            "0.6",
            "2h12:12",
            "redis-server *:6379",
            false,
        ),
        (
            "2582793",
            "www-data",
            "59260",
            "0.6",
            "0:01.83",
            "pveproxy worker",
            false,
        ),
        ("1", "root", "11944", "0.0", "6:43.94", "/sbin/init", false),
        (
            "642",
            "root",
            "94740",
            "0.0",
            "2:14.42",
            "/usr/lib/systemd/systemd-journald",
            false,
        ),
    ] {
        let user_code = match (user, thread) {
            ("root", false) => "0",
            (_, true) => "35",
            _ => "90",
        };
        let ink = if thread { "32" } else { "0" };
        out += &format!(
            "{pid:>7} {}{} {} {cpu:>5} {} {}\n",
            paint(user_code, &format!("{user:<9}")),
            paint(
                if size.ends_with('G') { "32" } else { "36" },
                &format!("{size:>6}")
            ),
            paint("90", "S"),
            paint("36", &format!("{time:>9}")),
            paint(ink, command),
        );
    }
    for (key, name) in [
        ("F1", "Help"),
        ("F2", "Setup"),
        ("F3", "Search"),
        ("F5", "Tree"),
    ] {
        out += &format!("{key}{}", paint("30;46", &format!("{name:<7}")));
    }
    out += "\n\n";
    let [red, green, yellow] = ["31", "32", "33"];
    out += &format!(
        "$ git status -s   {} {}\n",
        paint(green, "A  new.rs"),
        paint(red, " M old.rs")
    );
    out += &format!(
        "$ ls   {}  {}  notes.txt\n",
        paint("1;34", "projects"),
        paint("1;32", "run.sh")
    );
    out + &format!("{} disk is 92 % full", paint(yellow, "warning:"))
}

fn busy(s: &mut Window, theme: &str) {
    s.settings.dark_theme = theme.into();
    hosts(s);
    let picture = screen(s, 90, 40, &htop(), None);
    let source = remote(s, "nas");
    s.open_picture(source, picture, None);
}

fn files(s: &Window) -> FilesPanel {
    let entry = |name: &str, folder: bool, size: u64| Entry {
        path: RemotePath::absolute(&format!("/srv/app/{name}")).expect("an absolute path"),
        name: name.into(),
        kind: if folder { Kind::Folder } else { Kind::File },
        link: false,
        size,
        modified: None,
        mode: None,
    };
    let mut panel = FilesPanel::picture(
        "/srv/app",
        vec![
            entry("bin", true, 0),
            entry("config", true, 0),
            entry("log", true, 0),
            entry("public", true, 0),
            entry(".env", false, 412),
            entry("app.toml", false, 2_310),
            entry("CHANGELOG.md", false, 48_200),
            entry("release-2026.12.tar.gz", false, 50_331_648),
            entry("README.md", false, 6_120),
        ],
    );
    let task = s
        .link
        .runtime
        .spawn(std::future::pending::<()>())
        .abort_handle();
    panel.picture_transfer("assets-2026.12.zip", task);
    panel
}

fn usage() -> Usage {
    const GB: u64 = 1 << 30;
    let share = |used, total| Share { used, total };
    let disk = |at: &str, device: &str, kind: &str, size, used, files| Disk {
        at: at.into(),
        device: device.into(),
        kind: kind.into(),
        size: size * GB,
        used: used * GB,
        free: (size - used) * GB,
        files,
    };
    let cpu = [
        4, 5, 4, 7, 12, 9, 6, 5, 8, 22, 41, 38, 27, 14, 9, 8, 6, 7, 12, 18, 31, 24, 16, 11,
    ];
    let mut usage = Usage::default();
    usage.cpu = cpu.iter().map(|p| *p as f32 / 100.0).collect();
    usage.cores = 8;
    usage.memory = share(6 * GB + 7 * GB / 10, 16 * GB);
    usage.swap = share(0, 2 * GB);
    usage.load = [0.92, 0.71, 0.64];
    usage.up = 86_400 * 34;
    usage.net = Some([1_340_000.0, 212_000.0]);
    usage.disks = vec![
        disk("/", "/dev/sda2", "ext4", 80, 34, Some(0.12)),
        disk("/boot/efi", "/dev/sda1", "vfat", 1, 0, None),
        disk("/srv", "/dev/sdb1", "xfs", 500, 462, Some(0.31)),
        disk("/var/log", "/dev/sdc1", "ext4", 40, 11, Some(0.84)),
    ];
    usage
}

/// The hosts with what is known about them.
fn listed(s: &mut Window) {
    guests(s);
    let systems = [
        ("web-01", "Debian GNU/Linux", "debian", "13"),
        ("web-02", "Debian GNU/Linux", "debian", "13"),
        ("web-staging", "Ubuntu", "ubuntu", "26.04"),
        ("bastion", "Rocky Linux", "rocky", "10.1"),
        ("pi", "Alpine Linux", "alpine", "3.23"),
    ];
    for (title, name, id, version) in systems {
        let system = format!("NAME=\"{name}\"\nID={id}\nVERSION_ID=\"{version}\"");
        let look = format!("==look 1\n==system\n{system}\n==end 0\n==done\n");
        let host = s.library.by_title(title).cloned();
        if let (Some(host), Some(found)) = (host, tty_core::read_look(&look)) {
            s.finds.put(&host, found, &[]);
        }
    }
    if let Some(id) = s.library.by_title("web-02").map(|h| h.id) {
        s.sidebar.picks.only(Selected::Host(id));
    }
    s.settings.sidebar_files = false;
}

/// The work picture with more tabs, `count` in all.
fn tabs(s: &mut Window, count: usize) {
    work(s);
    let first = s.active;
    let names = ["db-01", "nas", "pi", "web-02", "bastion", "media-pc"];
    for title in names
        .iter()
        .cycle()
        .take(count.saturating_sub(s.roots().len()))
    {
        let empty = screen(s, 80, 24, "", None);
        let source = remote(s, title);
        s.open_picture(source, empty, None);
    }
    s.active = first;
    s.settings.sidebar_files = false;
    if let Some(id) = s.library.by_title("pi").map(|h| h.id) {
        s.sidebar.picks.only(Selected::Host(id));
    }
}

/// Hosts with names that are longer than a tab usually is.
fn long_names(s: &mut Window) {
    work(s);
    s.tabs.truncate(2);
    s.active = 0;
    for (name, address) in [
        ("backup-frankfurt-nas-02", "192.0.2.20"),
        ("monitoring.internal.example.com", "192.0.2.21"),
    ] {
        let host = Host {
            name: name.into(),
            address: address.into(),
            ..Host::default()
        };
        let empty = screen(s, 80, 24, "", None);
        s.open_picture(Source::Remote(Box::new(host)), empty, None);
    }
}

/// Two containers side by side, one with a user of its own.
fn container(s: &mut Window) {
    guests(s);
    s.tabs.clear();
    s.panes.clear();
    s.tab_room = tab_room();
    let Some(host) = s.library.by_title("nas").cloned() else {
        return;
    };
    let guests = s.finds.of(&host).map(|found| found.guests.clone());
    let guests = guests.unwrap_or_default();
    let running = guests.into_iter().filter(|g| g.name != "adguard");
    let titles = ["root@homebridge: ~", "www-data@nextcloud: /var/www"];
    for (at, (guest, title)) in running.zip(titles).enumerate() {
        let prompt = format!("{title}$ ");
        let shown = screen(s, 60, 30, &prompt, None);
        let source = Source::Guest(Box::new(host.clone()), Box::new(guest));
        let id = s.open_picture(source, shown, (at > 0).then_some(true));
        if let Some(pane) = s.panes.get_mut(&id) {
            pane.title = title.into();
        }
    }
}

/// A shell that is root's, with root's files or still the user's.
fn as_root(s: &mut Window, files: bool) {
    work(s);
    s.settings.files_follow_sudo = true;
    if let Some(pane) = s.panes.values_mut().find(|p| p.files.is_some()) {
        pane.place.seen.root = Some(true);
        if let Some(panel) = pane.files.as_mut().filter(|_| files) {
            panel.picture_root();
        }
    }
}

/// A picture is drawn before anything could tell how much room the tabs have.
fn tab_room() -> f32 {
    let size = std::env::args().skip_while(|a| a != "--size").nth(1);
    let width = size.and_then(|size| size.split('x').next()?.parse::<f32>().ok());
    // Without the sidebar and the buttons in the first line.
    width.unwrap_or(1180.0) - 416.0
}

/// Sessions of MobaXterm, some with what can't be taken over.
fn moba() -> tty_core::import::Imported {
    let line = |name: &str, at: u8, command: &str, key: &str| {
        format!(
            "{name}= #109#0%192.0.2.{at}%22%admin%%-1%-1%{command}%%%%0%0%0%{key}%%-1%0%0%0%%1080%%0%0%1#x#0# #-1\n"
        )
    };
    let text = [
        "[Bookmarks]\nSubRep=Imported\nImgNum=41\n".to_owned(),
        line("app-01", 21, "sudo -i", ""),
        line("app-02", 22, "cd /srv/app__PTVIRG__ git status", ""),
        line("backup", 23, "", r"_CurrentDrive_:\keys\backup.ppk"),
        line("monitor", 24, "", ""),
    ];
    tty_core::import::mobaxterm(text.concat().as_bytes())
}

fn work(s: &mut Window) {
    hosts(s);
    s.tab_room = tab_room();
    let select = Select::Range(Point { col: 15, row: 16 }, Point { col: 36, row: 16 });
    let source = remote(s, "web-01");
    let log = screen(s, 70, 40, LOG, Some(select));
    let web = s.open_picture(source, log, None);
    let panel = files(s);
    if let Some(pane) = s.panes.get_mut(&web) {
        pane.files = Some(panel);
        pane.directory = "/srv/app".into();
        pane.monitor = Monitor::picture(usage());
    }
    let source = remote(s, "db-replica");
    let empty = screen(s, 80, 24, "", None);
    s.open_picture(source, empty, None);
    let shell = Source::Local(Shell::at("pwsh"));
    let empty = screen(s, 80, 24, "", None);
    s.open_picture(shell, empty, None);
    let source = remote(s, "nas");
    let empty = screen(s, 80, 24, "", None);
    s.open_picture(source, empty, None);
}

/// An open safe with one user who has two passwords.
fn identities(s: &mut Window) {
    work(s);
    let file = std::env::temp_dir().join(format!("lux-demo-{}.safe", std::process::id()));
    let Ok(mut safe) = Safe::create(&file, "an example 7 words long") else {
        return;
    };
    let made = [
        ("userx, office", "userx", "first", "db-replica"),
        ("userx, plant", "userx", "second", "nas"),
        ("Work admin", "adm-kim", "third", "db-01"),
    ];
    for (name, user, password, host) in made {
        let id = safe.add(name, user, password);
        if let (Ok(id), Some(host)) = (id, s.library.by_title(host)) {
            let _ = safe.assign(&[crate::safe::place(host)], Some(id));
        }
    }
    let _ = std::fs::remove_file(&file);
    s.safe.open_for_test(safe);
}

fn ask_password(s: &mut Window) {
    let Some(host) = s.library.by_title("web-01").cloned() else {
        return;
    };
    let field = Field {
        label: "Password".into(),
        visible: false,
    };
    let (answer, _) = tokio::sync::oneshot::channel();
    let ask = Ask::Secrets {
        title: "Sign in to web-01".into(),
        note: String::new(),
        said: None,
        fields: vec![field],
        account: Some(Box::new(Whose {
            host,
            user: "userx".into(),
        })),
        answer,
    };
    s.questions.push_back(Question::new(PaneId(1), ask));
}

/// A desktop with nothing on it but colours.
fn vnc(s: &mut Window) {
    work(s);
    let host = s.library.by_title("media-pc").cloned().unwrap_or_default();
    let empty = screen(s, 80, 24, "", None);
    let id = s.open_picture(Source::Desktop(Box::new(host)), empty, None);
    let (width, height) = (1280, 800);
    let pixels = (0..width * height).flat_map(|n| {
        let (x, y) = ((n % width) as f32 / 1280.0, (n / width) as f32 / 800.0);
        let part = |from: f32, to: f32, at: f32| (from + (to - from) * at) as u8;
        [
            part(28.0, 120.0, x * y),
            part(40.0, 90.0, y),
            part(72.0, 130.0, x),
            255,
        ]
    });
    if let Some(pane) = s.panes.get_mut(&id) {
        pane.desktop = Some(Box::new(Desktop::picture(width, height, pixels.collect())));
    }
    s.active = s.tabs.len() - 1;
}

fn search(s: &mut Window, needle: &str) {
    let mut terminal = Terminal::new(70, 40, &s.look_of_terminals().term).expect("a terminal");
    terminal.write(LOG.replace('\n', "\r\n").as_bytes());
    terminal.search(needle);
    while terminal.search_on() {}
    terminal.search_step(true);
    let screen = terminal.screen();
    s.show_picture(PaneId(1), screen);
    if let Some(pane) = s.panes.get_mut(&PaneId(1)) {
        pane.find = Some(crate::state::field(needle));
    }
}

/// One with the longest name a server can have.
fn long_link() -> String {
    format!("https://bank.example.{}.b.example/", "a".repeat(222))
}

/// An address in the first row, and one behind other text in the second.
fn links(s: &mut Window) {
    hosts(s);
    let text = "docs: https://a.example/guide for more\n\
                \x1b]8;;https://b.example/other\x07https://a.example/\x1b]8;;\x07\n";
    let picture = screen(s, 80, 30, text, None);
    s.open_picture(remote(s, "web-01"), picture, None);
}

/// One terminal, small, for the pictures of the README.
fn one(s: &mut Window) {
    hosts(s);
    s.library.toggle_folder("Work");
    calm(s);
    s.tab_room = tab_room();
    let picture = screen(s, 70, 40, REQUESTS, None);
    s.open_picture(remote(s, "web-01"), picture, None);
}

/// One terminal of `one`, with a gray that stays readable where something shows through.
fn bright(s: &mut Window, text: &str) {
    hosts(s);
    s.library.toggle_folder("Work");
    calm(s);
    s.tab_room = tab_room();
    let text = text.replace("\x1b[90m", "\x1b[38;5;249m");
    let picture = screen(s, 70, 40, &text, None);
    s.open_picture(remote(s, "web-01"), picture, None);
}

/// Hosts with their systems, and what runs on them.
fn sessions(s: &mut Window) {
    s.library = Library::default();
    for (folder, name) in [
        ("Home", "nas"),
        ("Shop", "web-01"),
        ("Shop", "web-02"),
        ("Shop", "db-01"),
        ("Shop", "build"),
        ("Shop", "mirror"),
    ] {
        s.library.put(Host {
            name: name.into(),
            folder: folder.into(),
            address: format!("{name}.example"),
            user: "deploy".into(),
            ..Host::default()
        });
    }
    let system = |id: &str, name: &str| format!("==system\nNAME=\"{name}\"\nID={id}\n==end 0\n");
    let guest = |id: u32, name: &str| {
        format!(r#"{{"name":"{name}","node":"pve","status":"running","type":"lxc","vmid":{id}}}"#)
    };
    let looks = [
        (
            "nas",
            format!(
                "{}==node\npve\n==end 0\n==proxmox\npve-manager/9.1.6/1\n==end 0\n\
                 ==guests\n[{},{}]\n==end 0\n",
                system("debian", "Debian GNU/Linux"),
                guest(100, "homebridge"),
                guest(102, "nextcloud"),
            ),
        ),
        (
            "web-01",
            format!(
                "{}==docker\na1|storefront|nginx|Up 2 days\nb2|redis|redis|Up 2 days\n==end 0\n\
                 ==tmux\n$0 deploy\n$1 logs\n==end 0\n\
                 ==herdr\n{{\"sessions\":[{{\"name\":\"review\"}}]}}\n==end 0\n",
                system("ubuntu", "Ubuntu")
            ),
        ),
        ("web-02", system("ubuntu", "Ubuntu")),
        ("db-01", system("rhel", "Red Hat Enterprise Linux")),
        ("build", system("fedora", "Fedora Linux")),
        ("mirror", system("arch", "Arch Linux")),
    ];
    for (name, look) in looks {
        let host = s.library.by_title(name).cloned();
        let found = tty_core::read_look(&format!("==look 1\n{look}==done\n"));
        if let (Some(host), Some(mut found)) = (host, found) {
            found.fresh = true;
            s.finds.put(&host, found, &[]);
        }
    }
    s.tab_room = tab_room();
    let shown = screen(s, 70, 40, PODS, None);
    s.open_picture(remote(s, "nas"), shown, None);
}

/// Light hills at dawn, as a background image.
fn dawn(s: &mut Window) {
    let (width, height) = (1600, 1000);
    let mut rgba = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let (x, y) = (x as f32 / width as f32, y as f32 / height as f32);
            let crest = |n: f32| 0.5 + n * 0.13 + (x * (6.0 + n) + n * 2.0).sin() * 0.05;
            let hills = [0xc4bede, 0xa4c4d6, 0x94c2ba, 0x7aaca0];
            let hill = (0..4).rev().find(|n| y > crest(*n as f32));
            let sky = tty_core::mix(0x96c4e8, 0xfcdebc, (y / 0.65).min(1.0));
            let [_, r, g, b] = hill.map_or(sky, |n| hills[n]).to_be_bytes();
            rgba.extend([r, g, b, 255]);
        }
    }
    let image = rune::Pixels::from_rgba(width as u32, height as u32, rgba);
    s.picture_background(&image.to_png().unwrap_or_default());
}

/// Ribbons of light in a night sky, as a background image: nothing with an edge that could pass for a smudge.
fn aurora(s: &mut Window) {
    let (width, height) = (1600, 1000);
    let mut rgba = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let (x, y) = (x as f32 / width as f32, y as f32 / height as f32);
            let mut color = tty_core::mix(0x141a3a, 0x3a2058, y);
            for (at, by, wide, light) in [
                (0.25, 0.10, 0.11, 0x35e0b0),
                (0.55, 0.13, 0.13, 0x4a8cff),
                (0.85, 0.09, 0.14, 0xd860c0),
            ] {
                let ribbon = at + (x * 5.0 + at * 9.0).sin() * by - (x - 0.5) * 0.35;
                let near = (-((y - ribbon) / wide).powi(2)).exp();
                color = tty_core::mix(color, light, near * 0.9);
            }
            let [_, r, g, b] = color.to_be_bytes();
            rgba.extend([r, g, b, 255]);
        }
    }
    let image = rune::Pixels::from_rgba(width as u32, height as u32, rgba);
    s.picture_background(&image.to_png().unwrap_or_default());
}

/// Hills behind hills in the evening, as a background image.
fn background(s: &mut Window, dark: bool, blur: Blur, scene: fn(&mut Window)) {
    let (width, height) = (1600, 1000);
    // From the sky to the nearest hill.
    let colors = match dark {
        true => [0x23355c, 0xe59a6b, 0x8a5f7c, 0x55486f, 0x343559, 0x1a2140],
        false => [0x9cc7e8, 0xfbe3c4, 0xb9cfd6, 0x8fb3b6, 0x5f918d, 0x3c6f68],
    };
    let mut rgba = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let (x, y) = (x as f32 / width as f32, y as f32 / height as f32);
            let hill = |at: usize| {
                let n = at as f32;
                let wave = |f: f32, by: f32| (x * f * (1.0 + n * 0.3) + n * 2.1).sin() * by;
                0.42 + n * 0.13 - wave(5.0, 0.07) - wave(13.0, 0.025) - wave(31.0, 0.008)
            };
            let sky = tty_core::mix(colors[0], colors[1], (y / 0.55).min(1.0));
            let sun = ((x - 0.68).powi(2) * 2.56 + (y - 0.3).powi(2)).sqrt();
            let sky = tty_core::mix(sky, 0xfff3d6, ((0.075 - sun) * 400.0).clamp(0.0, 0.9));
            let color = (0..4).rev().find(|at| y > hill(*at));
            let color = color.map_or(sky, |at| colors[at + 2]);
            let [_, r, g, b] = color.to_be_bytes();
            rgba.extend([r, g, b, 255]);
        }
    }
    s.dark = dark;
    s.settings.appearance = match dark {
        true => Appearance::Dark,
        false => Appearance::Light,
    };
    s.settings.background_blur = blur;
    let image = rune::Pixels::from_rgba(width as u32, height as u32, rgba);
    s.picture_background(&image.to_png().unwrap_or_default());
    scene(s);
}

fn split(s: &mut Window) {
    hosts(s);
    let source = remote(s, "web-01");
    let log = screen(s, 56, 40, LOG, None);
    let first = s.open_picture(source, log, None);
    let source = remote(s, "web-staging");
    let second = screen(
        s,
        56,
        18,
        "\x1b[32mdeploy@web-staging\x1b[0m:\x1b[34m~\x1b[0m$ ",
        None,
    );
    let below = s.open_picture(source, second, Some(true));
    s.tabs[0].focus = below;
    let source = remote(s, "nas");
    let third = screen(s, 56, 18, BOXES, None);
    s.open_picture(source, third, Some(false));
    s.tabs[0].focus = first;
}

const DEPLOY: &str = "\x1b[32mdeploy@web-staging\x1b[0m:\x1b[34m~\x1b[0m$ ./deploy --to staging
\x1b[32m✓\x1b[0m Tests             \x1b[90m41 s\x1b[0m
\x1b[32m✓\x1b[0m Build            \x1b[90m118 s\x1b[0m
\x1b[32m✓\x1b[0m Upload            \x1b[90m 6 s\x1b[0m
\x1b[33m●\x1b[0m Restart app       1 of 3
\x1b[32m━━━━━━━━━━━━━━\x1b[90m━━━━━━━━━━━━━━━━━━━━━━━\x1b[0m 38%
";

const PODS: &str = "\x1b[32mroot@nas\x1b[0m:\x1b[34m~\x1b[0m# pct list
\x1b[1mVMID   Status     Name\x1b[0m
100    \x1b[32mrunning\x1b[0m    homebridge
101    \x1b[33mstopped\x1b[0m    adguard
102    \x1b[32mrunning\x1b[0m    nextcloud
\x1b[32mroot@nas\x1b[0m:\x1b[34m~\x1b[0m# zpool status -x
all pools are healthy
\x1b[32mroot@nas\x1b[0m:\x1b[34m~\x1b[0m# ";

const REQUESTS: &str = "\x1b[32mdeploy@web-01\x1b[0m:\x1b[34m/srv/app\x1b[0m$ tail -f log/app.log
\x1b[90m10:21:07\x1b[0m \x1b[32mINFO\x1b[0m  GET /cart 200 \x1b[90m12ms\x1b[0m
\x1b[90m10:21:07\x1b[0m \x1b[32mINFO\x1b[0m  GET /api/stock?sku=8814 200 \x1b[90m31ms\x1b[0m
\x1b[90m10:21:09\x1b[0m \x1b[33mWARN\x1b[0m  slow query on \x1b[4morders_by_day\x1b[0m
\x1b[90m10:21:10\x1b[0m \x1b[32mINFO\x1b[0m  POST /checkout 201 \x1b[90m96ms\x1b[0m
\x1b[90m10:21:14\x1b[0m \x1b[31mERROR\x1b[0m mail relay refused, again in 30 s
\x1b[90m10:21:15\x1b[0m \x1b[32mINFO\x1b[0m  GET / 200 \x1b[90m9ms\x1b[0m
\x1b[90m10:21:16\x1b[0m \x1b[32mINFO\x1b[0m  GET /search?q=lamp 200 \x1b[90m44ms\x1b[0m
\x1b[90m10:21:18\x1b[0m \x1b[32mINFO\x1b[0m  GET /item/8814 200 \x1b[90m18ms\x1b[0m
\x1b[90m10:21:19\x1b[0m \x1b[32mINFO\x1b[0m  POST /cart 200 \x1b[90m21ms\x1b[0m
\x1b[90m10:21:22\x1b[0m \x1b[33mWARN\x1b[0m  cache is 91% full
\x1b[90m10:21:23\x1b[0m \x1b[32mINFO\x1b[0m  GET /cart 200 \x1b[90m11ms\x1b[0m
\x1b[90m10:21:25\x1b[0m \x1b[32mINFO\x1b[0m  POST /checkout 201 \x1b[90m88ms\x1b[0m
";

/// Three hosts at work side by side, for the README.
fn page(s: &mut Window) {
    hosts(s);
    let picture = screen(s, 50, 40, REQUESTS, None);
    let first = s.open_picture(remote(s, "web-01"), picture, None);
    let picture = screen(s, 50, 18, DEPLOY, None);
    let below = s.open_picture(remote(s, "web-staging"), picture, Some(true));
    s.tabs[0].focus = below;
    let picture = screen(s, 50, 18, PODS, None);
    s.open_picture(remote(s, "nas"), picture, Some(false));
    s.tabs[0].focus = first;
    if let Some(pane) = s.panes.get_mut(&first) {
        pane.monitor = Monitor::picture(usage());
    }
}

/// A server with two open files, one of them not saved, and two servers without any.
fn with_files(s: &mut Window) {
    hosts(s);
    s.tab_room = 700.0;
    let source = remote(s, "web-01");
    let log = screen(s, 70, 40, LOG, None);
    let web = s.open_picture(source, log, None);
    for title in ["db-replica", "nas"] {
        let empty = screen(s, 80, 24, "", None);
        let source = remote(s, title);
        s.open_picture(source, empty, None);
    }
    let mut tx = rune::Tx::default();
    s.picture_file(
        web,
        "/etc/hosts",
        "127.0.0.1 localhost\n10.0.0.5 db-01\n",
        &mut tx,
    );
    let site = "server {\n    listen 80;\n    server_name shop.example;\n    root /srv/app;\n}\n";
    s.picture_file(web, "/etc/nginx/conf.d/shop.conf", site, &mut tx);
    if let Some(id) = s.focused() {
        s.picture_typing(id);
    }
}

/// Typing into seven of eight sessions, one of them on production.
fn eight(s: &mut Window) {
    split(s);
    s.tabs.clear();
    s.panes.clear();
    let hosts = [
        "web-staging",
        "db-replica",
        "nas",
        "pi",
        "bastion",
        "web-01",
        "media-pc",
        "web-02",
    ];
    for name in hosts {
        let prompt = format!("\x1b[32mdeploy@{name}\x1b[0m:\x1b[34m~\x1b[0m$");
        let text = format!(
            "{prompt} uptime\n up 42 days,  load 0.08\n{prompt} df -h /\n/dev/sda1  40G  12G  31% /\n{prompt} "
        );
        let shown = screen(s, 40, 16, &text, None);
        let source = remote(s, name);
        s.open_picture(source, shown, None);
    }
    let all: Vec<PaneId> = s.tabs.iter().map(|t| t.focus).collect();
    s.tabs.truncate(1);
    s.tabs[0].layout = crate::layout::Layout::grid(&all);
    // A picture is drawn before anything could tell how wide they are.
    for pane in s.panes.values_mut() {
        pane.pointer.area = Some([tab_room() / 4.0, 300.0]);
    }
    s.tabs[0].focus = all[0];
    s.tabs[0].together = Some(all.iter().copied().filter(|id| *id != all[3]).collect());
    s.active = 0;
}

/// A second tab, held over the split one.
fn dragged(s: &mut Window) {
    split(s);
    let empty = screen(s, 80, 24, "", None);
    s.open_picture(remote(s, "db-replica"), empty, None);
    s.picture_carry(1, [800.0, 200.0], [926.0, 652.0]);
}

/// A Proxmox host with what runs on it.
fn guests(s: &mut Window) {
    split(s);
    let guest = |id: u32, name: &str, state: &str| {
        format!(r#"{{"name":"{name}","node":"pve","status":"{state}","type":"lxc","vmid":{id}}}"#)
    };
    let all = [
        guest(100, "homebridge", "running"),
        guest(101, "adguard", "stopped"),
        guest(102, "nextcloud", "running"),
    ];
    let look = format!(
        "==look 1\n==node\npve\n==end 0\n==proxmox\npve-manager/9.1.6/1 (running)\n==end 0\n\
         ==guests\n[{}]\n==end 0\n==tmux\n$0 deploy\n$1 logs\n==end 0\n\
         ==herdr\n{{\"sessions\":[{{\"name\":\"review\"}}]}}\n==end 0\n==done\n",
        all.join(",")
    );
    let host = s.library.by_title("nas").cloned();
    if let (Some(host), Some(mut found)) = (host, tty_core::read_look(&look)) {
        found.fresh = true;
        s.finds.put(&host, found, &[]);
    }
}

/// The files of a shell on this computer.
fn files_local(s: &mut Window) {
    hosts(s);
    s.tab_room = 700.0;
    s.settings.sidebar_files = true;
    let printed = "\x1b[32mme@desk\x1b[0m:\x1b[34m~\x1b[0m$ cd projects/shop\r\n\
        \x1b[32mme@desk\x1b[0m:\x1b[34m~/projects/shop\x1b[0m$ git status --short\r\n \
        \x1b[31mM\x1b[0m app.toml\r\n\x1b[31m??\x1b[0m public/banner.svg\r\n\
        \x1b[32mme@desk\x1b[0m:\x1b[34m~/projects/shop\x1b[0m$ ";
    let shown = screen(s, 90, 40, printed, None);
    let id = s.open_picture(Source::Local(Shell::at("bash")), shown, None);
    let folder = "/home/me/projects/shop";
    let entry = |name: &str, kind, size| Entry {
        path: RemotePath::absolute(&format!("{folder}/{name}")).expect("an absolute path"),
        name: name.into(),
        kind,
        link: false,
        size,
        modified: None,
        mode: None,
    };
    let entries = vec![
        entry(".git", Kind::Folder, 0),
        entry("config", Kind::Folder, 0),
        entry("public", Kind::Folder, 0),
        entry("src", Kind::Folder, 0),
        entry(".env", Kind::File, 412),
        entry("app.toml", Kind::File, 2_310),
        entry("CHANGELOG.md", Kind::File, 48_200),
        entry("README.md", Kind::File, 6_120),
    ];
    if let Some(pane) = s.panes.get_mut(&id) {
        pane.files = Some(FilesPanel::picture(folder, entries));
        pane.title = "me@desk: ~/projects/shop".into();
    }
}

/// The files of a host, and below them what runs on it.
fn files_below(s: &mut Window) {
    with_files(s);
    let look = "==look 1\n==system\nNAME=\"Debian GNU/Linux\"\nID=debian\nVERSION_ID=\"13\"\n==end 0\n\
         ==docker\n0123456789ab|shop-db|postgres:18|Up 3 days\n\
         0123456789ac|shop-cache|valkey:9|Up 3 days\n\
         0123456789ad|shop-import|shop/import:2|Exited (0) 2 hours ago\n==end 0\n\
         ==tmux\n$0 deploy\n==end 0\n\
         ==screen\nThere is a screen on:\n\t4711.backup\t(Detached)\n1 Socket in /run/screen/S-deploy.\n==end 0\n\
         ==herdr\n{\"sessions\":[{\"name\":\"review\"}]}\n==end 0\n==done\n";
    let host = s.library.by_title("web-01").cloned();
    if let (Some(host), Some(found)) = (host, tty_core::read_look(look)) {
        s.finds.put(&host, found, &[]);
    }
    s.show_tab(0, &mut rune::Tx::default());
    s.settings.sidebar_files = true;
    let panel = files(s);
    if let Some(pane) = s.focused().and_then(|id| s.panes.get_mut(&id)) {
        pane.files = Some(panel);
        pane.turns = false;
    }
}

/// The same as root, whose containers are there too.
fn root_below(s: &mut Window) {
    files_below(s);
    // So that all containers are in sight.
    s.settings.sessions_closed = true;
    let look = "==look 1\n==podman\n0123456789ba|proxy|caddy:2|Up 6 days\n\
         0123456789bb|metrics|prom/prometheus|Up 6 days\n==end 0\n\
         ==docker\n0123456789ab|shop-db|postgres:18|Up 3 days\n==end 0\n==done\n";
    let host = s.library.by_title("web-01").cloned();
    if let Some(host) = host {
        s.finds.put_root(&host, Some(look));
    }
    let pane = s.focused().and_then(|id| s.panes.get_mut(&id));
    if let Some(panel) = pane.and_then(|p| p.files.as_mut()) {
        panel.picture_root();
    }
}

/// The files of a Proxmox container, and below them what runs in it.
fn lxc_below(s: &mut Window) {
    guests(s);
    s.tabs.clear();
    s.panes.clear();
    s.tab_room = tab_room();
    let look = "==look 1\n==docker\n0123456789ab|cloud-db|postgres:18|Up 3 days\n\
         0123456789ac|cloud-web|nextcloud:32|Up 3 days\n\
         0123456789ad|cloud-cache|valkey:9|Up 3 days\n==end 0\n\
         ==tmux\n$0 sync\n$1 upgrade\n==end 0\n==done\n";
    let Some(host) = s.library.by_title("nas").cloned() else {
        return;
    };
    let lxc = tty_core::Lxc::new("102", "nextcloud");
    if let Some(found) = tty_core::read_look(look) {
        s.finds.put_in(&host, lxc, found, &[]);
    }
    let guests = s.finds.of(&host).map(|found| found.guests.clone());
    let guest = guests.into_iter().flatten().find(|g| g.id() == "102");
    let Some(guest) = guest else { return };
    let shown = screen(s, 90, 40, "root@nextcloud:~# ", None);
    let source = Source::Guest(Box::new(host), Box::new(guest));
    let id = s.open_picture(source, shown, None);
    s.show_tab(0, &mut rune::Tx::default());
    s.settings.sidebar_files = true;
    let panel = files(s);
    if let Some(pane) = s.panes.get_mut(&id) {
        pane.title = "root@nextcloud: ~".into();
        pane.files = Some(panel);
        pane.turns = false;
    }
}

/// Three containers of a host.
fn three_containers(s: &mut Window) -> Vec<crate::guests::GuestId> {
    guests(s);
    s.settings.sidebar_files = false;
    let look = "==look 1\n==system\nNAME=Ubuntu\nID=ubuntu\nVERSION_ID=\"24.04\"\n==end 0\n\
         ==docker\n0123456789a1|shop-web|nginx|Up 2 days\n\
         0123456789a2|shop-db|postgres|Up 2 days\n\
         0123456789a3|shop-cache|valkey|Up 2 days\n==end 0\n==done\n";
    let host = s.library.by_title("web-01").cloned().unwrap_or_default();
    let Some(mut found) = tty_core::read_look(look) else {
        return Vec::new();
    };
    found.fresh = true;
    s.finds.put(&host, found, &[]);
    // So that all of them are in sight.
    let nas = s.library.by_title("nas").map(|h| h.id);
    s.finds.forget(nas.unwrap_or_default());
    let found = s.finds.of(&host).map_or(&[][..], |f| &f.guests);
    let ids = found.iter();
    ids.map(|g| crate::guests::GuestId::new(host.id, g))
        .collect()
}

fn select_menu(s: &mut Window) {
    let ids = three_containers(s);
    let ids: Vec<_> = ids.into_iter().map(Selected::Guest).collect();
    if let [first, _, last] = ids.as_slice() {
        s.sidebar.picks.only(first.clone());
        s.sidebar.picks.every(&ids);
        let at = PointerPress { x: 150.0, y: 562.0 };
        s.line_menu(last.clone(), About::Picks, at);
    }
}

fn select_beside(s: &mut Window) {
    let ids = three_containers(s);
    (s.tabs, s.panes) = Default::default();
    let mut panes = Vec::new();
    for id in ids {
        let name = s.guest(&id).map_or(String::new(), |g| g.name.clone());
        let shown = screen(s, 50, 34, &format!("root@{name}:/# "), None);
        if let Ok(source) = s.source_of(&Selected::Guest(id)) {
            panes.push(s.open_picture(source, shown, (!panes.is_empty()).then_some(true)));
        }
    }
    if let Some(tab) = s.tabs.first_mut() {
        tab.layout = crate::layout::Layout::grid(&panes);
    }
}

fn boxes(s: &mut Window) {
    hosts(s);
    let shell = Source::Local(Shell::at("bash"));
    let picture = screen(s, 80, 30, BOXES, None);
    s.open_picture(shell, picture, None);
}

#[cfg(test)]
mod tests {
    use rune::{App, AppSpec, Env, Key, PhysicalInput, Runtime};

    use super::*;
    use crate::layout::{Layout, Split};
    use crate::sidebar::Row;
    use crate::state::Link;
    use tty_core::NAME;

    #[test]
    fn serial_port_and_speed_each_have_one_field_with_a_list() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = window(&threads, |s| {
            hosts(s);
            s.dialog = Some(Dialog::new_host("".into()));
            if let Some(Dialog::Host(form)) = &mut s.dialog {
                form.pick_protocol(Protocol::Serial);
                form.serial_ports = vec![tty_serial::PortInfo {
                    name: "/dev/ttyUSB0".into(),
                    description: "FTDI FT232R USB UART".into(),
                    stable_path: None,
                }];
            }
        });
        assert!(run.presented("serial-port-trigger").is_some());
        assert!(run.presented("serial-speed-trigger").is_some());

        run.click("serial-port-trigger");
        run.frame(0.016);
        let Some(Dialog::Host(form)) = &run.state.dialog else {
            panic!("the host form is open");
        };
        assert_eq!(form.serial_menu, Some(crate::serial::SerialMenu::Port));
        run.click("serial-port-option-/dev/ttyUSB0");
        run.frame(0.016);
        let Some(Dialog::Host(form)) = &run.state.dialog else {
            panic!("the host form is open");
        };
        assert_eq!(form.serial_port.text, "/dev/ttyUSB0");
        assert_eq!(form.serial_menu, None);

        run.click("serial-speed-trigger");
        run.frame(0.016);
        run.click("serial-speed-option-57600");
        run.frame(0.016);
        let Some(Dialog::Host(form)) = &run.state.dialog else {
            panic!("the host form is open");
        };
        assert_eq!(form.serial_speed.text, "57600");
        assert_eq!(form.serial_menu, None);
    }

    #[test]
    fn serial_port_is_required() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = window(&threads, |s| {
            hosts(s);
            s.dialog = Some(Dialog::new_host("".into()));
            if let Some(Dialog::Host(form)) = &mut s.dialog {
                form.pick_protocol(Protocol::Serial);
                form.serial_ports = vec![tty_serial::PortInfo {
                    name: "/dev/ttyUSB0".into(),
                    description: "FTDI FT232R USB UART".into(),
                    stable_path: None,
                }];
            }
        });
        assert!(says(&run, "Serial port *"));

        // Saving without a port keeps the form open and says what is missing.
        run.update(|s, tx| s.save_host(tx));
        run.frame(0.016);
        assert!(matches!(run.state.dialog, Some(Dialog::Host(_))));
        assert!(says(&run, "Choose a serial port"));

        // The list offers real ports only, with no empty "choose at session start" entry.
        run.click("serial-port-trigger");
        run.frame(0.016);
        assert!(run.presented("serial-port-option-/dev/ttyUSB0").is_some());
        assert!(run.presented("serial-port-option-").is_none());
        run.click("serial-port-option-/dev/ttyUSB0");
        run.frame(0.016);

        // A port makes the host save.
        run.update(|s, tx| s.save_host(tx));
        assert!(run.state.dialog.is_none());
        let saved = run
            .state
            .library
            .by_title("/dev/ttyUSB0")
            .unwrap_or_else(|| panic!("the serial host was saved"));
        assert_eq!(saved.protocol, Protocol::Serial);
        assert_eq!(saved.serial.as_ref().unwrap().port, "/dev/ttyUSB0");
    }

    #[test]
    fn a_serial_form_takes_the_keyboard_in_its_port_field() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = window(&threads, |s| {
            hosts(s);
            s.library.put(Host {
                name: "board".into(),
                protocol: Protocol::Serial,
                serial: Some(tty_core::SerialSettings {
                    port: "/dev/ttyUSB0".into(),
                    ..Default::default()
                }),
                ..Host::default()
            });
        });
        let id = run.state.library.by_title("board").unwrap().id;
        run.update(|s, tx| s.edit_host(id, tx));
        (0..5).for_each(|_| _ = run.frame(0.016));
        let typed = run.state.dialog.as_ref().and_then(|dialog| match dialog {
            Dialog::Host(form) => Some(form.serial_port.text.clone()),
            _ => None,
        });
        assert_eq!(typed.as_deref(), Some("/dev/ttyUSB0"));

        // What is typed goes into the port field without a click.
        run.key(rune::KeyEvent {
            key: Key::Text("X".into()),
            mods: Default::default(),
        });
        run.frame(0.016);
        let Some(Dialog::Host(form)) = &run.state.dialog else {
            panic!("the host form is open");
        };
        assert!(
            form.serial_port.text.contains('X'),
            "{}",
            form.serial_port.text
        );
    }

    #[test]
    fn a_serial_port_pick_takes_the_keyboard_in_its_port_field() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = window(&threads, |s| {
            hosts(s);
            let host = Host {
                name: "board".into(),
                protocol: Protocol::Serial,
                ..Host::default()
            };
            let pick = crate::serial::SerialPick::new(crate::layout::PaneId(1), host);
            s.dialog = Some(Dialog::SerialPick(Box::new(pick)));
        });
        run.update(|s, tx| s.focus_dialog(tx));
        (0..5).for_each(|_| _ = run.frame(0.016));
        run.key(rune::KeyEvent {
            key: Key::Text("COM7".into()),
            mods: Default::default(),
        });
        run.frame(0.016);
        let Some(Dialog::SerialPick(pick)) = &run.state.dialog else {
            panic!("the port pick is open");
        };
        assert_eq!(pick.port.text, "COM7");
    }

    #[test]
    fn a_serial_tab_does_not_show_the_usage_bar() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let run = window(&threads, |s| {
            hosts(s);
            let host = Host {
                name: "board".into(),
                protocol: Protocol::Serial,
                serial: Some(tty_core::SerialSettings {
                    port: "/dev/ttyUSB0".into(),
                    ..Default::default()
                }),
                ..Host::default()
            };
            let pane = s.add_pane(Source::Serial(Box::new(host)));
            let tab = s.new_tab(Layout::Pane(pane), pane);
            s.tabs.push(tab);
            s.active = 0;
            s.settings.show_usage = true;
        });
        assert!(run.presented("usage").is_none());
    }

    #[test]
    fn serial_newline_settings_default_to_auto_and_crlf() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = window(&threads, |s| {
            hosts(s);
            s.dialog = Some(Dialog::new_host("".into()));
            if let Some(Dialog::Host(form)) = &mut s.dialog {
                form.pick_protocol(Protocol::Serial);
            }
        });
        let serial = |run: &Runtime<Window>| {
            let Some(Dialog::Host(form)) = &run.state.dialog else {
                panic!("the host form is open");
            };
            form.host.serial.clone().unwrap_or_default()
        };
        assert_eq!(serial(&run).receive_newline, tty_core::ReceiveNewline::Auto);
        assert_eq!(serial(&run).send_newline, tty_core::SendNewline::CrLf);
        assert!(run.presented("serial-receive-newline-trigger").is_some());
        assert!(run.presented("serial-send-newline-trigger").is_some());

        run.click("serial-receive-newline-trigger");
        run.frame(0.016);
        run.click("serial-receive-newline-option-LF");
        run.frame(0.016);
        assert_eq!(serial(&run).receive_newline, tty_core::ReceiveNewline::Lf);

        run.click("serial-send-newline-trigger");
        run.frame(0.016);
        run.click("serial-send-newline-option-CR");
        run.frame(0.016);
        assert_eq!(serial(&run).send_newline, tty_core::SendNewline::Cr);
    }

    #[test]
    fn resizing_a_serial_pane_while_picking_a_port_does_not_queue_another_picker() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = window(&threads, |s| {
            hosts(s);
            let host = Host {
                name: "legacy".into(),
                protocol: Protocol::Serial,
                serial: Some(tty_core::SerialSettings::default()),
                ..Host::default()
            };
            let pane = s.add_pane(Source::Serial(Box::new(host)));
            let tab = s.new_tab(Layout::Pane(pane), pane);
            s.tabs.push(tab);
            s.active = 0;
        });
        assert!(matches!(run.state.dialog, Some(Dialog::SerialPick(_))));
        assert!(run.state.later.is_empty());

        // Resizing the pane while the picker is up must not trigger start() again.
        let id = run.state.focused().unwrap();
        run.update(move |s, tx| s.fit(id, 900.0, 500.0, tx));
        run.frame(0.016);
        assert!(matches!(run.state.dialog, Some(Dialog::SerialPick(_))));
        assert!(run.state.later.is_empty());

        // Dropping the pane while its picker is open dismisses the orphaned picker too.
        run.update(move |s, tx| s.drop_pane(id, tx));
        run.frame(0.016);
        assert!(run.state.dialog.is_none());
    }

    #[test]
    fn empty_serial_port_list_keeps_dropdown_disabled() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = window(&threads, |s| {
            hosts(s);
            s.dialog = Some(Dialog::new_host("".into()));
            if let Some(Dialog::Host(form)) = &mut s.dialog {
                form.pick_protocol(Protocol::Serial);
                form.serial_ports.clear();
            }
        });
        run.click("serial-port-trigger");
        run.frame(0.016);
        let Some(Dialog::Host(form)) = &run.state.dialog else {
            panic!("the host form is open");
        };
        assert_eq!(form.serial_menu, None);
    }

    #[test]
    fn serial_hosts_keep_serial_source_and_skip_batch_identity() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = window(&threads, |s| {
            hosts(s);
            s.library.put(Host {
                name: "uart-a".into(),
                folder: "Boards".into(),
                protocol: Protocol::Serial,
                serial: Some(tty_core::SerialSettings {
                    port: "/dev/ttyUSB0".into(),
                    ..Default::default()
                }),
                ..Host::default()
            });
            s.library.put(Host {
                name: "uart-b".into(),
                folder: "Boards".into(),
                protocol: Protocol::Serial,
                serial: Some(tty_core::SerialSettings {
                    port: "/dev/ttyUSB1".into(),
                    ..Default::default()
                }),
                ..Host::default()
            });
        });
        let a = run.state.library.by_title("uart-a").unwrap().id;
        assert!(matches!(
            run.state.source_of(&Selected::Host(a)),
            Ok(Source::Serial(_))
        ));

        // A folder holding only serial hosts does not offer "Identity…" in its context menu.
        run.update(|s, _| {
            s.sidebar.picks.only(Selected::Folder("Boards".into()));
            s.open_menu(
                crate::menus::About::Folder("Boards".into()),
                rune::PointerPress { x: 40.0, y: 40.0 },
            );
        });
        run.frame(0.016);
        assert!(!says(&run, "Identity…"));
    }

    #[test]
    fn retrying_a_serial_pane_picks_up_saved_host_edits() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = window(&threads, |s| {
            hosts(s);
            let id = s.library.put(Host {
                name: "board".into(),
                protocol: Protocol::Serial,
                serial: Some(tty_core::SerialSettings {
                    port: "/no/such/old-port".into(),
                    speed: 9600,
                    ..Default::default()
                }),
                ..Host::default()
            });
            let host = s.library.host(id).unwrap().clone();
            let pane = s.add_pane(Source::Serial(Box::new(host)));
            let tab = s.new_tab(Layout::Pane(pane), pane);
            s.tabs.push(tab);
            s.active = 0;
        });
        let pane_id = run.state.focused().unwrap();
        let host_id = run.state.library.by_title("board").unwrap().id;
        run.update(move |s, tx| {
            let mut updated = s.library.host(host_id).unwrap().clone();
            updated.serial = Some(tty_core::SerialSettings {
                port: "/no/such/new-port".into(),
                speed: 115200,
                ..Default::default()
            });
            s.library.put(updated);
            s.start(pane_id, tx);
        });
        let Source::Serial(host) = &run.state.panes[&pane_id].source else {
            panic!("serial pane");
        };
        let serial = host.serial.as_ref().unwrap();
        assert_eq!(serial.port, "/no/such/new-port");
        assert_eq!(serial.speed, 115200);
    }

    #[test]
    fn serial_port_refresh_runs_in_background_without_blocking_ui() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = window(&threads, |s| {
            hosts(s);
        });
        let make_host = |name: &str, sysfs_only: bool| Host {
            name: name.into(),
            protocol: Protocol::Serial,
            serial: Some(tty_core::SerialSettings {
                port: "/dev/ttyUSB0".into(),
                sysfs_only,
                ..Default::default()
            }),
            ..Host::default()
        };
        run.update(move |s, tx| s.show(Dialog::for_host(make_host("board-a", false)), tx));
        let first_req = {
            let Some(Dialog::Host(form)) = &run.state.dialog else {
                panic!("host form should be open");
            };
            assert!(form.serial_ports_loading);
            assert!(form.serial_ports_req > 0);
            form.serial_ports_req
        };

        // Close dialog A and immediately open a fresh dialog B (with different sysfs_only):
        // window-wide monotonic request tokens ensure dialog A's late result cannot match B.
        run.update(move |s, tx| {
            s.close_dialog(tx);
            s.show(Dialog::for_host(make_host("board-b", true)), tx);
        });
        let second_req = {
            let Some(Dialog::Host(form)) = &run.state.dialog else {
                panic!("second host form should be open");
            };
            assert!(form.serial_ports_req > first_req);
            form.serial_ports_req
        };
        // Trigger another refresh on B so `second_req` becomes stale too.
        run.update(|s, _| s.refresh_host_serial_ports());
        {
            let Some(Dialog::Host(form)) = &run.state.dialog else {
                panic!("second host form should stay open");
            };
            assert!(form.serial_ports_req > second_req);
        }
        let started = std::time::Instant::now();
        loop {
            run.frame(0.016);
            let Some(Dialog::Host(form)) = &run.state.dialog else {
                panic!("second host form should stay open");
            };
            if !form.serial_ports_loading {
                assert!(form.serial_ports_error.is_none());
                break;
            }
            assert!(
                started.elapsed() < std::time::Duration::from_secs(2),
                "background serial port scan did not finish"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn the_pointer_stays_right_when_the_window_changes_its_size() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let size = (1180.0, 760.0);
        let app = App::new(AppSpec::without_init(NAME, size, crate::view::view));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let mut window = Window::new(link, None);
        vnc(&mut window);
        let id = window.focused().unwrap();
        let mut run = Runtime::new(window, crate::view::view, size, Env::default());
        // The last one is so little smaller that a terminal has as many columns and rows.
        for size in [size, (700.0, 500.0), (1900.0, 1000.0), (1898.0, 1000.0)] {
            run.set_viewport(size, 1.0);
            // Until the tabs have slid into place.
            for _ in 0..120 {
                run.frame(0.016);
            }
            let ([.., w, h], _) = run.presented(&crate::pane::term_key(id)).unwrap();
            let pane = &run.state.panes[&id];
            assert_eq!(pane.pointer.area, Some([w, h]), "{size:?}");
            // The middle, and a quarter of the picture to its left. Pixels are as wide as `one`.
            let one = (w / 1280.0).min(h / 800.0);
            for (x, expected) in [(w / 2.0, 640), (w / 2.0 - 320.0 * one, 320)] {
                let [x, y] = crate::desktop::pixel(pane, [x, h / 2.0], 1.0).unwrap();
                assert!(x.abs_diff(expected) <= 1, "{x} at {size:?}");
                assert!(y.abs_diff(400) <= 1, "{y} at {size:?}");
            }
        }
    }

    fn press(run: &mut Runtime<Window>, key: &str) {
        let ([left, top, w, h], _) = run.presented(key).unwrap();
        let (x, y) = (left + w / 2.0, top + h / 2.0);
        run.pointer_move(x, y);
        run.pointer_down(x, y);
        run.pointer_up(x, y);
        run.frame(0.016);
        run.frame(0.016);
    }

    #[test]
    fn files_can_be_asked_for_while_a_host_connects() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let size = (1180.0, 760.0);
        let app = App::new(AppSpec::without_init(NAME, size, crate::view::view));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let mut s = Window::new(link, None);
        hosts(&mut s);
        let source = remote(&s, "web-01");
        let id = s.add_pane(source);
        s.panes.get_mut(&id).unwrap().run = crate::state::Run::Connecting;
        let tab = s.new_tab(Layout::Pane(id), id);
        s.tabs.push(tab);
        let mut run = Runtime::new(s, crate::view::view, size, Env::default());
        run.frame(0.016);
        // The hosts stay until there are files, or they are asked for.
        assert!(run.state.shown_files().is_none());

        press(&mut run, "show-Files");
        assert!(run.presented("files-loading").is_some());
        press(&mut run, "show-Hosts");
        assert!(run.state.shown_files().is_none());
        assert!(!run.state.panes[&id].turns);
        press(&mut run, "show-Files");
        assert!(run.presented("files-loading").is_some());
    }

    /// One that has connected, and whose files are open or not.
    #[test]
    fn a_new_connection_turns_the_sidebar_once() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let app = App::new(AppSpec::without_init(
            NAME,
            (800.0, 600.0),
            crate::view::view,
        ));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let mut s = Window::new(link, None);
        hosts(&mut s);
        let source = remote(&s, "web-01");
        let id = s.add_pane(source);
        let tab = s.new_tab(Layout::Pane(id), id);
        s.tabs.push(tab);
        // Turned off, the hosts stay.
        s.settings.files_after_connect = false;
        s.settings.sidebar_files = true;
        let panel = files(&s);
        s.panes.get_mut(&id).unwrap().files = Some(panel);
        s.bring_files(id);
        assert!(!s.settings.sidebar_files);
        assert!(!s.panes[&id].turns);
        // It had its turn, so what is chosen later stays.
        s.settings.sidebar_files = true;
        s.settings.files_after_connect = true;
        s.bring_files(id);
        assert!(s.shown_files().is_some());
    }

    /// What "Connect again" does to the files, and what the new shell then says of itself.
    #[test]
    fn the_files_stay_in_their_folder_over_a_new_connection() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let app = App::new(AppSpec::without_init(
            NAME,
            (800.0, 600.0),
            crate::view::view,
        ));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let mut s = Window::new(link, None);
        hosts(&mut s);
        let source = remote(&s, "web-01");
        let id = s.add_pane(source);
        let panel = files(&s);
        let pane = s.panes.get_mut(&id).unwrap();
        pane.files = Some(panel);
        pane.let_go_of_files();
        let folder = |path: &str| tty_ssh::RemotePath::absolute(path).unwrap();
        assert!(pane.files.is_none());
        assert_eq!(pane.kept, Some(folder("/srv/app")));
        // Where the new shell starts is no move. Going somewhere from there is one.
        pane.place.begin_anew();
        s.moved(id, folder("/home/me"));
        s.moved(id, folder("/tmp"));
        assert_eq!(s.panes[&id].kept, Some(folder("/srv/app")));
    }

    #[cfg(unix)]
    #[test]
    fn a_new_selection_ends_the_one_in_another_terminal() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let size = (1180.0, 760.0);
        let app = App::new(AppSpec::without_init(NAME, size, crate::view::view));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let mut s = Window::new(link, None);
        let script = "stty -echo; echo ready; exec cat";
        let panes = [(); 2].map(|()| {
            s.add_pane(Source::Local(Shell {
                args: vec!["-c".into(), script.into()],
                ..Shell::at("/bin/sh")
            }))
        });
        let tab = s.new_tab(Layout::grid(&panes), panes[0]);
        s.tabs.push(tab);
        let mut run = Runtime::new(s, crate::view::view, size, Env::default());
        let first_row = |run: &mut Runtime<Window>, id| {
            run.state.take_screen(id);
            let screen = run.state.panes[&id].screen.as_ref()?;
            Some(screen.rows[0].clone())
        };
        let until = |run: &mut Runtime<Window>, selected: [bool; 2]| {
            for _ in 0..500 {
                run.frame(0.016);
                let rows = panes.map(|id| first_row(run, id));
                if rows.iter().zip(selected).all(|(row, selected)| {
                    row.as_ref().is_some_and(|r| {
                        r.text.starts_with("ready") && r.selection.is_some() == selected
                    })
                }) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("not selected as {selected:?}");
        };
        until(&mut run, [false, false]);
        let drag = |run: &mut Runtime<Window>, id| {
            let ([left, top, ..], _) = run.presented(&crate::pane::term_key(id)).unwrap();
            let (x, y) = (
                left + crate::look::TERM_PAD,
                top + crate::look::TERM_PAD + 5.0,
            );
            run.pointer_down(x, y);
            run.pointer_move(x + 3.0 * run.state.cell().w, y);
            run.frame(0.016);
            run.pointer_up(x + 3.0 * run.state.cell().w, y);
        };
        drag(&mut run, panes[0]);
        until(&mut run, [true, false]);
        drag(&mut run, panes[1]);
        until(&mut run, [false, true]);
        // A press alone leaves the other one as it is.
        let ([left, top, _, height], _) = run.presented(&crate::pane::term_key(panes[0])).unwrap();
        run.pointer_down(left + 40.0, top + height / 2.0);
        run.pointer_up(left + 40.0, top + height / 2.0);
        until(&mut run, [false, true]);
        run.update(move |s, tx| {
            s.focus_pane(panes[0], tx);
            s.act(crate::actions::Action::SelectAll, tx);
        });
        until(&mut run, [true, false]);
    }

    /// A real program that asks for the mouse, and prints what it is sent.
    #[cfg(unix)]
    #[test]
    fn a_program_gets_every_button_and_the_pointer() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let size = (1180.0, 760.0);
        let app = App::new(AppSpec::without_init(NAME, size, crate::view::view));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let mut s = Window::new(link, None);
        let modes = "\\033[?1000h\\033[?1002h\\033[?1003h\\033[?1006h";
        let script = format!("stty raw -echo; printf '{modes}ready'; exec cat -v");
        let id = s.add_pane(Source::Local(Shell {
            args: vec!["-c".into(), script],
            ..Shell::at("/bin/sh")
        }));
        let tab = s.new_tab(Layout::Pane(id), id);
        s.tabs.push(tab);
        let mut run = Runtime::new(s, crate::view::view, size, Env::default());
        let until = |run: &mut Runtime<Window>, what: &str| {
            let mut text = String::new();
            for _ in 0..500 {
                run.frame(0.016);
                run.state.take_screen(id);
                if let Some(screen) = &run.state.panes[&id].screen {
                    text = screen.rows.iter().map(|r| r.text.trim_end()).collect();
                }
                if text.contains(what) {
                    return text;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("no {what} in: {text}");
        };
        until(&mut run, "ready");
        run.frame(0.016);
        let ([left, top, ..], _) = run.presented(&crate::pane::term_key(id)).unwrap();
        let cell = run.state.cell();
        let pad = crate::look::TERM_PAD;
        let at = |col: f32| (left + pad + (col - 0.5) * cell.w, top + pad + 4.5 * cell.h);

        let (x, y) = at(3.0);
        run.pointer_move(x, y);
        until(&mut run, "^[[<35;3;5M");
        run.pointer_down(x, y);
        run.pointer_up(x, y);
        until(&mut run, "^[[<0;3;5M^[[<0;3;5m");
        run.button_down(x, y, rune::PointerButton::Middle);
        run.button_up(x, y, rune::PointerButton::Middle);
        until(&mut run, "^[[<1;3;5M^[[<1;3;5m");
        run.secondary_down(x, y);
        run.secondary_up(x, y);
        until(&mut run, "^[[<2;3;5M^[[<2;3;5m");
        assert!(run.state.menu.is_none());
        // Dragged with the right button. No move without a button comes in between.
        run.secondary_down(x, y);
        let (x, y) = at(9.0);
        run.pointer_move(x, y);
        run.frame(0.016);
        run.secondary_up(x, y);
        until(&mut run, "^[[<2;3;5M^[[<34;9;5M^[[<2;9;5m");

        // Set to copy and paste, the right button stays with Lux. A left click before it has the
        // terminal built again, and one after it shows that nothing was sent in between.
        run.state.settings.right_click_pastes = true;
        run.pointer_down(x, y);
        run.pointer_up(x, y);
        until(&mut run, "^[[<0;9;5M^[[<0;9;5m");
        run.frame(0.016);
        run.secondary_down(x, y);
        run.secondary_up(x, y);
        run.pointer_down(x, y);
        run.pointer_up(x, y);
        until(&mut run, "^[[<0;9;5m^[[<0;9;5M^[[<0;9;5m");
        assert!(run.state.menu.is_none());
        run.state.settings.right_click_pastes = false;

        // Shift keeps the mouse from the program, and the menu can be reached.
        let shift = rune::Mods {
            shift: true,
            ..Default::default()
        };
        // What is selected with it ends at any click for the program.
        let marked = |run: &mut Runtime<Window>, want: bool| {
            for _ in 0..500 {
                run.frame(0.016);
                run.state.take_screen(id);
                let screen = run.state.panes[&id].screen.as_ref().unwrap();
                if screen.rows.iter().any(|r| r.selection.is_some()) == want {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("selected is not {want}");
        };
        for right in [false, true] {
            let (x, y) = at(3.0);
            let y = y - 4.0 * cell.h;
            run.physical_key_input_with_modifier(PhysicalInput::Modifiers(shift), None, None, None);
            run.pointer_down(x, y);
            run.pointer_move(x + 4.0 * cell.w, y);
            run.frame(0.016);
            run.pointer_up(x + 4.0 * cell.w, y);
            marked(&mut run, true);
            let none = PhysicalInput::Modifiers(Default::default());
            run.physical_key_input_with_modifier(none, None, None, None);
            run.frame(0.016);
            if right {
                run.secondary_down(x, y);
                run.secondary_up(x, y);
            } else {
                run.pointer_down(x, y);
                run.pointer_up(x, y);
            }
            marked(&mut run, false);
        }
        let before = until(&mut run, "ready");
        run.physical_key_input_with_modifier(PhysicalInput::Modifiers(shift), None, None, None);
        run.secondary_down(x, y);
        run.secondary_up(x, y);
        run.frame(0.016);
        assert!(run.state.menu.is_some());
        let none = PhysicalInput::Modifiers(Default::default());
        run.physical_key_input_with_modifier(none, None, None, None);
        run.frame(0.016);
        // So does the end of the program.
        run.state.panes.get_mut(&id).unwrap().run = crate::state::Run::Ended(String::new());
        // A click beside the menu closes it.
        run.pointer_down(x, y + 300.0);
        run.pointer_up(x, y + 300.0);
        (0..60).for_each(|_| _ = run.frame(0.016));
        assert!(run.state.menu.is_none());
        run.secondary_down(x, y);
        run.secondary_up(x, y);
        run.frame(0.016);
        assert!(run.state.menu.is_some());
        assert_eq!(until(&mut run, "ready"), before);
    }

    #[test]
    fn ctrl_and_a_click_open_a_link() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let size = (1180.0, 760.0);
        let app = App::new(AppSpec::without_init(NAME, size, crate::view::view));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let mut window = Window::new(link, None);
        links(&mut window);
        // A program that has the mouse does not get this click.
        window
            .panes
            .get_mut(&PaneId(1))
            .unwrap()
            .screen
            .as_mut()
            .unwrap()
            .mouse = true;
        let mut run = Runtime::new(window, crate::view::view, size, Env::default());
        run.frame(0.016);
        let ([left, top, ..], _) = run.presented("term-1").unwrap();
        let cell = run.state.cell();
        let at = |col: f32, row: f32| {
            let pad = crate::look::TERM_PAD;
            (
                left + pad + (col + 0.5) * cell.w,
                top + pad + (row + 0.5) * cell.h,
            )
        };
        let mut click = |col: f32, row: f32, ctrl: bool| {
            let (x, y) = at(col, row);
            let mods = rune::Mods {
                ctrl,
                ..Default::default()
            };
            run.physical_key_input_with_modifier(PhysicalInput::Modifiers(mods), None, None, None);
            run.pointer_move(x, y);
            run.frame(0.016);
            run.pointer_down(x, y);
            run.pointer_up(x, y);
            run.frame(0.016);
            let asked = matches!(run.state.dialog.take(), Some(Dialog::Confirm(_)));
            (run.take_url_requests(), asked)
        };
        assert_eq!(click(14.0, 0.0, false), (vec![], false));
        assert_eq!(click(2.0, 0.0, true), (vec![], false));
        let opened = vec!["https://a.example/guide".to_owned()];
        assert_eq!(click(14.0, 0.0, true), (opened, false));
        assert_eq!(click(3.0, 1.0, true), (vec![], true), "it is asked about");

        // Another link comes under the pointer. The first click only shows it.
        run.pointer_move(at(14.0, 0.0).0, at(14.0, 0.0).1);
        run.frame(0.016);
        let other = screen(&run.state, 80, 30, "      https://b.example/", None);
        run.state.show_picture(PaneId(1), other);
        run.frame(0.016);
        let mut press = || {
            let (x, y) = at(14.0, 0.0);
            run.pointer_down(x, y);
            run.pointer_up(x, y);
            run.frame(0.016);
            run.take_url_requests()
        };
        assert_eq!(press(), Vec::<String>::new());
        assert_eq!(press(), ["https://b.example/"]);
    }

    #[test]
    fn a_pane_is_marked_as_its_host_is_now() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let app = App::new(AppSpec::without_init(
            NAME,
            (800.0, 600.0),
            crate::view::view,
        ));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let mut s = Window::new(link, None);
        work(&mut s);
        let id = s.library.by_title("web-01").unwrap().id;
        let prod = |s: &Window| s.is_prod(&s.panes[&PaneId(1)]);
        assert!(prod(&s));
        s.library.mark(&[id], "");
        assert!(!prod(&s));
        // Deleted, it keeps the mark it was opened with.
        s.library.remove(id);
        assert!(prod(&s));
    }

    #[test]
    fn a_host_in_use_has_no_dot_unless_that_is_wanted() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_tabs(&threads);
        let host = run.state.panes.values().find_map(|p| p.host().cloned());
        let host = host.unwrap();
        run.state.settings.check_hosts = false;
        assert_eq!(crate::sidebar::reached(&run.state, &host, true), None);
        run.state.settings.check_hosts = true;
        assert_eq!(crate::sidebar::reached(&run.state, &host, true), Some(true));
        // One that nothing answered at is marked either way, one that said no is not.
        run.state.settings.check_hosts = false;
        let refused = tty_ssh::Error::Refused {
            user: "a".into(),
            host: "b".into(),
            untried: 0,
        };
        let away = tty_ssh::Error::Unreachable {
            host: "b".into(),
            reason: "too slow".into(),
        };
        for (error, mark) in [(&refused, None), (&away, Some(false)), (&refused, None)] {
            for id in run.state.panes.keys().copied().collect::<Vec<_>>() {
                run.state.refused(id, error);
            }
            let got = crate::sidebar::reached(&run.state, &host, false);
            assert_eq!(got, mark, "{error}");
        }
    }

    #[test]
    fn another_tab_is_there_at_once() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_tabs(&threads);
        let (tabs, at) = order(&run.state);
        let old = tabs[at].clone();
        let to = (at + 1) % tabs.len();
        run.update(|s, tx| s.show_tab(to, tx));
        run.frame(0.016);
        for pane in old {
            assert!(run.presented(format!("pane-{pane}").as_str()).is_none());
        }
        let new = format!("pane-{}", tabs[to][0]);
        assert_eq!(run.presented(new.as_str()).unwrap().1, 1.0);
    }

    #[test]
    fn every_tab_can_be_reached_in_a_narrow_window() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        for (width, count, all) in [
            (1180.0, 4, true),
            (880.0, 4, true),
            (760.0, 4, true),
            (760.0, 10, false),
            (640.0, 4, false),
            (640.0, 10, false),
            (1180.0, 60, false),
        ] {
            let app = App::new(AppSpec::without_init(
                NAME,
                (width, 600.0),
                crate::view::view,
            ));
            let link = Link {
                app: app.handle(),
                runtime: threads.handle().clone(),
            };
            let mut s = Window::new(link, None);
            tabs(&mut s, count);
            let mut run = Runtime::new(s, crate::view::view, (width, 600.0), Env::default());
            // The buttons of a window on Windows.
            run.set_chrome_insets(rune::ChromeInsets::new(0.0, 138.0, 0.0));
            let settle = |run: &mut Runtime<Window>| (0..90).for_each(|_| _ = run.frame(0.016));
            settle(&mut run);
            let is_seen = |run: &Runtime<Window>, id: u64| {
                let [x, _, w, _] = run.presented(crate::view::tab_key(id).as_str()).unwrap().0;
                let [left, _, room, _] = run.presented(crate::view::TABS).unwrap().0;
                x >= left - 1.0 && x + w <= left + room + 1.0
            };
            let ids: Vec<u64> = run.state.roots().iter().map(|t| t.id).collect();
            if all {
                assert!(ids.iter().all(|id| is_seen(&run, *id)), "{width}, {count}");
            }
            for id in ids {
                run.update(|s, tx| s.press_root(id, tx));
                settle(&mut run);
                assert!(is_seen(&run, id), "{width}, {count}: {id}");
            }
        }
    }

    #[test]
    fn files_take_the_place_of_the_hosts_at_once() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_tabs(&threads);
        run.state.settings.sidebar_files = false;
        for pane in run.state.panes.values_mut() {
            pane.run = Run::Connecting;
        }
        run.set_chrome_insets(rune::ChromeInsets::new(0.0, 1.0, 0.0));
        run.frame(0.016);
        let shows = |run: &Runtime<Window>| {
            let files = run.state.shown_files().is_some();
            (files, run.presented(crate::sidebar::LIST).is_some())
        };
        assert_eq!(shows(&run), (false, true));
        run.update(|s, tx| s.act(crate::actions::Action::Files, tx));
        run.frame(0.016);
        assert_eq!(shows(&run), (true, false));
        // A host search temporarily takes the place of the files.
        run.update(|s, _| s.sidebar.filter = crate::state::field("web"));
        run.frame(0.016);
        assert_eq!(shows(&run), (true, true));
        run.update(|s, _| s.sidebar.filter = crate::state::field(""));
        run.frame(0.016);
        assert_eq!(shows(&run), (true, false));
        run.update(|s, tx| s.act(crate::actions::Action::Files, tx));
        run.frame(0.016);
        assert_eq!(shows(&run), (false, true));
    }

    #[test]
    fn a_long_path_stays_in_its_field() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let size = (1180.0, 760.0);
        let long = format!("/srv/{}/public/uploads", "customer-portal/".repeat(8));
        let heights = ["/srv/app", long.as_str()].map(|folder| {
            let app = App::new(AppSpec::without_init(NAME, size, crate::view::view));
            let link = Link {
                app: app.handle(),
                runtime: threads.handle().clone(),
            };
            let mut s = Window::new(link, None);
            hosts(&mut s);
            s.settings.sidebar_files = true;
            let (empty, source) = (screen(&s, 80, 24, "", None), remote(&s, "web-01"));
            let panel = FilesPanel::picture(folder, Vec::new());
            let id = s.open_picture(source, empty, None);
            s.panes.get_mut(&id).unwrap().files = Some(panel);
            let mut run = Runtime::new(s, crate::view::view, size, Env::default());
            (0..60).for_each(|_| _ = run.frame(0.016));
            let place = |key: &str| run.presented(format!("{key}-{}", id.0).as_str()).unwrap().0;
            let ([_, top, _, h], [_, from, _, inside]) =
                (place("files-path-box"), place("files-path"));
            assert!(from >= top && from + inside <= top + h, "{folder}");
            h
        });
        assert_eq!(heights[0], 26.0);
        assert!(heights[1] > 60.0, "{heights:?}");
    }

    #[test]
    fn the_list_has_all_hosts() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let app = App::new(AppSpec::without_init(
            NAME,
            (1180.0, 760.0),
            crate::view::view,
        ));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let mut s = Window::new(link, None);
        guests(&mut s);
        let mut run = Runtime::new(s, crate::view::view, (1180.0, 760.0), Env::default());
        // The rows take a moment to their places.
        (0..60).for_each(|_| _ = run.frame(0.016));
        for title in ["bastion", "web-01", "nas"] {
            let id = run.state.library.by_title(title).unwrap().id.0;
            let line = run.presented(format!("host-{id}").as_str());
            assert!(line.is_some(), "{title}");
        }
    }

    fn window(threads: &tokio::runtime::Runtime, scene: fn(&mut Window)) -> Runtime<Window> {
        let size = (1180.0, 760.0);
        let app = App::new(AppSpec::without_init(NAME, size, crate::view::view));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let mut s = Window::new(link, None);
        scene(&mut s);
        let mut run = app.with_state(s).headless_runtime(size, Env::default());
        (0..60).for_each(|_| _ = run.frame(0.016));
        run
    }

    #[test]
    fn below_the_files_of_a_proxmox_container_is_what_runs_in_it() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = window(&threads, lxc_below);
        run.frame(0.1);
        let s = &run.state;
        let lines = crate::below::lines(s);
        let opened: Vec<Source> = lines
            .iter()
            .filter(|row| row.selects().opens())
            .map(|row| s.source_of(&row.selects()).unwrap())
            .collect();
        let names: Vec<&str> = opened
            .iter()
            .map(|source| match source {
                Source::Guest(_, guest) => guest.name.as_str(),
                Source::Mux(_, session) => session.name.as_str(),
                _ => "",
            })
            .collect();
        let all = ["sync", "upgrade", "cloud-cache", "cloud-db", "cloud-web"];
        assert_eq!(names, all);
        // Neither their files nor their lists are those of the host.
        run.update(move |s, _| {
            for source in opened {
                let id = s.add_pane(source);
                let pane = &s.panes[&id];
                let inside = pane.inside().unwrap();
                assert!(inside.starts_with("/usr/sbin/pct exec 102 --"), "{inside}");
                assert!(pane.is_guest() && pane.machine() == "nextcloud");
                assert_eq!(pane.spot().unwrap().lxc.as_deref(), Some("102"));
            }
        });
    }

    #[test]
    fn what_runs_on_a_host_shows_below_its_files() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = window(&threads, files_below);
        let settle = |run: &mut Runtime<Window>| (0..60).for_each(|_| _ = run.frame(0.016));
        let place = |run: &Runtime<Window>, key: &str| run.presented(key).map(|(at, _)| at);
        let web = run.state.library.by_title("web-01").unwrap().id;
        let [_, side, _, h] = place(&run, "side-body").unwrap();
        let [_, top, _, below] = place(&run, "below-files").unwrap();
        assert!(below <= h * crate::below::SHARE && top + below <= side + h + 0.5);
        assert!(place(&run, "safe").unwrap()[1] >= top + below);

        // Each group folds by itself, and that is kept.
        let session = {
            let host = run.state.library.host(web).unwrap();
            let found = run.state.finds.of(host).unwrap();
            crate::guests::MuxId::new(web, &found.sessions[0]).key()
        };
        assert!(place(&run, &session).is_some());
        press(&mut run, "part-containers");
        settle(&mut run);
        let folded = |s: &Window| (s.settings.sessions_closed, s.settings.containers_closed);
        assert_eq!(folded(&run.state), (false, true));
        assert!(place(&run, &session).is_some());
        press(&mut run, "part-sessions");
        settle(&mut run);
        assert_eq!(folded(&run.state), (true, true));
        assert!(place(&run, &session).is_none());
        // Two short lines.
        assert!(place(&run, "below-files").unwrap()[3] < 80.0);
        // With the keyboard, from the one pressed last.
        let key = |run: &mut Runtime<Window>, key: Key| {
            let mods = rune::Mods::NONE;
            run.update(move |s, tx| _ = s.below_key(&rune::KeyEvent { key, mods }, tx));
            (0..60).for_each(|_| _ = run.frame(0.016));
        };
        key(&mut run, Key::Right);
        assert_eq!(folded(&run.state), (false, true));
        key(&mut run, Key::Down);
        key(&mut run, Key::Left);
        key(&mut run, Key::Left);
        assert_eq!(folded(&run.state), (true, true));
        run.update(|s, _| s.fold_part(crate::below::Part::Sessions));

        // A group without lines is not there.
        run.update(move |s, _| {
            let host = s.library.host(web).unwrap().clone();
            let none = tty_core::read_sessions("==look 1\n==done\n").unwrap();
            s.finds.put_sessions(&host, none);
        });
        settle(&mut run);
        assert!(place(&run, "part-sessions").is_none());
        assert!(place(&run, "part-containers").is_some());

        // A window that is too low is left to the files.
        run.set_viewport((1180.0, 340.0), 1.0);
        settle(&mut run);
        assert!(place(&run, "below-files").is_none());
        run.set_viewport((1180.0, 760.0), 1.0);
        settle(&mut run);
        assert!(place(&run, "below-files").is_some());

        // Nothing to show, nothing there.
        run.state.finds.forget(web);
        run.update(|_, _| {});
        settle(&mut run);
        assert!(place(&run, "below-files").is_none());
    }

    fn click_with(run: &mut Runtime<Window>, key: &str, mods: rune::Mods) {
        run.physical_input(rune::PhysicalInput::Modifiers(mods));
        click(run, key);
        run.physical_input(rune::PhysicalInput::Modifiers(rune::Mods::NONE));
    }

    const SHIFT: rune::Mods = rune::Mods {
        shift: true,
        ..rune::Mods::NONE
    };
    const CTRL: rune::Mods = rune::Mods {
        ctrl: true,
        cmd: true,
        ..rune::Mods::NONE
    };

    fn right_click(run: &mut Runtime<Window>, key: &str) {
        let (x, y) = part(run, key, 0.3, 0.5);
        run.pointer_move(x, y);
        run.secondary_down(x, y);
        run.secondary_up(x, y);
        (0..30).for_each(|_| _ = run.frame(0.016));
    }

    fn list_key(run: &mut Runtime<Window>, key: Key, mods: rune::Mods) {
        run.key(rune::KeyEvent { key, mods });
        (0..30).for_each(|_| _ = run.frame(0.016));
    }

    /// Whether a text shows.
    fn says(run: &Runtime<Window>, words: &str) -> bool {
        let all = run.elements();
        all.iter().any(|e| e.text.as_deref() == Some(words))
    }

    #[test]
    fn several_containers_are_selected_and_opened() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = window(&threads, |s| _ = three_containers(s));
        let web = run.state.library.by_title("web-01").unwrap().clone();
        let found = run.state.finds.of(&web).unwrap().clone();
        let guests = found.guests.iter();
        let ids: Vec<_> = guests
            .map(|g| crate::guests::GuestId::new(web.id, g))
            .collect();
        let [a, b, c] = [0, 1, 2].map(|at| ids[at].key());
        let count = |run: &Runtime<Window>| run.state.sidebar.picks.count();

        click(&mut run, &a);
        click_with(&mut run, &c, SHIFT);
        assert_eq!(count(&run), 3);
        click_with(&mut run, &b, CTRL);
        assert_eq!(count(&run), 2);
        // With a host and a shell among them.
        let host = crate::sidebar::host_key(web.id);
        click_with(&mut run, &host, CTRL);
        click_with(&mut run, "shell-Debian", CTRL);
        assert_eq!(count(&run), 4);

        // Nothing moves or goes with a container among it.
        let before = run.state.library.clone();
        list_key(&mut run, Key::Delete, rune::Mods::NONE);
        assert!(run.state.dialog.is_none());
        let folder = part(&run, "folder-Home", 0.5, 0.5);
        let from = part(&run, &host, 0.5, 0.5);
        hold(&mut run, from, folder);
        drop_at(&mut run, folder);
        assert_eq!(run.state.library.hosts(), before.hosts());

        click(&mut run, &a);
        list_key(&mut run, Key::Down, SHIFT);
        list_key(&mut run, Key::Down, SHIFT);
        assert_eq!(count(&run), 3);
        right_click(&mut run, &b);
        assert_eq!(count(&run), 3, "the menu is for all of them");
        assert!(says(&run, "Open 3"));
        assert!(says(&run, "Connect side by side"));
        for name in ["Move to…", "Delete…", "Pin to top", "Tag", "Identity…"] {
            assert!(!says(&run, name), "{name}");
        }
        run.update(|s, _| s.menu = None);
        (0..30).for_each(|_| _ = run.frame(0.016));
        let tabs = run.state.tabs.len();
        list_key(&mut run, Key::Enter, rune::Mods::NONE);
        assert_eq!(run.state.tabs.len(), tabs + 3);

        // One that goes by a refresh is no longer selected, and the others are.
        run.update(move |s, _| {
            let mut found = found.clone();
            found.guests.remove(1);
            s.keep_found(&web, found, &[]);
        });
        assert_eq!(count(&run), 2);
        assert!(!run.state.picks().has(&Selected::Guest(ids[1].clone())));
    }

    #[test]
    fn a_mix_opens_side_by_side() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = window(&threads, files_below);
        run.state.settings.sidebar_files = false;
        run.update(|_, _| {});
        (0..60).for_each(|_| _ = run.frame(0.016));
        let web = run.state.library.by_title("web-01").unwrap().clone();
        let mut found = run.state.finds.of(&web).unwrap().clone();
        let tmux = crate::guests::MuxId::new(web.id, &found.sessions[0]);
        run.update({
            let tmux = tmux.clone();
            move |s, tx| s.open_mux_session(&tmux, tx)
        });
        let attached = run.state.attached_to(&tmux).unwrap();
        // One without a console is left out, and named.
        found.guests[1].kind = tty_core::GuestKind::Vm;
        found.guests[1].name = "win".into();
        let ids = [0, 1].map(|at| crate::guests::GuestId::new(web.id, &found.guests[at]));
        run.update({
            let web = web.clone();
            move |s, _| s.keep_found(&web, found, &[])
        });
        run.state.settings.sidebar_files = false;
        let picked = [
            Selected::Shell("Debian".into()),
            Selected::Host(web.id),
            Selected::Mux(tmux),
            Selected::Guest(ids[0].clone()),
            Selected::Guest(ids[1].clone()),
        ];
        run.update(move |s, tx| {
            for one in &picked {
                s.sidebar.picks.press(one.clone(), CTRL, &picked);
            }
            s.open_picks_beside(tx);
        });
        let s = &run.state;
        let panes = s.tab().unwrap().layout.panes();
        assert_eq!(panes.len(), 4);
        assert!(panes.contains(&attached), "it came over");
        let shown = s
            .tabs
            .iter()
            .filter(|t| t.layout.panes().contains(&attached));
        assert_eq!(shown.count(), 1);
        assert!(s.notice.as_ref().is_some_and(|n| n.starts_with("win ")));
        assert!(s.dialog.is_none());
    }

    #[test]
    fn the_list_below_the_files_has_a_selection_of_its_own() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = window(&threads, files_below);
        let web = run.state.library.by_title("web-01").unwrap().clone();
        run.state.sidebar.picks.only(Selected::Host(web.id));
        let found = run.state.finds.of(&web).unwrap().clone();
        let sessions = found.sessions.iter();
        let keys: Vec<_> = sessions
            .map(|m| crate::guests::MuxId::new(web.id, m).key())
            .collect();
        click(&mut run, &keys[0]);
        click_with(&mut run, &keys[1], CTRL);
        assert_eq!(run.state.sidebar.below.count(), 2);
        assert!(run.state.sidebar.picks.has(&Selected::Host(web.id)));
        assert_eq!(run.state.sidebar.picks.count(), 1);
        assert_eq!(run.state.picked_to_open().len(), 2);
        assert!(run.state.picked_hosts().is_empty());
        right_click(&mut run, &keys[0]);
        assert!(says(&run, "Open 2"));
        assert!(!says(&run, "Delete…"));
        run.update(|s, _| s.menu = None);
        (0..30).for_each(|_| _ = run.frame(0.016));

        // Shift goes from one group to the next, past its heading.
        click(&mut run, &keys[2]);
        list_key(&mut run, Key::Down, SHIFT);
        assert_eq!(run.state.sidebar.below.count(), 2);
        list_key(&mut run, Key::Command('a'), CTRL);
        let all = found.sessions.len() + found.guests.len();
        assert_eq!(run.state.sidebar.below.count(), all);
        // What folds away is not selected any more.
        run.update(|s, _| s.fold_part(crate::below::Part::Containers));
        assert_eq!(run.state.sidebar.below.count(), found.sessions.len());
        let tabs = run.state.tabs.len();
        list_key(&mut run, Key::Enter, rune::Mods::NONE);
        assert_eq!(run.state.tabs.len(), tabs + found.sessions.len());
    }

    /// Each connection would ask for the password by itself.
    #[test]
    fn several_for_one_host_sign_in_once() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = window(&threads, |s| _ = three_containers(s));
        // It takes connections and says nothing.
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let port = server.local_addr().unwrap().port();
        let mut host = run.state.library.by_title("web-01").unwrap().clone();
        let found = run.state.finds.of(&host).unwrap().clone();
        (host.address, host.port) = ("127.0.0.1".into(), port);
        run.update(move |s, tx| {
            s.library.put(host.clone());
            s.keep_found(&host, found.clone(), &[]);
            let ids = found.guests.iter();
            let ids = ids.map(|g| crate::guests::GuestId::new(host.id, g));
            let ids: Vec<_> = ids.map(Selected::Guest).collect();
            s.sidebar.picks.every(&ids);
            s.open_picks_beside(tx);
        });
        let panes = run.state.tab().unwrap().layout.panes();
        assert_eq!(panes.len(), 3);
        let mut taken = Vec::new();
        for _ in 0..60 {
            run.frame(0.016);
            std::thread::sleep(std::time::Duration::from_millis(10));
            taken.extend(server.accept());
        }
        assert_eq!(taken.len(), 1);
        let run_of = |run: &Runtime<Window>, id: &PaneId| run.state.panes[id].run.clone();
        assert!(panes.iter().all(|p| run_of(&run, p) == Run::Connecting));
        // What keeps the first one out is told for all.
        taken.clear();
        let begin = std::time::Instant::now();
        let failed = |r: Run| matches!(r, Run::Failed { .. });
        while !panes.iter().all(|p| failed(run_of(&run, p))) {
            assert!(begin.elapsed().as_secs() < 20);
            run.frame(0.016);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(server.accept().is_err(), "it tried once");
    }

    #[test]
    fn no_room_for_monitoring_is_told_apart() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = window(&threads, work);
        let id = run.state.focused().unwrap();
        run.update(move |s, _| s.panes.get_mut(&id).unwrap().monitor = Monitor::full());
        (0..30).for_each(|_| _ = run.frame(0.016));
        assert!(!says(&run, "CPU"));
        let words = "No monitoring: too many sessions on this connection";
        assert!(says(&run, words));
    }

    #[test]
    fn a_session_that_is_open_is_not_opened_again() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = window(&threads, files_below);
        let web = run.state.library.by_title("web-01").unwrap().clone();
        let found = run.state.finds.of(&web).unwrap().clone();
        let id = crate::guests::MuxId::new(web.id, &found.sessions[0]);
        let double = |run: &mut Runtime<Window>, key: &str| {
            let ([left, top, w, h], _) = run.presented(key).unwrap();
            let (x, y) = (left + w / 2.0, top + h / 2.0);
            for _ in 0..2 {
                run.pointer_move(x, y);
                run.pointer_down(x, y);
                run.pointer_up(x, y);
                run.frame(0.016);
            }
            (0..60).for_each(|_| _ = run.frame(0.016));
        };
        let tabs = run.state.tabs.len();
        double(&mut run, &id.key());
        assert_eq!(run.state.tabs.len(), tabs + 1);
        let pane = run.state.focused().unwrap();
        // As if it had connected.
        run.state.panes.get_mut(&pane).unwrap().run = Run::Live;
        assert_eq!(run.state.attached_to(&id), Some(pane));
        run.update(|s, tx| s.show_tab(0, tx));
        run.state.settings.sidebar_files = true;
        (0..60).for_each(|_| _ = run.frame(0.016));
        double(&mut run, &id.key());
        assert_eq!(run.state.tabs.len(), tabs + 1);
        assert_eq!(run.state.focused(), Some(pane));
        // One that has ended is opened anew.
        run.state.panes.get_mut(&pane).unwrap().run = Run::Ended(String::new());
        assert_eq!(run.state.attached_to(&id), None);
    }

    #[test]
    fn local_shells_are_listed_removed_and_added_again() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_tabs(&threads);
        let settle = |run: &mut Runtime<Window>| (0..60).for_each(|_| _ = run.frame(0.016));
        settle(&mut run);
        assert!(run.presented("shell-Debian").is_some());
        run.update(|s, _| s.hide_shell("Debian"));
        settle(&mut run);
        assert!(run.presented("shell-Debian").is_none());
        assert_eq!(run.state.shells.len(), 5, "only the list is without it");
        run.update(|s, tx| s.show(Dialog::local_shells(), tx));
        settle(&mut run);
        let [x, y, w, h] = run.presented("list-Debian").unwrap().0;
        run.pointer_down(x + w - 10.0, y + h / 2.0);
        run.pointer_up(x + w - 10.0, y + h / 2.0);
        run.update(|s, tx| s.close_dialog(tx));
        settle(&mut run);
        assert!(run.presented("shell-Debian").is_some());
        run.update(|s, _| s.fold_shells());
        settle(&mut run);
        assert!(run.presented("shell-Debian").is_none());
        // Looking for it finds it in a folded group too.
        run.update(|s, _| s.sidebar.filter = crate::state::field("deb"));
        settle(&mut run);
        assert!(run.presented("shell-Debian").is_some());
        assert!(run.presented("shell-PowerShell").is_none());
    }

    #[test]
    fn enter_opens_the_shell_that_was_looked_for() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_tabs(&threads);
        let mut enter = |words: &str| {
            let words = words.to_owned();
            run.update(move |s, tx| {
                s.sidebar.filter = crate::state::field(&words);
                let (key, mods) = (rune::Key::Enter, rune::Mods::NONE);
                s.filter_key(&rune::KeyEvent { key, mods }, tx);
            });
            run.state.focused_pane().unwrap().source.clone()
        };
        assert!(matches!(enter("debian"), Source::Local(shell) if shell.name == "Debian"));
        assert!(matches!(enter("debian.example"), Source::Remote(_)));
    }

    #[test]
    fn a_guest_or_session_alone_can_bring_its_host_into_the_search() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = window(&threads, guests);
        let nas = run.state.library.by_title("nas").unwrap();
        let host = crate::sidebar::host_key(nas.id);
        let found = run.state.finds.of(nas).unwrap();
        let guest = found
            .guests
            .iter()
            .find(|g| g.name == "homebridge")
            .unwrap();
        let guest = crate::guests::GuestId::new(nas.id, guest).key();
        let session = run.state.session_with("review").unwrap().key();
        for (query, shown, hidden) in [
            ("homebridge", &guest, &session),
            ("review", &session, &guest),
        ] {
            run.update(move |s, _| s.sidebar.filter = crate::state::field(query));
            (0..60).for_each(|_| _ = run.frame(0.016));
            assert!(run.presented(&host).is_some());
            assert!(run.presented(shown).is_some());
            assert!(run.presented(hidden).is_none());
        }
    }

    #[test]
    fn arrows_in_the_search_choose_what_enter_opens() {
        use rune::Key;
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_tabs(&threads);
        let search = |run: &mut Runtime<Window>, words: &str, keys: &[Key]| {
            let (words, keys) = (words.to_owned(), keys.to_vec());
            run.update(move |s, tx| {
                s.sidebar.filter = crate::state::field(&words);
                for key in keys {
                    let mods = rune::Mods::NONE;
                    s.filter_key(&rune::KeyEvent { key, mods }, tx);
                }
            });
            run.state.focused_pane().unwrap().host().map(|h| h.id)
        };
        let best = search(&mut run, "web", &[Key::Enter]);
        let down = search(&mut run, "web", &[Key::Down, Key::Enter]);
        let up = search(&mut run, "web", &[Key::Up, Key::Enter]);
        assert!(down != best || up != best, "another match was opened");
        let keys = [Key::Down, Key::Down, Key::Up, Key::Up, Key::Enter];
        assert_eq!(search(&mut run, "web", &keys), best, "and back again");
        let again = search(&mut run, "web", &[Key::Enter]);
        assert_eq!(again, best, "a new search begins at the best match");
    }

    #[test]
    fn a_pinned_host_is_above_the_shells_and_folders() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_tabs(&threads);
        let id = run.state.library.by_title("nas").unwrap().id;
        let top = |run: &Runtime<Window>, key: &str| run.presented(key).unwrap().0[1];
        let key = crate::sidebar::host_key(id);
        run.update(move |s, _| _ = s.change_hosts(|l| l.pin(&[id], true)));
        (0..60).for_each(|_| _ = run.frame(0.016));
        assert!(top(&run, &key) < top(&run, "shells"));
        assert!(top(&run, "shells") < top(&run, "folder-Work"));
    }

    #[test]
    fn the_title_bar_of_a_full_screen_mac_moves_everything_down() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_tabs(&threads);
        let place = |run: &Runtime<Window>| run.presented("settings").unwrap().0;
        let term = format!("term-{}", order(&run.state).0[0][0]);
        let size = |run: &Runtime<Window>| run.presented(&term).unwrap().0[3];
        let (up, tall) = (place(&run)[1], size(&run));
        let settle = |run: &mut Runtime<Window>| (0..60).for_each(|_| _ = run.frame(0.016));
        run.set_full_screen(true);
        run.set_chrome_insets(rune::ChromeInsets::default().with_top(32.0));
        settle(&mut run);
        assert_eq!(place(&run)[1], up + 32.0);
        assert_eq!(
            size(&run),
            tall,
            "a program in a terminal hears nothing of it"
        );
        // The updates of the window's state go through its handle, which nothing runs here.
        run.state.lowered = 32.0;
        run.set_chrome_insets(rune::ChromeInsets::default());
        run.pointer_move(300.0, 50.0);
        settle(&mut run);
        assert_eq!(
            place(&run)[1],
            up + 32.0,
            "the pointer is on its way to a tab"
        );
        run.pointer_move(600.0, 400.0);
        settle(&mut run);
        assert_eq!(place(&run)[1], up);
    }

    #[test]
    fn the_mark_of_a_tab_glides_to_the_next_one() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        for calm in [false, true] {
            let mut run = with_tabs(&threads);
            run.set_system_reduced_motion(calm);
            run.frame(0.016);
            let place = |run: &Runtime<Window>, key: &str| run.presented(key).unwrap().0;
            let tab = |run: &Runtime<Window>, at: usize| {
                place(run, &crate::view::tab_key(run.state.tabs[at].id))
            };
            let from = run.state.active;
            assert_eq!(place(&run, "tab-mark"), tab(&run, from));
            let show = |run: &mut Runtime<Window>, at: usize| {
                let [x, y, w, h] = tab(run, at);
                let at = (x + w * 0.5, y + h * 0.5);
                run.pointer_move(at.0, at.1);
                run.pointer_down(at.0, at.1);
                run.pointer_up(at.0, at.1);
                run.frame(0.016);
                run.frame(0.016);
            };
            show(&mut run, 2);
            assert_eq!(run.state.active, 2, "the tab itself does not wait");
            let (mark, end) = (place(&run, "tab-mark")[0], tab(&run, 2)[0]);
            match calm {
                true => assert_eq!(mark, end),
                false => assert!(mark < end && mark > tab(&run, from)[0], "{mark}"),
            }
            // On to another one before it is there.
            show(&mut run, 1);
            (0..12).for_each(|_| _ = run.frame(0.016));
            // The tabs themselves may still be on their way to a new width.
            let (mark, end) = (place(&run, "tab-mark"), tab(&run, 1));
            assert!((mark[0] - end[0]).abs() < 1.0, "{mark:?} {end:?}");
        }
    }

    #[test]
    fn a_card_tells_more_about_the_host_under_the_pointer() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_tabs(&threads);
        let id = run.state.library.by_title("web-02").unwrap().id;
        let key = crate::sidebar::host_key(id);
        let line = run.presented(key.as_str()).unwrap().0;
        run.update(|s, tx| s.show_card(id, tx));
        run.frame(0.016);
        run.frame(0.016);
        let card = run.presented("host-card").unwrap().0;
        assert!(card[0] >= line[0] + line[2], "it is beside the list");
        assert!((card[1] - line[1]).abs() < 1.0);
        assert_eq!(run.presented(key.as_str()).unwrap().0, line);
        run.pointer_move(line[0] + 60.0, line[1] + 10.0);
        run.pointer_down(line[0] + 60.0, line[1] + 10.0);
        run.pointer_up(line[0] + 60.0, line[1] + 10.0);
        run.frame(0.016);
        assert!(run.state.sidebar.card.is_closed());

        // Also where it is after scrolling.
        let one = run.state.library.host(id).unwrap().clone();
        run.update(|s, _| {
            for at in 0..60 {
                let name = format!("zoo-{at:02}");
                let id = tty_core::HostId(0);
                s.library.put(Host {
                    id,
                    name,
                    ..one.clone()
                });
            }
        });
        run.frame(0.016);
        let id = run.state.library.by_title("zoo-40").unwrap().id;
        let key = crate::sidebar::host_key(id);
        let shown = key.clone();
        run.update(move |_, tx| tx.scroll_into_view_in(crate::sidebar::LIST, shown));
        (0..60).for_each(|_| _ = run.frame(0.016));
        run.update(|s, tx| s.show_card(id, tx));
        (0..20).for_each(|_| _ = run.frame(0.016));
        let (card, line) = (run.presented("host-card"), run.presented(key.as_str()));
        let (card, line) = (card.unwrap().0, line.unwrap().0);
        assert!(line[1] > 0.0 && line[1] < 760.0, "{line:?}");
        assert!((card[1] - line[1]).abs() < 190.0, "{card:?} {line:?}");
        assert!(card[1] + card[3] < 760.0);
    }

    #[test]
    fn the_first_frame_already_takes_clicks() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let size = (1180.0, 760.0);
        let app = App::new(AppSpec::without_init(NAME, size, crate::view::view));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let window = Window::new(link, None);
        assert!(window.is_untouched());
        let mut run = Runtime::new(window, crate::view::view, size, Env::default());
        run.frame(0.016);
        let key = crate::actions::Action::NewHost.name();
        let ([left, top, w, h], _) = run.presented(key).unwrap();
        run.pointer_down(left + w / 2.0, top + h / 2.0);
        run.pointer_up(left + w / 2.0, top + h / 2.0);
        run.frame(0.016);
        assert!(run.state.dialog.is_some(), "the light is still coming on");

        let mut s = run.state;
        work(&mut s);
        assert!(
            !s.is_untouched(),
            "it comes in once, not with every last tab"
        );
    }

    #[test]
    fn the_whole_interface_can_be_larger() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = window(&threads, |s| {
            s.dialog = Some(Dialog::Settings);
            s.settings_page = crate::settings::Page::Look;
        });
        for size in [110, 120, 130, 140, 150, 150] {
            run.click("interface-larger");
            run.frame(0.016);
            assert_eq!(run.state.settings.interface_size, size);
        }
        assert_eq!(run.zoom(), 1.5);
        // A file with nonsense in it leaves the window usable.
        run.state.settings.interface_size = 9000;
        assert_eq!(run.state.settings.interface_scale(), 1.5);
    }

    #[test]
    fn ctrl_and_the_wheel_change_the_text_size() {
        for name in ["work", "split"] {
            let threads = tokio::runtime::Runtime::new().unwrap();
            let size = (1180.0, 760.0);
            let app = App::new(AppSpec::without_init(NAME, size, crate::view::view));
            let link = Link {
                app: app.handle(),
                runtime: threads.handle().clone(),
            };
            let mut window = Window::new(link, None);
            let scene = SCENES.iter().find(|(n, _)| *n == name).unwrap().1;
            scene(&mut window);
            let mut run = Runtime::new(window, crate::view::view, size, Env::default());
            run.frame(0.016);
            let mut turn = |notches: f32| {
                assert!(run.pinch_wheel(700.0, 400.0, notches * 40.0, Some(notches)));
                run.frame(0.016);
                run.state.settings.font_size
            };
            assert_eq!(turn(1.0), 15.0, "{name}");
            assert_eq!(turn(-3.0), 12.0, "{name}");
            // A finer wheel gets there in parts.
            assert_eq!(turn(0.5), 12.0, "{name}");
            assert_eq!(turn(0.5), 13.0, "{name}");
        }
    }

    /// A name with a sign in it that turns text around would show the command backwards.
    #[test]
    fn a_name_can_not_disguise_the_command() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let run = window(&threads, |_| {});
        let mut found = moba();
        found.hosts.truncate(1);
        found.hosts[0].name = format!("app\u{202e}{}", "x".repeat(5000));
        let Dialog::Confirm(confirm) = run.state.import_dialog(found) else {
            panic!("a question");
        };
        assert!(!confirm.quote.contains('\u{202e}') && confirm.quote.len() < 300);
        assert!(confirm.quote.ends_with("x: sudo -i"));
    }

    #[test]
    fn ports_of_a_host_can_be_edited_without_a_connection() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = window(&threads, |_| {});
        let host = tty_core::Host::parse_target("me@forwards.example").unwrap();
        let id = run.state.library.put(host);
        let ports = |s: &Window| {
            s.library
                .host(id)
                .unwrap()
                .forwards()
                .cloned()
                .collect::<Vec<_>>()
        };
        run.update(|s, tx| s.show_host_ports(id, tx));
        run.update(|s, tx| s.type_port(1, "2222", "localhost:22", tx));
        let remote = tty_core::Forward::parse_remote("2222", "22").unwrap();
        assert_eq!(ports(&run.state), [remote]);
        // The same port on this computer is another one, but not twice.
        run.update(|s, tx| s.type_port(0, "2222", "80", tx));
        run.update(|s, tx| s.type_port(2, "2222", "", tx));
        run.update(|s, tx| s.type_port(1, "2222", "23", tx));
        assert_eq!(ports(&run.state).len(), 2);
        run.frame(0.016);
        click(&mut run, "port-remote-2222");
        assert_eq!(ports(&run.state).len(), 1);
        assert!(!ports(&run.state)[0].remote);
    }

    #[test]
    fn an_import_marks_what_needs_attention() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = window(&threads, |_| {});
        run.update(|s, tx| s.offer_import(moba(), tx));
        let Some(Dialog::Confirm(confirm)) = &run.state.dialog else {
            panic!("a question");
        };
        let said = "Startup commands, typed on connect:\n\
                    app-01: sudo -i\n\
                    app-02: cd /srv/app; git status\n\n\
                    Needs attention, marked in the list:\n\
                    backup: Key file not found: C:\\keys\\backup.ppk";
        assert_eq!(
            confirm.words,
            "Passwords are not imported. Startup commands: 2."
        );
        assert_eq!(confirm.quote, said);
        run.update(|s, tx| s.answer_sure(tx));
        let backup = |s: &Window| s.library.by_title("backup").unwrap().clone();
        let host = backup(&run.state);
        assert_eq!(host.import_notes.len(), 1);
        assert!(
            run.state
                .library
                .by_title("app-01")
                .unwrap()
                .import_notes
                .is_empty()
        );
        // Whoever saves the dialog has seen it.
        run.update(|s, tx| s.show(Dialog::for_host(host), tx));
        run.update(|s, tx| s.save_host(tx));
        assert!(run.state.dialog.is_none());
        assert!(backup(&run.state).import_notes.is_empty());
    }

    /// Two tabs with one pane each, and the split one: 1 | 2 over 3, then 4, then 5.
    fn with_tabs(threads: &tokio::runtime::Runtime) -> Runtime<Window> {
        let size = (1180.0, 760.0);
        let app = App::new(AppSpec::without_init(NAME, size, crate::view::view));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let mut s = Window::new(link, None);
        split(&mut s);
        for title in ["db-replica", "nas"] {
            let empty = screen(&s, 80, 24, "", None);
            let source = remote(&s, title);
            s.open_picture(source, empty, None);
        }
        let mut run = Runtime::new(s, crate::view::view, size, Env::default());
        // Until the tabs are as wide as they get.
        (0..60).for_each(|_| _ = run.frame(0.016));
        run
    }

    /// The ids of the panes, tab by tab, and which tab shows.
    fn order(s: &Window) -> (Vec<Vec<u64>>, usize) {
        let ids = |t: &crate::state::Tab| t.layout.panes().iter().map(|p| p.0).collect();
        (s.tabs.iter().map(ids).collect(), s.active)
    }

    /// Where a part of an element is, in the window.
    fn part(run: &Runtime<Window>, key: &str, x: f32, y: f32) -> (f32, f32) {
        let ([left, top, w, h], _) = run.presented(key).unwrap();
        (left + w * x, top + h * y)
    }

    fn hold(run: &mut Runtime<Window>, from: (f32, f32), to: (f32, f32)) {
        run.pointer_move(from.0, from.1);
        run.pointer_down(from.0, from.1);
        run.pointer_move(from.0 + 8.0, from.1);
        run.frame(0.016);
        run.pointer_move(to.0, to.1);
        run.frame(0.016);
    }

    fn drop_at(run: &mut Runtime<Window>, to: (f32, f32)) {
        run.pointer_up(to.0, to.1);
        run.frame(0.016);
        run.frame(0.016);
        assert!(run.state.carry.is_none());
    }

    #[test]
    fn a_tab_is_dropped_beside_a_pane_and_taken_out_again() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_tabs(&threads);
        let tab = |run: &Runtime<Window>, at: usize| crate::view::tab_key(run.state.tabs[at].id);
        let ids = order(&run.state).0;
        let [a, b, c, d, e] = ids.concat()[..] else {
            panic!("{ids:?}");
        };
        run.state.tabs[0].together = Some([PaneId(a), PaneId(b)].into());

        let from = part(&run, &tab(&run, 1), 0.3, 0.5);
        let to = part(&run, &format!("term-{a}"), 0.1, 0.5);
        hold(&mut run, from, to);
        assert!(run.presented("drop-place").is_some());
        drop_at(&mut run, to);
        assert_eq!(order(&run.state), (vec![vec![d, a, b, c], vec![e]], 0));
        assert_eq!(run.state.tabs[0].focus, PaneId(d));
        assert!(
            !run.state.tabs[0].takes_typing(PaneId(d)),
            "it is not typed into without being asked for"
        );
        assert_eq!(run.state.panes.len(), 5);

        // Within the tab, and then out of it to before the last tab.
        let head = |run: &Runtime<Window>, id: u64| {
            let (x, y) = part(run, &format!("term-{id}"), 0.3, 0.0);
            (x, y - 15.0)
        };
        let (from, to) = (head(&run, a), part(&run, &format!("term-{c}"), 0.5, 0.9));
        hold(&mut run, from, to);
        drop_at(&mut run, to);
        assert_eq!(order(&run.state), (vec![vec![d, b, c, a], vec![e]], 0));
        let (from, to) = (head(&run, a), part(&run, &tab(&run, 1), 0.2, 0.5));
        hold(&mut run, from, to);
        assert!(run.presented("drop-mark").is_some());
        drop_at(&mut run, to);
        assert_eq!(
            order(&run.state),
            (vec![vec![d, b, c], vec![a], vec![e]], 1)
        );
        assert!(run.state.tabs[0].together.is_some());
        assert!(!run.state.tabs[0].takes_typing(PaneId(a)));

        // Dropped on itself, it stays.
        let (from, to) = (head(&run, a), part(&run, &format!("term-{a}"), 0.5, 0.5));
        hold(&mut run, from, to);
        assert!(run.presented("drop-place").is_none());
        drop_at(&mut run, to);
        assert_eq!(order(&run.state).0.len(), 3);
    }

    /// Wherever it is let go, it lies where the filled place was.
    #[test]
    fn what_is_dropped_goes_where_the_place_showed() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let settle = |run: &mut Runtime<Window>| (0..60).for_each(|_| _ = run.frame(0.016));
        let mut seen = std::collections::BTreeSet::new();
        for step in 0..63 {
            let mut run = with_tabs(&threads);
            let id = run.state.tabs[1].focus.0;
            let from = part(&run, &crate::view::tab_key(run.state.tabs[1].id), 0.3, 0.5);
            let shown = format!("panes-{}", run.state.tabs[0].id);
            let across = [0.01, 0.1, 0.25, 0.45, 0.5, 0.55, 0.75, 0.9, 0.99];
            let down = [0.01, 0.1, 0.3, 0.5, 0.7, 0.9, 0.99];
            let to = part(&run, &shown, across[step % 9], down[step / 9]);
            hold(&mut run, from, to);
            settle(&mut run);
            let place = run.presented("drop-place").expect("a place shows").0;
            drop_at(&mut run, to);
            settle(&mut run);
            let there = run.presented(format!("pane-{id}").as_str()).unwrap().0;
            let off = (0..4).map(|n| (place[n] - there[n]).abs());
            assert!(off.fold(0.0, f32::max) < 4.0, "{to:?}: {place:?} {there:?}");
            assert!(run.presented("drop-place").is_none());
            seen.insert(place.map(|v| v as i32));
        }
        assert_eq!(seen.len(), 4 + 4 * 3, "every side can be reached");
    }

    #[test]
    fn what_cannot_be_dropped_says_why() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_tabs(&threads);
        let from = part(&run, &crate::view::tab_key(run.state.tabs[0].id), 0.3, 0.5);
        let to = part(&run, &format!("panes-{}", run.state.tabs[0].id), 0.3, 0.5);
        let before = order(&run.state);
        hold(&mut run, from, to);
        assert!(run.presented("drop-place").is_none());
        assert!(run.presented("drop-hint").is_some());
        drop_at(&mut run, to);
        assert_eq!(order(&run.state), before);
    }

    #[test]
    fn a_tab_with_several_sessions_has_their_number() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_tabs(&threads);
        assert!(run.presented("sessions").is_some());
        let first = run.state.tabs[0].focus;
        run.update(|s, _| s.tabs[0].layout = Layout::Pane(first));
        (0..60).for_each(|_| _ = run.frame(0.016));
        assert!(run.presented("sessions").is_none());
    }

    #[test]
    fn typing_goes_to_every_session_but_those_left_out() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_tabs(&threads);
        let ids = run.state.tabs[0].layout.panes();
        let (first, last) = (ids[0], ids[2]);
        run.state.tabs[0].focus = first;
        assert_eq!(run.state.typed_into(first), [first]);
        click(&mut run, "together-switch");
        assert_eq!(run.state.typed_into(first), ids);
        assert!(run.presented("together").is_some());
        assert!(run.presented("left-out").is_none());

        // One that begins again while a paste is asked about is not pasted into.
        run.update(move |s, _| s.untick(last));
        assert_eq!(run.state.still_typed_into(&ids), ids[..2]);
        assert_eq!(run.state.still_typed_into(&[last]), [last]);
        run.frame(0.016);
        assert_eq!(run.state.typed_into(first), ids[..2]);
        assert_eq!(run.state.typed_into(last), [last], "it has its typing");
        assert!(run.presented("left-out").is_some());
        // Sessions of other tabs are never part of it.
        let other = run.state.tabs[1].focus;
        assert_eq!(run.state.typed_into(other), [other]);
        click(&mut run, "together-switch");
        assert!(run.state.tabs[0].together.is_none());

        // Space presses a line, but there is none for the list itself.
        let ids: Vec<_> = run.state.library.hosts().iter().map(|h| h.id).collect();
        let every: Vec<_> = ids.into_iter().map(Selected::Host).collect();
        run.state.sidebar.picks.every(&every);
        run.state.settings.sidebar_files = false;
        run.update(|_, tx| tx.focus_when_shown(crate::sidebar::LIST, false));
        (0..30).for_each(|_| _ = run.frame(0.016));
        for key in [Key::Text(" ".into()), Key::Command(' ')] {
            run.key(rune::KeyEvent {
                key,
                mods: Default::default(),
            });
            run.frame(0.016);
        }
        assert_eq!(run.state.sidebar.picks.count(), every.len());

        // A folder stands for the hosts in it, but not for its desktops.
        let work = Selected::Folder("Work".into());
        run.state.sidebar.picks.only(work);
        let hosts = run.state.picked_hosts();
        let ssh = |h: &&Host| h.protocol == Protocol::Ssh;
        assert_eq!(
            run.state.picked_to_connect().len(),
            hosts.iter().filter(ssh).count()
        );
        assert!(hosts.len() > run.state.picked_to_connect().len());
    }

    #[test]
    fn tab_goes_from_a_new_password_to_its_repetition() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_tabs(&threads);
        run.update(|s, tx| {
            s.dialog = Some(crate::safe::first_one());
            tx.focus_when_shown(s.first(), false);
        });
        (0..30).for_each(|_| _ = run.frame(0.016));
        let mut press = |keys: &[(Key, bool)]| {
            for (key, shift) in keys {
                let mods = rune::Mods {
                    shift: *shift,
                    ..Default::default()
                };
                let key = key.clone();
                run.key(rune::KeyEvent { key, mods });
                run.frame(0.016);
            }
            let Some(Dialog::Safe(form)) = &run.state.dialog else {
                panic!("the dialog closed");
            };
            form.typed_new().map(str::to_owned)
        };
        let text = |text: &str| (Key::Text(text.into()), false);
        let typed = press(&[text("seven"), (Key::Tab, false), text(" "), text("x")]);
        assert_eq!(typed, ["seven", " x"]);
        // The button is still there for the keyboard, one step back.
        let typed = press(&[(Key::Tab, true), text(" ")]);
        assert_ne!(typed[0], "seven");
        assert!(typed[0].len() == 20 && typed[1].is_empty(), "{typed:?}");
        // From there the keyboard is on "Copy", which is enough to go on, and on nothing that types.
        assert_eq!(press(&[text(" ")]), typed);
    }

    #[test]
    fn the_scroll_bar_ends_with_the_terminal() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_tabs(&threads);
        let id = run.state.tabs[0].focus;
        run.state.active = 0;
        let (total, len) = (200_000, 40);
        let mut thumb = |offset: u64| {
            run.update(move |s, _| {
                let pane = s.panes.get_mut(&id).unwrap();
                let bar = &mut pane.screen.as_mut().unwrap().scrollbar;
                (bar.total, bar.offset, bar.len) = (total, offset, len);
            });
            (0..5).for_each(|_| _ = run.frame(0.016));
            let [_, top, _, room] = run.presented(&format!("term-{}", id.0)).unwrap().0;
            let key = format!("scroll-thumb-{}", id.0);
            let [_, y, _, h] = run.presented(&key).unwrap().0;
            assert!((h - 20.0).abs() < 0.5, "{h}");
            assert!(y >= top && y + h <= top + room, "{y} in {top}, {room}");
            (y - top) / (room - h)
        };
        assert!(thumb(0) < 0.02);
        assert!((thumb(total / 2) - 0.5).abs() < 0.02);
        assert!(thumb(total - len - 1) > 0.98);
    }

    #[test]
    fn a_narrow_pane_shows_its_whole_name() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_tabs(&threads);
        run.update(|s, _| eight(s));
        let name = |run: &Runtime<Window>, at: usize| {
            let id = run.state.tabs[0].layout.panes()[at];
            let key = format!("pane-name-{}", id.0);
            run.presented(key.as_str()).unwrap().0[2]
        };
        (0..60).for_each(|_| _ = run.frame(0.016));
        let whole = name(&run, 5);
        assert!(whole > 40.0, "{whole}");
        // A long tag gives way to it.
        run.update(|s, _| {
            let tag = Tag {
                name: "Production Customer Nord".into(),
                color: TagColor::Red,
                production: true,
            };
            let changed = s.library.change_tags(&[("prod".into(), tag)], &[]);
            assert!(changed.is_ok());
        });
        (0..60).for_each(|_| _ = run.frame(0.016));
        let id = run.state.tabs[0].layout.panes()[5];
        let tag = run.state.tag_of(&run.state.panes[&id]).unwrap();
        assert_eq!(tag.name, "Production Customer Nord");
        assert!((name(&run, 5) - whole).abs() < 1.0, "{}", name(&run, 5));
        (0..60).for_each(|_| _ = run.frame(0.016));
        for tab in run.state.tabs[0].layout.panes() {
            let key = format!("pane-buttons-{}", tab.0);
            let head = part(&run, &format!("term-{}", tab.0), 0.5, 0.0);
            assert_eq!(run.presented(key.as_str()).unwrap().1, 0.0);
            run.pointer_move(head.0, head.1 - 12.0);
            (0..30).for_each(|_| _ = run.frame(0.016));
            assert_eq!(run.presented(key.as_str()).unwrap().1, 1.0);
        }
        // They work there, too.
        let last = run.state.tabs[0].layout.panes()[7];
        click(&mut run, &format!("close-{}", last.0));
        assert_eq!(run.state.tabs[0].layout.panes().len(), 7);
    }

    /// Only the lines in sight are made, and every one can still be reached.
    #[test]
    fn a_long_list_has_all_its_hosts() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_tabs(&threads);
        run.state.settings.sidebar_files = false;
        run.update(|s, _| {
            for n in 0..600 {
                s.library.put(Host {
                    name: format!("srv-{n:04}"),
                    folder: format!("Site {}", n / 100),
                    address: format!("10.0.0.{n}"),
                    ..Host::default()
                });
            }
        });
        let settle = |run: &mut Runtime<Window>| (0..60).for_each(|_| _ = run.frame(0.016));
        settle(&mut run);
        for name in ["srv-0599", "srv-0250", "srv-0000"] {
            let id = run.state.library.by_title(name).unwrap().id;
            let key = crate::sidebar::host_key(id);
            assert!(run.presented(key.as_str()).is_none(), "{name}");
            let to = key.clone();
            run.update(move |_, tx| tx.scroll_into_view_in(crate::sidebar::LIST, to));
            settle(&mut run);
            let [_, y, _, h] = run.presented(key.as_str()).expect(name).0;
            let [_, top, _, room] = run.presented(crate::sidebar::LIST).unwrap().0;
            assert!(y >= top - 1.0 && y + h <= top + room + 1.0, "{name}");
            click(&mut run, &key);
            assert!(run.state.sidebar.picks.has(&Selected::Host(id)));
        }
    }

    /// Prints how long a frame takes: cargo test --release --features demo -- --ignored --nocapture
    #[test]
    #[ignore = "measures"]
    fn many_hosts_and_tabs() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        for (hosts, tabs) in [(10, 5), (500, 5), (10, 100), (500, 100), (2000, 200)] {
            let mut run = with_tabs(&threads);
            for n in 0..hosts {
                run.state.library.put(Host {
                    name: format!("srv-{n:04}"),
                    folder: format!("Site {}/Rack {}", n / 100, n / 20),
                    address: format!("10.0.{}.{}", n / 250, n % 250),
                    ..Host::default()
                });
            }
            for n in 0..tabs {
                let empty = screen(&run.state, 80, 24, "", None);
                let source = remote(&run.state, &format!("srv-{n:04}"));
                run.state.open_picture(source, empty, None);
            }
            run.state.settings.sidebar_files = false;
            (0..90).for_each(|_| _ = run.frame(0.016));
            let mut time = |what: &str, step: &mut dyn FnMut(&mut Runtime<Window>, usize)| {
                let start = std::time::Instant::now();
                for n in 0..40 {
                    step(&mut run, n);
                    run.frame(0.016);
                }
                let each = start.elapsed().as_secs_f64() * 1000.0 / 40.0;
                println!("{hosts} hosts, {tabs} tabs, {what}: {each:.1} ms");
            };
            time("redraw", &mut |run, _| run.update(|_, _| {}));
            time("switch tab", &mut |run, n| {
                run.update(|s, tx| s.show_tab(n % s.tabs.len(), tx));
            });
            time("pointer over the list", &mut |run, n| {
                run.pointer_move(100.0, 120.0 + n as f32 * 10.0);
            });
            time("drag along the list", &mut |run, n| {
                if n == 0 {
                    run.pointer_move(100.0, 400.0);
                    run.pointer_down(100.0, 400.0);
                }
                run.pointer_move(100.0, 120.0 + n as f32 * 10.0);
            });
            assert!(run.state.sidebar.moving.is_some());
        }
    }

    #[test]
    fn a_pane_may_close_while_something_is_dragged() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        // The one that is dragged, and the one it is held over.
        for dragged in [true, false] {
            let mut run = with_tabs(&threads);
            let (tab, over) = (run.state.tabs[1].id, run.state.tabs[0].layout.panes()[0]);
            let gone = match dragged {
                true => run.state.tabs[1].focus,
                false => over,
            };
            let from = part(&run, &crate::view::tab_key(tab), 0.3, 0.5);
            let to = part(&run, &format!("term-{}", over.0), 0.1, 0.5);
            hold(&mut run, from, to);
            run.state.panes.remove(&gone);
            run.state
                .tabs
                .retain_mut(|t| !t.layout.panes().contains(&gone) || t.lose(gone));
            run.frame(0.016);
            drop_at(&mut run, to);
            let mut shown = order(&run.state).0.concat();
            shown.sort();
            let there: Vec<u64> = run.state.panes.keys().map(|id| id.0).collect();
            assert_eq!(shown, there);
            assert_eq!(there.len(), 4);
        }
    }

    #[test]
    fn tabs_change_places_and_show_when_held_over() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_tabs(&threads);
        let tab = |run: &Runtime<Window>, at: usize| crate::view::tab_key(run.state.tabs[at].id);
        let ids: Vec<u64> = run.state.tabs.iter().map(|t| t.id).collect();
        let tabs = |s: &Window| s.tabs.iter().map(|t| t.id).collect::<Vec<_>>();

        let (from, to) = (
            part(&run, &tab(&run, 0), 0.3, 0.5),
            part(&run, &tab(&run, 1), 0.8, 0.5),
        );
        hold(&mut run, from, to);
        drop_at(&mut run, to);
        assert_eq!(tabs(&run.state), [ids[1], ids[0], ids[2]]);
        assert_eq!(run.state.active, 1, "the same tab still shows");
        let from = part(&run, &tab(&run, 0), 0.3, 0.5);
        let last = part(&run, &tab(&run, 2), 1.0, 0.5);
        let to = (last.0 + 60.0, last.1);
        hold(&mut run, from, to);
        drop_at(&mut run, to);
        assert_eq!(tabs(&run.state), [ids[0], ids[2], ids[1]]);

        // Escape leaves everything as it was, also after another tab came up.
        let from = part(&run, &tab(&run, 0), 0.3, 0.5);
        let to = part(&run, &tab(&run, 1), 0.5, 0.5);
        hold(&mut run, from, to);
        run.state.active = 1;
        run.key(rune::KeyEvent {
            key: Key::Escape,
            mods: Default::default(),
        });
        run.frame(0.016);
        assert!(run.state.carry.is_none());
        assert_eq!(tabs(&run.state), [ids[0], ids[2], ids[1]]);
        assert_eq!(run.state.active, 0);

        // A press without moving still shows the tab.
        let at = part(&run, &tab(&run, 2), 0.3, 0.5);
        run.pointer_move(at.0, at.1);
        run.pointer_down(at.0, at.1);
        run.pointer_up(at.0, at.1);
        run.frame(0.016);
        assert_eq!(run.state.active, 2);
    }

    /// One server with two files, the second one not saved, and two servers without any.
    fn with_open_files(threads: &tokio::runtime::Runtime) -> Runtime<Window> {
        let size = (1180.0, 760.0);
        let app = App::new(AppSpec::without_init(NAME, size, crate::view::view));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let mut s = Window::new(link, None);
        with_files(&mut s);
        let mut run = Runtime::new(s, crate::view::view, size, Env::default());
        run.frame(0.016);
        run.frame(0.016);
        run
    }

    /// The names of the tabs along the top, those of the files of the first, and what shows.
    fn lines(s: &Window) -> (Vec<String>, Vec<String>, String) {
        let name = |t: &crate::state::Tab| s.panes[&t.focus].name().to_owned();
        let roots = s.roots();
        (
            roots.iter().map(|t| name(t)).collect(),
            s.attached(roots[0].id).iter().map(|t| name(t)).collect(),
            s.tab().map(name).unwrap_or_default(),
        )
    }

    fn click(run: &mut Runtime<Window>, key: &str) {
        let at = part(run, key, 0.3, 0.5);
        run.pointer_move(at.0, at.1);
        run.pointer_down(at.0, at.1);
        run.pointer_up(at.0, at.1);
        // What goes away fades first.
        for _ in 0..30 {
            run.frame(0.016);
        }
    }

    #[test]
    fn files_stay_with_their_server() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_open_files(&threads);
        let servers = ["web-01", "db-replica", "nas"].map(String::from).to_vec();
        let files = ["hosts", "shop.conf"].map(String::from).to_vec();
        let shows = |run: &Runtime<Window>| lines(&run.state).2;
        assert_eq!(lines(&run.state), (servers, files, "shop.conf".into()));
        assert!(run.presented("server").is_some());

        // Another server, and back to the file that was in use.
        let tab = |run: &Runtime<Window>, at: usize| crate::view::tab_key(run.state.roots()[at].id);
        let (web, db) = (tab(&run, 0), tab(&run, 1));
        click(&mut run, &db);
        assert_eq!(shows(&run), "db-replica");
        assert!(run.presented("server").is_none(), "no line without files");
        click(&mut run, &web);
        assert_eq!(shows(&run), "shop.conf");
        click(&mut run, &web);
        assert_eq!(shows(&run), "web-01");

        // Along all of them, as they are seen.
        let mut seen = Vec::new();
        for _ in 0..5 {
            run.update(|s, tx| s.next_tab(false, tx));
            seen.push(shows(&run));
        }
        assert_eq!(seen, ["hosts", "shop.conf", "db-replica", "nas", "web-01"]);
        run.update(|s, tx| s.next_tab(true, tx));
        assert_eq!(shows(&run), "nas");
    }

    #[test]
    fn another_servers_files_show_over_the_page() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_open_files(&threads);
        let web = run.state.roots()[0].id;
        run.update(|s, tx| s.open_peek(web, tx));
        run.frame(0.016);
        assert!(run.presented("peek").is_none(), "they are in the line");
        run.update(|s, tx| s.next_tab(false, tx));
        run.frame(0.016);
        run.update(|s, tx| s.open_peek(web, tx));
        run.frame(0.016);
        run.frame(0.016);
        assert!(run.presented("peek").is_some());
        let hosts = run.state.attached(web)[0].focus;
        click(&mut run, &format!("peek-{}", hosts.0));
        assert_eq!(lines(&run.state).2, "hosts");
        assert!(run.presented("peek").is_none());
    }

    #[test]
    fn closing_a_server_asks_for_its_files() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_open_files(&threads);
        let web = run.state.tab_at(run.state.roots()[0].id).unwrap();
        let pane = run.state.tabs[web].focus;
        run.update(|s, tx| s.close_tab(web, tx));
        assert!(matches!(run.state.dialog, Some(Dialog::Confirm(_))));
        assert_eq!(run.state.panes.len(), 5, "nothing closes before that");
        run.state.dialog = None;
        run.update(|s, tx| s.close_pane(pane, tx));
        assert!(run.state.dialog.take().is_some());

        // Its terminal is gone in another way: what is saved goes, the rest stays.
        run.update(|s, tx| s.drop_pane(pane, tx));
        run.frame(0.016);
        let (top, _, shown) = lines(&run.state);
        let mut sorted = top.clone();
        sorted.sort();
        assert_eq!(sorted, ["db-replica", "nas", "shop.conf"]);
        assert_eq!(shown, "shop.conf");
    }

    #[test]
    fn a_terminal_that_ended_stays_for_its_files() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_open_files(&threads);
        let root = run.state.roots()[0];
        let (web, terminal) = (root.id, root.focus);
        run.state.panes.get_mut(&terminal).unwrap().run = Run::Ended(crate::attached::ENDED.into());
        for left in [1, 0] {
            let file = run.state.attached(web)[0].focus;
            run.update(|s, tx| s.drop_pane(file, tx));
            assert_eq!(run.state.attached(web).len(), left);
            assert_eq!(run.state.panes.contains_key(&terminal), left > 0);
        }
        assert_eq!(lines(&run.state).0, ["db-replica", "nas"]);
    }

    /// The first server's terminal, which ended and could still be read from, and its tab.
    fn ended(run: &mut Runtime<Window>, why: &str) -> (u64, PaneId) {
        let root = run.state.roots()[0];
        let (web, terminal) = (root.id, root.focus);
        let pane = run.state.panes.get_mut(&terminal).unwrap();
        pane.run = Run::Ended(why.into());
        pane.files = Some(FilesPanel::picture("/srv", Vec::new()));
        (web, terminal)
    }

    #[test]
    fn a_connection_ends_with_the_last_file_open_through_it() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_open_files(&threads);
        let (web, terminal) = ended(&mut run, "Ended with code 1");
        for left in [1, 0] {
            let file = run.state.attached(web)[0].focus;
            run.update(|s, tx| s.drop_pane(file, tx));
            // It stays, to show its code. Its connection does not.
            let pane = &run.state.panes[&terminal];
            assert_eq!(pane.files.is_some(), left > 0);
            assert!(matches!(&pane.run, Run::Ended(why) if why == "Ended with code 1"));
        }
    }

    #[test]
    fn a_connection_outlasts_a_copy_for_the_open_files() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_open_files(&threads);
        let (web, terminal) = ended(&mut run, crate::attached::COPYING);
        let task = threads.spawn(async {}).abort_handle();
        let panel = |s: &mut Window| s.panes.get_mut(&terminal).unwrap().files.take().unwrap();
        let mut copying = panel(&mut run.state);
        copying.picture_transfer("a.zip", task.clone());
        run.state.panes.get_mut(&terminal).unwrap().files = Some(copying);
        run.update(|s, tx| s.let_go(terminal, tx));

        // The copy is through, and the files can still be saved.
        let mut copied = panel(&mut run.state);
        copied.picture_copied();
        run.state.panes.get_mut(&terminal).unwrap().files = Some(copied);
        run.update(|s, tx| s.let_go(terminal, tx));
        let pane = &run.state.panes[&terminal];
        assert!(pane.files.is_some());
        assert!(matches!(&pane.run, Run::Ended(why) if why == crate::attached::ENDED));

        // The other way round, the last file goes first.
        let mut copying = panel(&mut run.state);
        copying.picture_transfer("b.zip", task);
        run.state.panes.get_mut(&terminal).unwrap().files = Some(copying);
        while let Some(file) = run.state.attached(web).first().map(|t| t.focus) {
            run.update(|s, tx| s.drop_pane(file, tx));
        }
        assert!(run.state.panes[&terminal].files.is_some());
        let mut copied = panel(&mut run.state);
        copied.picture_copied();
        run.state.panes.get_mut(&terminal).unwrap().files = Some(copied);
        run.update(|s, tx| s.let_go(terminal, tx));
        assert!(!run.state.panes.contains_key(&terminal));
    }

    #[test]
    fn two_servers_in_one_tab_take_their_saved_files_along() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_open_files(&threads);
        let roots = run.state.roots();
        let (web, terminal, nas) = (roots[0].id, roots[0].focus, roots[2].focus);
        run.update(|s, tx| {
            let unsaved = s.attached(web)[1].focus;
            s.drop_pane(unsaved, tx);
            s.tabs.retain(|t| t.focus != nas);
            let at = s.tab_at(web).unwrap();
            s.tabs[at].layout = Layout::Split(Box::new(Split {
                across: true,
                ratio: 0.5,
                parts: [Layout::Pane(terminal), Layout::Pane(nas)],
            }));
            s.close_tab(at, tx);
        });
        assert_eq!(lines(&run.state).0, ["db-replica"]);
        assert_eq!(run.state.panes.len(), 1);
    }

    #[test]
    fn a_file_is_dragged_beside_its_terminal_and_back() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_open_files(&threads);
        let root = run.state.roots()[0];
        let (web, terminal) = (root.id, root.focus);
        let shop = run.state.attached(web)[1];
        let (key, file) = (crate::view::tab_key(shop.id), shop.focus);
        click(&mut run, "server");
        let (from, to) = (
            part(&run, &key, 0.3, 0.5),
            part(&run, &format!("term-{}", terminal.0), 0.9, 0.5),
        );
        hold(&mut run, from, to);
        drop_at(&mut run, to);
        let at = run.state.tab_at(web).unwrap();
        assert_eq!(run.state.tabs[at].layout.panes(), [terminal, file]);
        assert_eq!(lines(&run.state).1, ["hosts"]);
        let face = run.state.face(&run.state.tabs[at]).unwrap();
        assert_eq!(face.name(), "web-01", "the tab is still the server's");

        // Let go over the tabs along the top, it is in its server's line again.
        let (x, y) = part(&run, &format!("edit-{}", file.0), 0.3, 0.0);
        let to = part(&run, "tab-add", 1.5, 0.5);
        hold(&mut run, (x, y - 15.0), to);
        drop_at(&mut run, to);
        assert_eq!(run.state.roots().len(), 3);
        assert_eq!(lines(&run.state).1, ["hosts", "shop.conf"]);

        // The terminal goes to another server's tab, and its files with it.
        let (x, y) = {
            click(&mut run, "server");
            part(&run, &format!("term-{}", terminal.0), 0.3, 0.0)
        };
        let nas = run.state.roots()[2].id;
        let over = part(&run, &crate::view::tab_key(nas), 0.5, 0.5);
        hold(&mut run, (x, y - 15.0), over);
        run.update(|s, tx| s.show_tab(s.tab_at(nas).unwrap(), tx));
        run.frame(0.016);
        let shown = run.state.tab().unwrap().focus;
        let to = part(&run, &format!("term-{}", shown.0), 0.1, 0.5);
        run.pointer_move(to.0, to.1);
        run.frame(0.016);
        drop_at(&mut run, to);
        assert_eq!(run.state.roots().len(), 2);
        assert_eq!(run.state.attached(nas).len(), 2);
    }

    #[test]
    fn a_split_servers_files_go_to_the_other_terminal() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = with_open_files(&threads);
        let root = run.state.roots()[0];
        let (web, terminal) = (root.id, root.focus);
        run.update(|s, tx| {
            s.show_tab(s.tab_at(web).unwrap(), tx);
            s.split(true, tx);
        });
        run.update(|s, tx| s.drop_pane(terminal, tx));
        assert_eq!(run.state.attached(web).len(), 2);
    }

    /// The input method is on while the kit knows an area for it.
    #[cfg(unix)]
    #[test]
    fn an_input_method_can_be_used_in_a_terminal() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let size = (1180.0, 760.0);
        let app = App::new(AppSpec::without_init(NAME, size, crate::view::view));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let mut s = Window::new(link, None);
        let script = "stty raw -echo; printf shown; head -c 3; printf '\\033[?25lhidden'; cat";
        let ids = [(); 2].map(|()| {
            let id = s.add_pane(Source::Local(Shell {
                args: vec!["-c".into(), script.into()],
                ..Shell::at("/bin/sh")
            }));
            let tab = s.new_tab(Layout::Pane(id), id);
            s.tabs.push(tab);
            id
        });
        s.active = 0;
        let mut run = Runtime::new(s, crate::view::view, size, Env::default());
        run.hooks.on_ime = Some(|s, ime, _| s.ime(ime));
        // Where the input method is, in columns, once the program has printed that.
        let until = |run: &mut Runtime<Window>, id, what: &str| {
            for _ in 0..500 {
                run.update(|s, _| _ = s.take_screen(id));
                run.frame(0.016);
                let screen = run.state.panes[&id].screen.as_ref();
                if screen.is_some_and(|s| s.rows[0].text.trim_end() == what) {
                    (0..60).for_each(|_| _ = run.frame(0.016));
                    let [x, ..] = run.window_ime_area().expect(what);
                    let ([left, ..], _) = run.presented(&crate::pane::term_key(id)).unwrap();
                    let columns = (x - left - crate::look::TERM_PAD) / run.state.cell().w;
                    return columns.round() as usize;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("no {what}");
        };
        assert_eq!(until(&mut run, ids[0], "shown"), 5);
        assert_eq!(run.ime_purpose(), rune::ImePurpose::Terminal);
        run.ime(rune::Ime::Preedit("ni".into(), Some((2, 2)), Vec::new()));
        run.frame(0.016);
        assert_eq!(run.state.panes[&ids[0]].composing, "ni");
        run.ime(rune::Ime::Commit("你".into()));
        // The row has two blanks for a wide character, which is drawn on its own.
        assert_eq!(until(&mut run, ids[0], "shown  hidden"), 13);
        assert!(run.state.panes[&ids[0]].composing.is_empty());

        run.update(|s, tx| s.show_tab(1, tx));
        assert_eq!(until(&mut run, ids[1], "shown"), 5);
        // Off for a list with the keyboard, which takes letters itself.
        run.state.term_focus(ids[1], false);
        run.update(|_, _| ());
        run.frame(0.016);
        assert_eq!(run.window_ime_area(), None);
    }

    /// The list as it shows: names, folders with `/`, indented by depth, and `*` for the gap.
    fn listed(s: &Window) -> Vec<String> {
        use tty_core::TreeRow;
        let rows = s.shown_rows().into_iter().filter_map(|row| {
            let mark = if s.is_gap(&row) { "*" } else { "" };
            let (depth, name) = match row {
                Row::Shells { .. } => (0, "Local".to_owned()),
                Row::Tree(TreeRow::Folder { name, depth, .. }) => (depth, format!("{name}/")),
                Row::Tree(TreeRow::Host { id, depth }) => {
                    (depth, s.library.host(id)?.title().to_owned())
                }
                _ => return None,
            };
            Some(format!("{}{mark}{name}", " ".repeat(depth)))
        });
        rows.collect()
    }

    fn settle(run: &mut Runtime<Window>) {
        (0..30).for_each(|_| _ = run.frame(0.016));
    }

    fn host_line(run: &Runtime<Window>, name: &str) -> String {
        crate::sidebar::host_key(run.state.library.by_title(name).unwrap().id)
    }

    #[test]
    fn the_lines_make_room_for_a_folder_that_goes_to_the_end() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = window(&threads, |s| {
            hosts(s);
            for name in ["10.0.0.2", "pve"] {
                let address = name.into();
                s.library.put(Host {
                    address,
                    ..Host::default()
                });
            }
            s.library.toggle_folder("Work");
        });
        let before = run.state.library.clone();
        let first = [
            "Local",
            "Home/",
            " media-pc",
            " nas",
            " pi",
            "Work/",
            "10.0.0.2",
            "pve",
        ];
        assert_eq!(listed(&run.state), first);

        // Between the two hosts, and from there to below them.
        let from = part(&run, "folder-Work", 0.1, 0.5);
        let to = part(&run, &host_line(&run, "pve"), 0.5, 0.3);
        hold(&mut run, from, to);
        settle(&mut run);
        let between = [
            "Local",
            "Home/",
            " media-pc",
            " nas",
            " pi",
            "10.0.0.2",
            "*Work/",
            "pve",
        ];
        assert_eq!(listed(&run.state), between);
        let gap = run.presented("folder-Work").unwrap().0;
        let off = to.1 - (gap[1] + gap[3] / 2.0);
        assert!(off.abs() < 30.0, "the gap is where the pointer is: {off}");
        assert_eq!(
            run.state.library, before,
            "nothing moves until it is let go"
        );

        // Out of the list everything is back.
        run.pointer_move(700.0, 400.0);
        settle(&mut run);
        assert_eq!(listed(&run.state)[5], "*Work/");
        let below = part(&run, &host_line(&run, "pve"), 0.5, 2.0);
        run.pointer_move(below.0, below.1);
        settle(&mut run);
        assert_eq!(listed(&run.state)[7], "*Work/");
        // A little further down it is still the end of the list.
        run.pointer_move(below.0, 752.0);
        settle(&mut run);
        assert_eq!(listed(&run.state)[7], "*Work/");
        run.pointer_up(below.0, 752.0);
        settle(&mut run);
        assert!(run.state.sidebar.moving.is_none());
        let last = [
            "Local",
            "Home/",
            " media-pc",
            " nas",
            " pi",
            "10.0.0.2",
            "pve",
            "Work/",
        ];
        assert_eq!(listed(&run.state), last);

        run.update(|_, tx| tx.focus(crate::sidebar::LIST, false));
        list_key(&mut run, Key::Command('z'), CTRL);
        assert_eq!(listed(&run.state), first);
    }

    #[test]
    fn the_middle_of_a_folder_takes_in_and_opens() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let mut run = window(&threads, |s| {
            hosts(s);
            s.library.toggle_folder("Work");
        });
        let from = part(&run, &host_line(&run, "nas"), 0.5, 0.5);
        let work = part(&run, "folder-Work", 0.1, 0.5);
        hold(&mut run, from, work);
        assert!(run.state.is_held_over("Work"));
        std::thread::sleep(std::time::Duration::from_millis(700));
        settle(&mut run);
        assert!(!run.state.library.is_closed("Work"), "it opened");
        // Given up, it is closed again.
        run.pointer_move(700.0, 400.0);
        run.pointer_up(700.0, 400.0);
        settle(&mut run);
        assert!(run.state.sidebar.moving.is_none());
        assert!(run.state.library.is_closed("Work"));
        assert_eq!(run.state.library.by_title("nas").unwrap().folder, "Home");

        hold(&mut run, from, work);
        run.pointer_up(work.0, work.1);
        settle(&mut run);
        assert_eq!(run.state.library.by_title("nas").unwrap().folder, "Work");
        assert!(run.state.library.is_closed("Work"));
        assert!(!run.state.library.has_order("Work"));
    }

    /// Wherever the pointer rests, the lines that step aside must not change what it is over.
    #[test]
    fn a_gap_stays_while_the_pointer_rests() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        for taken in [
            "shells",
            "folder-Work",
            "folder-Work/Web",
            "nas",
            "pi",
            "web-01",
            "loose",
        ] {
            let mut run = window(&threads, |s| {
                _ = three_containers(s);
                s.settings.sidebar_files = false;
                s.settings.shells_closed = true;
                s.library.put(Host {
                    address: "loose".into(),
                    ..Host::default()
                });
                let pinned = ["db-replica", "pi"].map(|n| s.library.by_title(n).unwrap().id);
                s.library.pin(&pinned, true);
            });
            let key = match taken.starts_with("folder") || taken == "shells" {
                true => taken.to_owned(),
                false => host_line(&run, taken),
            };
            let from = part(&run, &key, 0.1, 0.5);
            hold(&mut run, from, (from.0, from.1 + 1.0));
            let top = run.presented("host-lines").unwrap().0[1];
            let sweep: Vec<f32> = (0..230).map(|n| top + 1.0 + n as f32 * 2.7).collect();
            // Further down the list scrolls.
            let sweep: Vec<f32> = sweep.into_iter().filter(|y| *y < 650.0).collect();
            let back = sweep.iter().rev();
            let mut seen = std::collections::BTreeSet::new();
            for y in sweep.iter().chain(back) {
                run.pointer_move(60.0, *y);
                run.frame(0.016);
                // A line may be a little higher with the room above it, so once more is fine.
                run.pointer_move(60.1, *y);
                run.frame(0.016);
                let once = listed(&run.state);
                run.pointer_move(60.0, *y);
                run.frame(0.016);
                assert_eq!(once, listed(&run.state), "{taken} at {y}");
                let gaps = once.iter().filter(|line| line.contains('*')).count();
                assert_eq!(gaps, 1, "{taken} at {y}: {once:?}");
                seen.insert(once);
            }
            assert!(seen.len() > 3, "{taken} has {} places", seen.len());
            let shown = listed(&run.state);
            run.pointer_up(60.0, sweep[0]);
            settle(&mut run);
            let plain: Vec<String> = shown.iter().map(|line| line.replace('*', "")).collect();
            let now = listed(&run.state);
            let place = |l: &[String], s: &str| l.iter().position(|x| x == s);
            let gap = shown.iter().position(|line| line.contains('*')).unwrap();
            assert_eq!(place(&now, &plain[gap]), Some(gap), "{shown:?} {now:?}");
        }
    }
}
