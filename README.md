<p align="center"><img src="assets/glow.png" width="120" alt="glow icon"></p>

# glow

A small Rust program that sets the colours of the LEDs on an **MSI motherboard** —
motherboard ARGB and 12 V RGB headers — with a clean GUI and a scriptable CLI.

It is a stand-in for SignalRGB / MSI Mystic Light: no service, no kernel driver,
no background process, and the whole thing is ~300 KB (the GUI adds egui, ~9 MB).

* `glow.exe` — command line: `glow set #ff8800`, `glow off`, `glow rainbow`, …
* `glow-ui.exe` — the window: colour, presets, effects, brightness, devices

Tested against an **MSI PRO X670-P WIFI (MS-7D67)**, whose LED controller is a
USB HID device reporting itself as `MYSTIC LIGHT` (`1462:7d67`).

## What it controls

| Header | Kind | Status |
| --- | --- | --- |
| JARGB1, JARGB2 | 5 V addressable, up to 119 LEDs each | works, per-LED |
| JRGB1, JRGB2 | 12 V non-addressable, one colour each | works |
| RGB memory / GPU / cooler | SMBus / I²C | only when OpenRGB can see them (see below) |
| Keyboard, mouse, gamepad | separate HID devices | deliberately untouched |

## Quick start

```powershell
glow-ui.exe                                   # the window
glow.exe set warm                             # CLI, both ARGB and 12 V headers
glow.exe set "#ff8800" --leds 60 --brightness 40
glow.exe set cyan --header 1                  # only JARGB1
glow.exe rainbow
glow.exe off
glow.exe list                                 # controller, saved colour, devices
```

Colour names: `red`, `orange`, `yellow`, `green`, `cyan`, `blue`, `purple`,
`pink`, `white`, `warm`. Hex (`#ff8800`, `#f80`) and `rgb(255,136,0)` work too.

### Keep it after a reboot

```powershell
glow.exe save warm --takeover     # remember the colour
glow.exe install                  # re-apply it at logon (HKCU Run entry)
glow.exe uninstall
```

The GUI's **Save** button writes the same file (`%APPDATA%\glow\settings.txt`),
and `glow-ui.exe --apply` applies it headlessly — that is what the logon entry
runs.

## SignalRGB conflict

SignalRGB renders the LEDs many times per second, so while it is running it
overwrites anything glow sets. Use `--takeover` (stops `SignalRgb.exe`), or close
it properly. Note it is registered in
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run` and has an autostart service,
so it comes back at logon and takes the LEDs over again:

```powershell
reg delete "HKCU\Software\Microsoft\Windows\CurrentVersion\Run" /v SignalRgb /f
sc.exe config SignalRgb.Service start= disabled     # needs admin
```

## Memory and GPU

Neither is reachable directly from user space: RGB memory and graphics cards sit
on the SMBus, which needs a signed kernel driver. glow therefore talks to
[OpenRGB](https://openrgb.org) as an optional backend, over its TCP SDK on
port 6742. `glow-ui` starts `openrgb.exe --server` itself if it finds it next to
the executable (`openrgb\`), in `%ProgramFiles%\OpenRGB`, or via `GLOW_OPENRGB`.

For SMBus devices to appear at all you need:

1. the **PawnIO** driver installed (https://pawnio.eu), and
2. OpenRGB running **as administrator**.

Without those, OpenRGB reports only HID devices, and glow shows a hint instead of
a device list.

Known limitations as of this build:

* **GPU**: OpenRGB 1.1 has no device entry for Navi 48, so an ASUS RX 9070 XT's
  RGB is not controllable — there is an
  [open feature request](https://gitlab.com/CalcProgrammer1/OpenRGB/-/work_items/4836).
  Armoury Crate remains the only way to set it.
* **Memory**: many DDR5 kits work through OpenRGB once PawnIO is installed; the
  sticks in this machine were not identifiable, so support was not verified.

glow only drives devices OpenRGB classifies as memory, GPU or cooler. That is
deliberate: some keyboards (HID LampArray) present themselves as "light strip",
so filtering on the peripheral type is the only reliable way to leave keyboards
alone.

## How it works

The controller takes HID **feature reports**. glow discovers each report's exact
length at runtime by binary-searching the smallest buffer Windows accepts
(`0x52` → 185 bytes, `0x53` → 725 bytes), so nothing is hard-coded.

Two reports matter:

| Report | Length | Purpose |
| --- | --- | --- |
| `0x52` | 185 B | zone table: which headers exist and how many LEDs each has; also switches the firmware into per-LED mode |
| `0x53` | 725 B | one combined colour frame |

The colour frame is parsed **positionally**:

```
53 25 06 00 00            header
R G B  R G B              JRGB1, JRGB2 (the 12 V headers)
<3 bytes per LED>         JARGB1
<3 bytes per LED>         JARGB2
```

The important detail, and the one that cost the most time: the 12 V header
colours only exist *inside* this combined frame. Sending a separate 12 V-only
frame leaves the addressable headers at zero and blanks the whole case — which is
also why glow always sends one frame containing everything.

Because the frame is fixed at 725 bytes, the layout fits while
`5 + 6 + 6*leds ≤ 725`, i.e. up to **119 LEDs per header**. Above that glow falls
back to per-header frames (`53 25 04 <header> 00 …`), which keep the addressable
headers working but cannot touch the 12 V ones.

The config report is a fixed table of 18 ten-byte zone records, with an extra
LED-count byte on the three addressable entries, followed by a save flag.

Protocol details were verified against SignalRGB's own driver plugin for this
board (`MSI_185Byte_Controller.js`) and against the hardware.

## Build

```powershell
cargo build --release     # glow.exe + glow-ui.exe
cargo test                # 14 tests: protocol, framing, colour parsing, SDK parser
```

The icon is drawn by `tools/make_icon.py` (needs Pillow) and the generated files
are committed, so a normal build does not need Python. `build.rs` embeds
`assets/glow.ico` into both executables and the GUI passes the RGBA version to
the window. Regenerate with:

```powershell
python tools/make_icon.py
```

Source layout:

```
src/hid.rs       HID discovery, feature reports, report-length probing
src/protocol.rs  0x52 / 0x53 packet builders (unit tested)
src/board.rs     high-level board control: one combined frame per update
src/openrgb.rs   OpenRGB SDK client + controller-description parser (unit tested)
src/procs.rs     detects SignalRGB so glow can warn or stop it
src/main.rs      CLI
src/bin/glow-ui.rs  egui front end
```
