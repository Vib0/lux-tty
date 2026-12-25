#!/usr/bin/env python3
"""Keep one folder of Lux's host list in step with an inventory.

    ansible-inventory -i inventory --list | python lux-hosts.py - --folder Ansible
    python lux-hosts.py servers.csv --folder Servers --dry-run

Only hosts in that folder are added, changed or removed. Needs Python 3.11 and nothing else.
MIT licensed, like Lux. How it works: docs/hosts/generate.md
"""

import argparse
import csv
import io
import json
import os
import shutil
import sys
import tomllib
from pathlib import Path

# What a source may say about a host. "folder" is a folder inside the one given with --folder.
FIELDS = ["name", "folder", "protocol", "address", "port", "user", "key_file", "jump", "tag", "start"]
PROTOCOLS = {"ssh": 22, "rdp": 3389, "vnc": 5900}
LONGEST_TAG = 32
# How a path to another computer begins, also in the spelling of Windows' kernel.
ELSEWHERE = tuple(first + second for first in "\\/" for second in "\\/?")
# What the columns are called in a table that Lux exports.
EXPORTED = {"key file": "key_file", "environment": "tag"}


def warn(text):
    print(f"warning: {text}", file=sys.stderr)


def default_file():
    if folder := os.environ.get("TTY_CONFIG_DIR"):
        return Path(folder) / "hosts.toml"
    if os.name == "nt":
        return Path(os.environ["APPDATA"], "Lux", "config", "hosts.toml")
    config = os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config"
    return Path(config, "lux", "hosts.toml")


# Reading a source


def from_csv(text):
    first = text.partition("\n")[0]
    # Excel separates with semicolons in some languages.
    rows = csv.reader(io.StringIO(text), delimiter=";" if first.count(";") > first.count(",") else ",")
    titles = [EXPORTED.get(t.strip().lower(), t.strip().lower()) for t in next(rows, [])]
    if "address" not in titles:
        sys.exit(f"The first line has to name the columns, such as {','.join(FIELDS)}")
    if unknown := [t for t in titles if t and t not in FIELDS]:
        warn(f"columns left out: {', '.join(unknown)}")
    rows = (dict(zip(titles, row)) for row in rows if any(row))
    return [{f: row.get(f, "").strip() for f in FIELDS} for row in rows]


def from_ansible(text):
    """What `ansible-inventory --list` prints. Only the variables named here are looked at."""
    data = json.loads(text)
    places = {}

    def walk(group, path):
        node = data.get(group, {})
        for name in node.get("hosts", []):
            places.setdefault(name, "/".join(path))
        for child in node.get("children", []):
            walk(child, path if child == "ungrouped" else [*path, child])

    walk("all", [])
    hosts = []
    for name, folder in places.items():
        variables = data.get("_meta", {}).get("hostvars", {}).get(name, {})

        def of(*keys):
            for key in keys:
                value = variables.get(key)
                if isinstance(value, (str, int)) and "{{" not in str(value):
                    return str(value).strip()
                if value is not None:
                    warn(f"{name}: {key} is worked out by Ansible, so it is left out")
            return ""

        connection = of("ansible_connection")
        if connection == "local":
            continue
        host = {
            "name": name,
            "folder": folder,
            "address": of("ansible_host", "ansible_ssh_host") or name,
            "user": of("ansible_user", "ansible_ssh_user"),
        }
        if connection in ("winrm", "psrp"):
            # The port is the one of WinRM, which Lux doesn't speak.
            host["protocol"] = "rdp"
        else:
            host["port"] = of("ansible_port", "ansible_ssh_port")
            host["key_file"] = of("ansible_ssh_private_key_file", "ansible_private_key_file")
        # lux_tag, lux_jump and the like win over the rest.
        host |= {f: value for f in FIELDS if (value := of(f"lux_{f}"))}
        hosts.append(host)
    return hosts


# Checking


