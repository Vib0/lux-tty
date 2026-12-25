"""Makes background.tiff and DS_Store, which scripts/mac-package.sh puts on the disk image as they are.

pip install ds_store mac_alias pillow, and Chromium in $CHROME. Runs anywhere. Only needed after a change here.
"""

import datetime
import os
import pathlib
import subprocess
import tempfile

from ds_store import DSStore
from mac_alias import Alias
from mac_alias.alias import ALIAS_FIXED_DISK, ALIAS_KIND_FILE, TargetInfo, VolumeInfo
from PIL import Image

HERE = pathlib.Path(__file__).resolve().parent
SIZE = (640, 400)
TITLE_BAR = 28
ICONS = {"Lux.app": (170, 175), "Applications": (480, 175)}

font = (HERE / "../../../crates/app/assets/Inter-Medium.ttf").resolve().as_uri()
page = f"""<style>@font-face{{font-family:Inter;src:url({font})}}body{{margin:0}}svg{{display:block}}</style>
{(HERE / "background.svg").read_text()}"""
with tempfile.TemporaryDirectory() as work:
    html = pathlib.Path(work, "page.html")
    html.write_text(page)
    pictures = []
    for scale in (1, 2):
        shot = pathlib.Path(work, f"{scale}.png")
        subprocess.run(
            [os.environ.get("CHROME", "chromium"), "--headless", "--no-sandbox", "--hide-scrollbars",
             "--allow-file-access-from-files", f"--force-device-scale-factor={scale}",
             "--window-size=%d,%d" % SIZE, f"--screenshot={shot}", html.as_uri()],
            check=True, stderr=subprocess.DEVNULL)
        pictures.append(Image.open(shot).convert("RGB"))
# One picture for each kind of screen. The resolution tells Finder that both are the same size.
small, large = pictures
large.encoderinfo = {"dpi": (144, 144), "compression": "tiff_lzw"}
small.save(HERE / "background.tiff", save_all=True, append_images=[large], dpi=(72, 72), compression="tiff_lzw")

# Finder finds the picture by the names of the disk and the file, as the numbers are others on every disk.
then = datetime.datetime(2026, 1, 1, tzinfo=datetime.timezone.utc)
picture = Alias()
picture.volume = VolumeInfo("Lux", then, b"H+", ALIAS_FIXED_DISK, 0, b"\0\0", posix_path="/Volumes/Lux")
picture.target = TargetInfo(
    ALIAS_KIND_FILE, "background.tiff", 0, 0, then, b"\0\0\0\0", b"\0\0\0\0", folder_name=".background",
    carbon_path="Lux:.background:\0background.tiff", posix_path="/.background/background.tiff")

store = HERE / "DS_Store"
store.unlink(missing_ok=True)
with DSStore.open(str(store), "w+") as d:
    d["."]["vSrn"] = ("long", 1)
    d["."]["bwsp"] = {
        "WindowBounds": "{{200, 200}, {%d, %d}}" % (SIZE[0], SIZE[1] + TITLE_BAR),
        "ContainerShowSidebar": False, "ShowSidebar": False, "ShowToolbar": False, "ShowTabView": False,
        "ShowStatusBar": False, "ShowPathbar": False, "SidebarWidth": 0, "PreviewPaneVisibility": False,
    }
    d["."]["icvp"] = {
        "viewOptionsVersion": 1, "backgroundType": 2, "backgroundImageAlias": picture.to_bytes(),
        "backgroundColorRed": 1.0, "backgroundColorGreen": 1.0, "backgroundColorBlue": 1.0,
        "gridOffsetX": 0.0, "gridOffsetY": 0.0, "gridSpacing": 100.0, "arrangeBy": "none",
        "showIconPreview": False, "showItemInfo": False, "labelOnBottom": True,
        "textSize": 13.0, "iconSize": 128.0, "scrollPositionX": 0.0, "scrollPositionY": 0.0,
    }
    d["."]["icvl"] = ("type", b"icnv")
    for name, place in ICONS.items():
        d[name]["Iloc"] = place
    # For people who let Finder show hidden files: far below the window.
    for name in (".background", ".DS_Store", ".fseventsd", ".Trashes"):
        d[name]["Iloc"] = (170, 900)
