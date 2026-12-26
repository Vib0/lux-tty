#!/usr/bin/env python3
"""Turns docs/wiki/*.md into the HTML pages beside them. Needs pandoc."""
import html, json, pathlib, re, subprocess

WIKI = pathlib.Path(__file__).resolve().parent.parent / "docs" / "wiki"

MENU = [
    ("Start", ["index", "install", "first-connection", "import", "migrate-with-ai"]),
    ("Using it", ["hosts", "terminal", "split", "shortcuts", "files", "containers"]),
    ("Desktops", ["remote-desktop", "vnc", "x11"]),
    ("Set up", ["passwords", "themes", "settings", "moving", "linux", "mac"]),
    ("When stuck", ["problems", "limits"]),
]

PAGE = """<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width">
<title>{title}</title>
<link rel="icon" href="../art/icon.svg">
<link rel="stylesheet" href="wiki.css">
<script>if (localStorage.getItem('lit')) document.documentElement.classList.add('lit')</script>
</head>
<body>
<header>
  <a href="../index.html">Lux</a> <a href="index.html">Wiki</a>
  <button id="light" type="button">Light</button>
</header>
<div class="cols">
<nav>
<input id="find" type="search" placeholder="Search the wiki" aria-label="Search the wiki">
<ul id="found" hidden></ul>
<div id="menu">
{menu}
</div>
</nav>
<main>
{body}
</main>
</div>
<script src="search.js"></script>
<script src="wiki.js"></script>
</body>
</html>
"""


def main():
    names = [name for _, group in MENU for name in group]
    missing = {p.stem for p in WIKI.glob("*.md")} ^ set(names)
    if missing:
        raise SystemExit(f"MENU and the files differ: {sorted(missing)}")
    text = {name: (WIKI / f"{name}.md").read_text() for name in names}
    titles = {name: text[name].split("\n", 1)[0].removeprefix("# ") for name in names}
    index = []
    for name in names:
        body = subprocess.run(
            ["pandoc", "-f", "gfm", "-t", "html", "--wrap=none", "--no-highlight"],
            input=text[name], capture_output=True, text=True, check=True,
        ).stdout
        body = re.sub(r'href="([a-z0-9-]+)\.md(#[^"]*)?"', r'href="\1.html\2"', body)
        menu = []
        for heading, group in MENU:
            menu.append(f"<p>{heading}</p><ul>")
            for other in group:
                here = ' aria-current="page"' if other == name else ""
                label = "Overview" if other == "index" else titles[other]
                menu.append(f'<li><a href="{other}.html"{here}>{html.escape(label)}</a></li>')
            menu.append("</ul>")
        title = titles[name] if name == "index" else f"{titles[name]}, Lux wiki"
        page = PAGE.format(title=html.escape(title), menu="\n".join(menu), body=body.strip())
        (WIKI / f"{name}.html").write_text(page)
        # One entry for each heading, so that a search leads to the part of a page.
        for part in re.split(r"(?=<h[1-3] )", body):
            found = re.match(r'<h[1-3] id="([^"]*)">(.*?)</h[1-3]>', part, re.S)
            if not found:
                continue
            plain = lambda s: " ".join(html.unescape(re.sub(r"<[^>]+>", " ", s)).split())
            anchor, head = found.group(1), plain(found.group(2))
            where = titles[name] if head == titles[name] else f"{titles[name]}: {head}"
            index.append([f"{name}.html#{anchor}", where, plain(part[found.end():])])
    data = json.dumps(index, ensure_ascii=False, separators=(",", ":"))
    (WIKI / "search.js").write_text(f"const PAGES = {data}\n")


main()