def problem(host):
    """Why Lux could not use this host, or should not get it from a file someone else wrote."""
    address, user = host["address"], host.get("user", "")
    if any(not c.isprintable() for value in host.values() for c in str(value)):
        return "it has characters that can't be seen"
    if not address or address.startswith("-") or set(address) & set(" /@"):
        return "its address isn't valid"
    if " " in user or user.startswith("-"):
        return "its user name isn't valid"
    if host["protocol"] not in PROTOCOLS:
        return f"its protocol is none of {', '.join(PROTOCOLS)}"
    if isinstance(host.get("tag"), str) and len(host["tag"]) > LONGEST_TAG:
        return f"its tag has more than {LONGEST_TAG} characters"
    if not 0 <= host.get("port", 0) <= 65535:
        return "its port isn't valid"
    if host.get("key_file", "").lstrip('~" ').startswith(ELSEWHERE):
        return "its key file is on another computer, and opening it could give your password away"
    return None


def clean(path):
    return "/".join(part.strip() for part in str(path).split("/") if part.strip())


# Bringing the two together


# Values of the wrong kind are possible in the list. Lux leaves such a host out, and keeps it in the file.


def title(host):
    return str(host.get("name") or host.get("address", ""))


def place(host):
    return host.get("address"), host.get("port") or PROTOCOLS.get(host.get("protocol", "ssh"))


def number(host):
    return host["id"] if isinstance(host.get("id"), int) else 0


def merge(library, wanted, top):
    """Puts the wanted hosts into the folder `top`, and says what changed."""
    hosts = library.setdefault("host", [])
    # As Lux does for hosts without a number, or with one that is taken.
    seen = set()
    for host in hosts:
        if number(host) <= 0 or host["id"] in seen:
            host["id"] = max(0, *map(number, hosts)) + 1
        seen.add(host["id"])
    highest = max(seen, default=0)

    def inside(host):
        return (clean(host.get("folder", "")) + "/").startswith(top + "/")

    others = [h for h in hosts if not inside(h)]
    old = {title(h): h for h in hosts if inside(h)}
    if len(old) + len(others) < len(hosts):
        sys.exit(f"Two hosts in {top} have the same name. Rename one in Lux first")
    names = {title(h) for h in hosts}
    jumps = {j.strip() for h in others for j in str(h.get("jump", "")).split(",")}
    new, changes = {}, []
    for given in wanted:
        name = given.get("name") or given.get("address", "")
        if name in new:
            sys.exit(f"{name} is in the source twice")
        host = dict(old.get(name, {}))
        # These three always come from the source.
        host |= {
            "name": name,
            "folder": clean(f"{top}/{given.get('folder', '')}"),
            "protocol": (given.get("protocol") or "ssh").lower(),
            "address": given.get("address", ""),
        }
        host.pop("port", None)
        if port := given.get("port"):
            host["port"] = int(port) if port.isdecimal() else -1
        # For the rest, nothing said means nothing changed, and "-" takes it away.
        for field in ["user", "key_file", "jump", "tag", "start"]:
            said = given.get(field, "")
            if said == "-" or field == "tag" and said.lower() == "none":
                host.pop(field, None)
            # Lux ignores the case of a tag, and writes it as the tag is described.
            elif said and not (field == "tag" and said.lower() == str(host.get("tag")).lower()):
                host[field] = said
        if why := problem(host):
            warn(f"{name} is left out: {why}")
            # One that is there already stays as it is.
            if name in old:
                new[name] = old[name]
            continue
        if name in jumps and name not in names:
            warn(f"{name} is left out: hosts of yours would go through it from then on")
            continue
        # Another place. Lux must not sign in there by itself, and the safe has no password for it.
        if name in old and place(host) != place(old[name]):
            host.pop("look_at_start", None)
            host.pop("safe", None)
        if name not in old:
            highest += 1
            host["id"] = highest
            changes.append(f"+ {name}")
        elif host != old[name]:
            changed = [k for k in {**old[name], **host} if old[name].get(k) != host.get(k)]
            changes.append(f"~ {name} ({', '.join(changed)})")
        new[name] = host
    for name in old.keys() - new.keys():
        changes.append(f"- {name}")
        if name in jumps:
            warn(f"{name} goes away, and other hosts still go through it")
    library["host"] = others + list(new.values())
    # Lux adds the folders that hosts are in. This lets go of the ones nothing is in any more.
    library["folders"] = [f for f in library.get("folders", []) if not inside({"folder": f})]
    return sorted(changes, key=lambda c: c[2:])


