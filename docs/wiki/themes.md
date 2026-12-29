# Themes and look

These are under Settings, Display:

- Mode: system, light or dark.
- Theme: 18 included, with a live preview. Dark and light each have their own. The pencil opens an editor based on the current theme.
- Accent colour: the colour of what is selected or active.
- Tone: neutral (default), green, cool or warm, for the default theme.
- Interface size: 80 to 150 %, on top of the scaling of your system. The text size of terminals is set on its own.
- Transparency: off, light or strong. Uses blur on Windows 11 (while the window is in front) and on a Mac.
- Coloured system icons: the logo of a host's system in its brand colour, on by default. Where it would be hard to see, it is lighter or darker.
- Background image: off by default, see below.

## Some examples

![Four designs of Lux: Nord, Gruvbox Dark, Rosé Pine Dawn and Tokyo Night](../shots/looks.png)

- Top left: Nord, with transparency.
- Top right: Gruvbox Dark, with transparency. Broadcast and the editor are behind it.
- Bottom left: Rosé Pine Dawn, a light theme, with transparency.
- Bottom right: Tokyo Night, with a background image and light blur.

All four themes are included.

## Background image

Choose a PNG or JPEG under Settings, Display. It works with every theme and with Transparency.

- Image area: terminal (default) or window. Split terminals share one image.
- Image opacity: 100 % (default) is the most at which text stays readable, so it depends on the image and the theme.
- Image blur: off (default), light or strong.
- Image fit: fill (default), fit or tile.

Up to 32 MB and 50 megapixels. The image has to be on this computer: network paths such as `\\server\share` are not opened. If the file is gone, Settings says so. An [export](moving.md) does not include it.

## Ghostty themes

Ghostty theme files work unchanged. Press Ctrl+Shift+P and choose "Import a Ghostty theme…", or put the file in the `themes` folder beside your settings.
