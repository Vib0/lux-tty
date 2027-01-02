//! Icons from Lucide (ISC, see `assets/Lucide-LICENSE.txt`), drawn a little lighter.

use rune::Icon;

const fn icon(name: &'static str, body: &'static str) -> Icon {
    Icon {
        name,
        view: 24.0,
        body,
    }
}

/// The mark of GitHub, from Simple Icons (CC0, see `assets/SimpleIcons-LICENSE.txt`).
pub static GITHUB: Icon = icon(
    "github",
    r#"<path fill="currentColor" d="M12 .297c-6.63 0-12 5.373-12 12 0 5.303 3.438 9.8 8.205 11.385.6.113.82-.258.82-.577 0-.285-.01-1.04-.015-2.04-3.338.724-4.042-1.61-4.042-1.61C4.422 18.07 3.633 17.7 3.633 17.7c-1.087-.744.084-.729.084-.729 1.205.084 1.838 1.236 1.838 1.236 1.07 1.835 2.809 1.305 3.495.998.108-.776.417-1.305.76-1.605-2.665-.3-5.466-1.332-5.466-5.93 0-1.31.465-2.38 1.235-3.22-.135-.303-.54-1.523.105-3.176 0 0 1.005-.322 3.3 1.23.96-.267 1.98-.399 3-.405 1.02.006 2.04.138 3 .405 2.28-1.552 3.285-1.23 3.285-1.23.645 1.653.24 2.873.12 3.176.765.84 1.23 1.91 1.23 3.22 0 4.61-2.805 5.625-5.475 5.92.42.36.81 1.096.81 2.22 0 1.606-.015 2.896-.015 3.286 0 .315.21.69.825.57C20.565 22.092 24 17.592 24 12.297c0-6.627-5.373-12-12-12" />"#,
);
pub static PANEL_LEFT: Icon = icon(
    "panel-left",
    r#"<rect stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" width="18" height="18" x="3" y="3" rx="2" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M9 3v18" />"#,
);
pub static SEARCH: Icon = icon(
    "search",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="m21 21-4.34-4.34" /><circle stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" cx="11" cy="11" r="8" />"#,
);
pub static REPLACE: Icon = icon(
    "replace",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M14 4a1 1 0 0 1 1-1" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M15 10a1 1 0 0 1-1-1" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M21 4a1 1 0 0 0-1-1" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M21 9a1 1 0 0 1-1 1" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="m3 7 3 3 3-3" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M6 10V5a2 2 0 0 1 2-2h2" /><rect stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" x="3" y="14" width="7" height="7" rx="1" />"#,
);
pub static HISTORY: Icon = icon(
    "history",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M3 3v5h5" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M12 7v5l4 2" />"#,
);
pub static CASE: Icon = icon(
    "case-sensitive",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="m2 16 4.039-9.69a.5.5 0 0 1 .923 0L11 16" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M22 9v7" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M3.304 13h6.392" /><circle stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" cx="18.5" cy="12.5" r="3.5" />"#,
);
pub static ADD: Icon = icon(
    "plus",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M5 12h14" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M12 5v14" />"#,
);
pub static CLOSE: Icon = icon(
    "x",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M18 6 6 18" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="m6 6 12 12" />"#,
);
pub static CHEVRON_RIGHT: Icon = icon(
    "chevron-right",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="m9 18 6-6-6-6" />"#,
);
pub static FOLDER: Icon = icon(
    "folder",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z" />"#,
);
pub static FOLDER_OPEN: Icon = icon(
    "folder-open",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="m6 14 1.5-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.54 6a2 2 0 0 1-1.95 1.5H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H18a2 2 0 0 1 2 2v2" />"#,
);
pub static TERMINAL: Icon = icon(
    "terminal",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M12 19h8" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="m4 17 6-6-6-6" />"#,
);
pub static MONITOR: Icon = icon(
    "monitor",
    r#"<rect stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" width="20" height="14" x="2" y="3" rx="2" /><line stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" x1="8" x2="16" y1="21" y2="21" /><line stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" x1="12" x2="12" y1="17" y2="21" />"#,
);
pub static SERVER: Icon = icon(
    "server",
    r#"<rect stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" width="20" height="8" x="2" y="2" rx="2" ry="2" /><rect stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" width="20" height="8" x="2" y="14" rx="2" ry="2" /><line stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" x1="6" x2="6.01" y1="6" y2="6" /><line stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" x1="6" x2="6.01" y1="18" y2="18" />"#,
);
pub static FILES: Icon = icon(
    "files",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M15 2h-4a2 2 0 0 0-2 2v11a2 2 0 0 0 2 2h8a2 2 0 0 0 2-2V8" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M16.706 2.706A2.4 2.4 0 0 0 15 2v5a1 1 0 0 0 1 1h5a2.4 2.4 0 0 0-.706-1.706z" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M5 7a2 2 0 0 0-2 2v11a2 2 0 0 0 2 2h8a2 2 0 0 0 1.732-1" />"#,
);
pub static SPLIT_RIGHT: Icon = icon(
    "columns-2",
    r#"<rect stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" width="18" height="18" x="3" y="3" rx="2" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M12 3v18" />"#,
);
pub static SPLIT_DOWN: Icon = icon(
    "rows-2",
    r#"<rect stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" width="18" height="18" x="3" y="3" rx="2" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M3 12h18" />"#,
);
pub static ARROW_UP: Icon = icon(
    "arrow-up",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="m5 12 7-7 7 7" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M12 19V5" />"#,
);
pub static REFRESH_CW: Icon = icon(
    "refresh-cw",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M21 3v5h-5" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M8 16H3v5" />"#,
);
pub static UPLOAD: Icon = icon(
    "upload",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M12 3v12" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="m17 8-5-5-5 5" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" />"#,
);
pub static DOWNLOAD: Icon = icon(
    "download",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M12 15V3" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="m7 10 5 5 5-5" />"#,
);
pub static FILE: Icon = icon(
    "file",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2z" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M14 2v5a1 1 0 0 0 1 1h5" />"#,
);
pub static HOME: Icon = icon(
    "house",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M15 21v-8a1 1 0 0 0-1-1h-4a1 1 0 0 0-1 1v8" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M3 10a2 2 0 0 1 .709-1.528l7-6a2 2 0 0 1 2.582 0l7 6A2 2 0 0 1 21 10v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />"#,
);
pub static FOLDER_PLUS: Icon = icon(
    "folder-plus",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M12 10v6" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M9 13h6" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z" />"#,
);
pub static PIN: Icon = icon(
    "pin",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M12 17v5" /> <path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z" />"#,
);
pub static PENCIL: Icon = icon(
    "pencil",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="m15 5 4 4" />"#,
);
pub static TRASH: Icon = icon(
    "trash-2",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M10 11v6" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M14 11v6" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M3 6h18" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2" />"#,
);
pub static COPY: Icon = icon(
    "copy",
    r#"<rect stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" width="14" height="14" x="8" y="8" rx="2" ry="2" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2" />"#,
);
pub static CLIPBOARD_CHECK: Icon = icon(
    "clipboard-check",
    r#"<rect stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" width="8" height="4" x="8" y="2" rx="1" ry="1" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="m9 14 2 2 4-4" />"#,
);
pub static CLIPBOARD_X: Icon = icon(
    "clipboard-x",
    r#"<rect stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" width="8" height="4" x="8" y="2" rx="1" ry="1" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="m14.5 11.5-5 5" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="m9.5 11.5 5 5" />"#,
);
pub static SCALING: Icon = icon(
    "scaling",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M14 15H9v-5" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M16 3h5v5" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M21 3 9 15" />"#,
);
pub static EXPAND: Icon = icon(
    "expand",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="m15 15 6 6" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="m15 9 6-6" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M21 16v5h-5" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M21 8V3h-5" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M3 16v5h5" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="m3 21 6-6" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M3 8V3h5" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M9 9 3 3" />"#,
);
pub static CLIPBOARD_PASTE: Icon = icon(
    "clipboard-paste",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M12 14h8" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M16 4h2a2 2 0 0 1 2 2v2.37" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="m17 17 3-3-3-3" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M8 4H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-.37" /><rect stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" x="8" y="2" width="8" height="4" rx="1" />"#,
);
pub static LOCATE: Icon = icon(
    "locate",
    r#"<line stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" x1="2" x2="5" y1="12" y2="12" /><line stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" x1="19" x2="22" y1="12" y2="12" /><line stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" x1="12" x2="12" y1="2" y2="5" /><line stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" x1="12" x2="12" y1="19" y2="22" /><circle stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" cx="12" cy="12" r="7" />"#,
);
pub static IMPORT: Icon = icon(
    "import",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M12 3v12" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="m8 11 4 4 4-4" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M8 5H4a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V7a2 2 0 0 0-2-2h-4" />"#,
);
pub static TEXT_SELECT: Icon = icon(
    "text-select",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M14 21h1" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M14 3h1" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M19 3a2 2 0 0 1 2 2" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M21 14v1" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M21 19a2 2 0 0 1-2 2" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M21 9v1" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M3 14v1" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M3 9v1" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M5 21a2 2 0 0 1-2-2" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M5 3a2 2 0 0 0-2 2" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M7 12h10" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M7 16h6" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M7 8h8" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M9 21h1" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M9 3h1" />"#,
);
pub static CIRCLE_ALERT: Icon = icon(
    "circle-alert",
    r#"<circle stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" cx="12" cy="12" r="10" /><line stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" x1="12" x2="12" y1="8" y2="12" /><line stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" x1="12" x2="12.01" y1="16" y2="16" />"#,
);
pub static PLAY: Icon = icon(
    "play",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M5 5a2 2 0 0 1 3.008-1.728l11.997 6.998a2 2 0 0 1 .003 3.458l-12 7A2 2 0 0 1 5 19z" />"#,
);
pub static BOX: Icon = icon(
    "box",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16Z" /> <path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="m3.3 7 8.7 5 8.7-5" /> <path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M12 22V12" />"#,
);
pub static REFRESH: Icon = icon(
    "refresh-cw",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8" /> <path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M21 3v5h-5" /> <path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16" /> <path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M8 16H3v5" />"#,
);
pub static LOCK: Icon = icon(
    "lock",
    r#"<rect stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" width="18" height="11" x="3" y="11" rx="2" ry="2" /> <path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M7 11V7a5 5 0 0 1 10 0v4" />"#,
);
pub static LOCK_OPEN: Icon = icon(
    "lock-open",
    r#"<rect stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" width="18" height="11" x="3" y="11" rx="2" ry="2" /> <path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M7 11V7a5 5 0 0 1 9.9-1" />"#,
);
pub static KEY: Icon = icon(
    "key-round",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M2.586 17.414A2 2 0 0 0 2 18.828V21a1 1 0 0 0 1 1h3a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h1a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h.172a2 2 0 0 0 1.414-.586l.814-.814a6.5 6.5 0 1 0-4-4z" /> <circle stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" cx="16.5" cy="7.5" r=".5" fill="currentColor" />"#,
);
pub static SETTINGS: Icon = icon(
    "settings",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M9.671 4.136a2.34 2.34 0 0 1 4.659 0 2.34 2.34 0 0 0 3.319 1.915 2.34 2.34 0 0 1 2.33 4.033 2.34 2.34 0 0 0 0 3.831 2.34 2.34 0 0 1-2.33 4.033 2.34 2.34 0 0 0-3.319 1.915 2.34 2.34 0 0 1-4.659 0 2.34 2.34 0 0 0-3.32-1.915 2.34 2.34 0 0 1-2.33-4.033 2.34 2.34 0 0 0 0-3.831A2.34 2.34 0 0 1 6.35 6.051a2.34 2.34 0 0 0 3.319-1.915" /> <circle stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" cx="12" cy="12" r="3" />"#,
);
pub static SHIELD: Icon = icon(
    "shield",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z" />"#,
);
pub static SHIELD_CHECK: Icon = icon(
    "shield-check",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z" /> <path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="m9 12 2 2 4-4" />"#,
);
pub static SAVE: Icon = icon(
    "save",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M15.2 3a2 2 0 0 1 1.4.6l3.8 3.8a2 2 0 0 1 .6 1.4V19a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z" /> <path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M17 21v-7a1 1 0 0 0-1-1H8a1 1 0 0 0-1 1v7" /> <path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M7 3v4a1 1 0 0 0 1 1h7" />"#,
);
pub static HARD_DRIVE: Icon = icon(
    "hard-drive",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M10 16h.01" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M2.212 11.577a2 2 0 0 0-.212.896V18a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-5.527a2 2 0 0 0-.212-.896L18.55 5.11A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M21.946 12.013H2.054" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M6 16h.01" />"#,
);
pub static KEYBOARD: Icon = icon(
    "keyboard",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M10 8h.01" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M12 12h.01" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M14 8h.01" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M16 12h.01" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M18 8h.01" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M6 8h.01" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M7 16h10" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M8 12h.01" /><rect stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" width="20" height="16" x="2" y="4" rx="2" />"#,
);
pub static CAPTURE: Icon = icon(
    "picture-in-picture",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M21 9V6a2 2 0 0 0-2-2H4a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2h4" /><rect stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" width="10" height="7" x="12" y="13" rx="2" />"#,
);
pub static GRID: Icon = icon(
    "layout-grid",
    r#"<rect stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" width="7" height="7" x="3" y="3" rx="1" /><rect stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" width="7" height="7" x="14" y="3" rx="1" /><rect stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" width="7" height="7" x="14" y="14" rx="1" /><rect stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" width="7" height="7" x="3" y="14" rx="1" />"#,
);
pub static WINDOW: Icon = icon(
    "app-window",
    r#"<rect stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" x="2" y="4" width="20" height="16" rx="2" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M10 4v4" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M2 8h20" /><path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M6 4v4" />"#,
);
pub static SORT: Icon = icon(
    "sort",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="m3 16 4 4 4-4M7 20V4M20 8h-5M15 10V6.5a2.5 2.5 0 0 1 5 0V10M15 14h5l-5 6h5" />"#,
);
/// The marks of hosts, apart in shape and not only in colour. These are the app's own.
pub static TAG: Icon = icon(
    "tag",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M12.586 2.586A2 2 0 0 0 11.172 2H4a2 2 0 0 0-2 2v7.172a2 2 0 0 0 .586 1.414l8.704 8.704a2.426 2.426 0 0 0 3.42 0l6.58-6.58a2.426 2.426 0 0 0 0-3.42z" /><path fill="currentColor" d="M7.5 6.25a1.25 1.25 0 1 0 0 2.5a1.25 1.25 0 1 0 0-2.5Z" />"#,
);
pub static MARK_PROD: Icon = icon(
    "mark-prod",
    r#"<path fill="currentColor" d="M12 2 22 12 12 22 2 12Z" />"#,
);
pub static MARK_OTHER: Icon = icon(
    "mark-other",
    r#"<path stroke="currentColor" stroke-width="3.5" stroke-linejoin="round" d="M12 4 20 12 12 20 4 12Z" />"#,
);
/// Outside of a rounded corner, from the top left clockwise.
pub static CORNERS: [Icon; 4] = [
    icon(
        "corner-top-left",
        r#"<path fill="currentColor" d="M0 0H24A24 24 0 0 0 0 24Z" />"#,
    ),
    icon(
        "corner-top-right",
        r#"<path fill="currentColor" d="M24 0V24A24 24 0 0 0 0 0Z" />"#,
    ),
    icon(
        "corner-bottom-right",
        r#"<path fill="currentColor" d="M24 24H0A24 24 0 0 0 24 0Z" />"#,
    ),
    icon(
        "corner-bottom-left",
        r#"<path fill="currentColor" d="M0 24V0A24 24 0 0 0 24 24Z" />"#,
    ),
];
pub static PORTS: Icon = icon(
    "arrow-right-left",
    r#"<path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="m16 3 4 4-4 4" /> <path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M20 7H4" /> <path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="m8 21-4-4 4-4" /> <path stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" d="M4 17h16" />"#,
);