# Writing


def value(v):
    match v:
        case bool():
            return "true" if v else "false"
        case int() | float():
            return str(v)
        case str():
            return json.dumps(v, ensure_ascii=False).replace("\x7f", "\\u007f")
        case list():
            return "[" + ", ".join(value(x) for x in v) + "]"
        case dict():
            return "{ " + ", ".join(f"{k} = {value(x)}" for k, x in v.items()) + " }"
    sys.exit(f"The host list has something this script can't write: {v!r}")


def to_toml(library):
    """Every key that is there is written again, also those only a newer Lux knows."""
    is_tables = lambda v: isinstance(v, list) and v and all(isinstance(x, dict) for x in v)
    lines = [f"{k} = {value(v)}" for k, v in library.items() if not is_tables(v)]
    for key, tables in library.items():
        for table in tables if is_tables(tables) else []:
            lines += ["", f"[[{key}]]", *(f"{k} = {value(v)}" for k, v in table.items())]
    return "\n".join(lines) + "\n"


def write(path, before, text):
    """Whole or not at all, and only if nobody else wrote the file in the meantime."""
    path.parent.mkdir(parents=True, exist_ok=True)
    part = path.with_name(f"{path.name}.{os.getpid()}.part")
    try:
        with open(part, "w", encoding="utf-8", newline="\n") as file:
            file.write(text)
            file.flush()
            os.fsync(file.fileno())
        if (path.read_bytes() if path.exists() else None) != before:
            sys.exit("Lux changed the host list just now. Run this again")
        if before is not None:
            shutil.copyfile(path, path.with_name(f"{path.name}.bak"))
        os.replace(part, path)
    finally:
        part.unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("source", help="a CSV file, what ansible-inventory --list prints, or - for standard input")
    parser.add_argument("--folder", required=True, help="the folder in Lux that belongs to this source")
    parser.add_argument("--file", type=Path, default=default_file(), help="the host list (%(default)s)")
    parser.add_argument("--dry-run", action="store_true", help="say what would change, and write nothing")
    args = parser.parse_args()
    top = clean(args.folder)
    if not top:
        parser.error("--folder needs a name")

    source = sys.stdin.buffer.read() if args.source == "-" else Path(args.source).read_bytes()
    # PowerShell's ">" writes UTF-16.
    source = source.decode("utf-16" if source.startswith((b"\xff\xfe", b"\xfe\xff")) else "utf-8-sig")
    wanted = from_ansible(source) if source.lstrip().startswith("{") else from_csv(source)
    # An inventory that could not be reached must not empty the folder.
    if not wanted:
        sys.exit("There are no hosts in the source, so nothing was changed")

    before = args.file.read_bytes() if args.file.exists() else None
    library = tomllib.loads((before or b"").decode("utf-8-sig"))
    changes = merge(library, wanted, top)
    print("\n".join(changes) or "Nothing to change")
    if changes and not args.dry_run:
        text = to_toml(library)
        try:
            whole = tomllib.loads(text) == library
        except tomllib.TOMLDecodeError:
            whole = False
        if not whole:
            sys.exit("The host list has something this script can't write, so nothing was changed")
        write(args.file, before, text)


if __name__ == "__main__":
    main()
