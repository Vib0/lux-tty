use tty_core::{Theme, bad_theme_name, delete_theme, load_themes, read_theme, save_theme};

#[test]
fn reads_a_ghostty_theme_and_writes_one_back() {
    let text = "# a comment\npalette = 0=#45475a\npalette = 4=#89b4fa\npalette = 99=#ffffff\n\
                background = 1e1e2e\nforeground = #cdd6f4\nselection-background = #f5e0dc\n";
    let theme = Theme::parse("Mine", text).unwrap();
    assert_eq!((theme.background, theme.foreground), (0x1e1e2e, 0xcdd6f4));
    assert_eq!((theme.ansi[0], theme.ansi[4]), (0x45475a, 0x89b4fa));
    // What the file leaves out.
    assert_eq!((theme.cursor, theme.accent), (0xcdd6f4, 0x89b4fa));
    assert_eq!(Theme::parse("Mine", &theme.to_text()), Some(theme));
    assert_eq!(Theme::parse("x", "background = #000000"), None);
    assert_eq!(Theme::parse("x", "[Interface]\nstyle = windows"), None);
}

#[test]
fn the_first_ones_are_the_apps_own() {
    let all = Theme::built_in();
    assert!(all[0].is_dark() && !all[1].is_dark());
    assert_eq!(Theme::default_dark(), all[0]);
    // The same window, with other colours in the terminal.
    let muted = Theme {
        name: all[0].name.clone(),
        ansi: all[0].ansi,
        ..Theme::muted_dark()
    };
    assert_eq!(muted, all[0]);
    let light: Vec<&str> = all
        .iter()
        .filter(|t| !t.is_dark())
        .map(|t| t.name.as_str())
        .collect();
    let known = [
        "Default light",
        "Catppuccin Latte",
        "Tokyo Night Day",
        "Gruvbox Light",
        "Rosé Pine Dawn",
        "Solarized Light",
    ];
    assert_eq!(light, known);
}

#[test]
fn names_are_ones_a_file_can_have() {
    for good in ["My Nord", "Nacht 2.0", "Rosé", "Console"] {
        assert_eq!(bad_theme_name(good), None, "{good}");
    }
    for bad in [
        "", "  ", "a/b", "..\\x", "..", "nul", "COM1.txt", "x.", "nord",
    ] {
        assert!(bad_theme_name(bad).is_some(), "{bad}");
    }
}

#[test]
fn own_themes_are_files() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("themes");
    assert!(load_themes(&folder).is_empty());
    let mine = Theme {
        name: "My theme 1.5".into(),
        ..Theme::default_light()
    };
    save_theme(&folder, &mine).unwrap();
    std::fs::write(folder.join("notes.txt"), "not a theme").unwrap();
    assert_eq!(load_themes(&folder), std::slice::from_ref(&mine));
    assert_eq!(read_theme(&folder.join(&mine.name)), Some(mine.clone()));
    delete_theme(&folder, &mine.name).unwrap();
    assert!(load_themes(&folder).is_empty());
}
