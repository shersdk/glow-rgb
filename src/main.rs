//! `glow` — set MSI motherboard LED colours from the command line.

use std::process::ExitCode;

use glow::protocol;
use glow::{Board, signalrgb_running};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut opts = Options::default();
    let mut cmd = None;

    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--header" | "-h" => {
                i += 1;
                match args.get(i).and_then(|v| v.parse::<u8>().ok()) {
                    Some(n) if (1..=2).contains(&n) => opts.header = Some(n),
                    _ => return fail("--header needs 1 or 2"),
                }
            }
            "--leds" | "-l" => {
                i += 1;
                match args.get(i).and_then(|v| v.parse::<u16>().ok()) {
                    Some(n) if (1..=protocol::MAX_LEDS_PER_HEADER).contains(&n) => opts.leds = n,
                    _ => {
                        return fail(&format!(
                            "--leds needs 1..{}",
                            protocol::MAX_LEDS_PER_HEADER
                        ));
                    }
                }
            }
            "--brightness" | "-b" => {
                i += 1;
                match args.get(i).and_then(|v| v.parse::<u8>().ok()) {
                    Some(n) if n <= 100 => opts.brightness = n,
                    _ => return fail("--brightness needs 0..100"),
                }
            }
            "--takeover" => opts.takeover = true,
            _ if cmd.is_none() => cmd = Some(a.to_string()),
            other => match parse_color(other) {
                Some(c) => opts.color = Some(c),
                None => return fail(&format!("unrecognised argument: {other}")),
            },
        }
        i += 1;
    }

    match cmd.as_deref() {
        Some("list") | None => list(),
        Some("set") => {
            let Some(color) = opts.color else {
                return fail("set needs a colour, e.g. `glow set #ff8800`");
            };
            match apply(Some(color), &opts) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => fail(&e),
            }
        }
        Some("off") => match apply(None, &opts) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => fail(&e),
        },
        Some("rainbow") => match apply_rainbow(&opts) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => fail(&e),
        },
        Some("save") => {
            let Some(color) = opts.color else {
                return fail("save needs a colour, e.g. `glow save #ff8800`");
            };
            match save(Some(color), &opts) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => fail(&e),
            }
        }
        Some("apply") => match apply_saved() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => fail(&e),
        },
        Some("install") => match install() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => fail(&e),
        },
        Some("uninstall") => match uninstall() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => fail(&e),
        },
        Some("probe") => probe(),
        Some("help") | Some("--help") | Some("?") => {
            help();
            ExitCode::SUCCESS
        }
        Some(other) => fail(&format!("unknown command: {other}")),
    }
}

struct Options {
    header: Option<u8>,
    leds: u16,
    brightness: u8,
    takeover: bool,
    color: Option<(u8, u8, u8)>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            header: None,
            leds: protocol::MAX_LEDS_PER_HEADER,
            brightness: 100,
            takeover: false,
            color: None,
        }
    }
}

fn help() {
    println!(
        "glow -- control your MSI motherboard's LED headers

  glow list                     show the controller, its headers, saved colour
  glow set <colour>             paint every header, ARGB and 12 V
  glow off                      turn the LEDs off
  glow rainbow                  sweep a rainbow across each header
  glow save <colour>            set a colour and remember it for logon
  glow apply                    re-apply the remembered colour
  glow install                  re-apply it automatically at every logon
  glow uninstall                remove that logon entry
  glow probe                    diagnostics

Colours: a name (red, orange, yellow, green, cyan, blue, purple, pink,
         white, warm) or #rrggbb / rgb(r,g,b).

Options:
  -h, --header <1|2>            only touch one addressable header
  -l, --leds <1-119>            LEDs per header (default 120)
  -b, --brightness <0-100>      dim the colour
      --takeover                stop SignalRGB first so the colour sticks

Notes:
  The 12 V headers (JRGB1/JRGB2) can only be coloured as part of the combined
  frame, which needs 6*leds + 11 <= 725 bytes, so up to 119 LEDs per header.
  Above that glow falls back to per-header frames and the 12 V headers stay put.

Examples:
  glow set #ff8800
  glow set blue --leds 60 --brightness 40
  glow save warm --takeover && glow install"
    );
}

fn list() -> ExitCode {
    let Some(board) = open_board() else {
        return fail("no MSI Mystic Light controller found (expected USB 1462:7d67)");
    };
    println!("controller   MSI Mystic Light  (1462:7d67)");
    for id in [protocol::REPORT_CONFIG, protocol::REPORT_COLOR] {
        match board.report_len(id) {
            Some(n) => println!("report 0x{id:02x}    {n} bytes"),
            None => println!("report 0x{id:02x}    not accepted"),
        }
    }
    println!("headers      JARGB1, JARGB2 (addressable), JRGB1, JRGB2 (12 V)");
    println!(
        "signalrgb    {}",
        if signalrgb_running() {
            "running - it will overwrite anything glow sets"
        } else {
            "not running"
        }
    );
    if let Some(s) = read_settings() {
        println!(
            "saved        #{:02x}{:02x}{:02x}  {} LEDs  {}%",
            s.rgb.0, s.rgb.1, s.rgb.2, s.leds, s.brightness
        );
    }
    println!(
        "autostart    {}",
        if autostart_installed() {
            "installed (remove with `glow uninstall`)"
        } else {
            "not installed (add with `glow install`)"
        }
    );

    // Optional: anything OpenRGB can add on top.
    if let Some(mut client) = glow::openrgb::Client::connect(glow::openrgb::DEFAULT_ADDR).ok() {
        if let Ok(devices) = client.devices() {
            let extra: Vec<_> = devices.iter().filter(|d| d.driveable()).collect();
            if extra.is_empty() {
                println!("openrgb      connected, but no memory/GPU devices");
            } else {
                for d in extra {
                    println!(
                        "openrgb      {} - {} LEDs ({})",
                        d.label(),
                        d.leds,
                        d.kind.label()
                    );
                }
            }
        }
    }
    ExitCode::SUCCESS
}

fn probe() -> ExitCode {
    for d in glow::enumerate() {
        if d.vendor_id == 0x1462 {
            println!("  {:04x}:{:04x}  {}", d.vendor_id, d.product_id, d.path);
        }
    }
    ExitCode::SUCCESS
}

fn apply(color: Option<(u8, u8, u8)>, opts: &Options) -> Result<(), String> {
    let rgb = match color {
        Some(c) => scale(c, opts.brightness),
        None => (0, 0, 0),
    };

    if opts.takeover {
        stop_signalrgb();
    } else if signalrgb_running() {
        eprintln!("note: SignalRGB is running and will overwrite this within a moment.");
        eprintln!("      add --takeover to stop it first, or close it yourself.");
    }

    let board =
        open_board().ok_or("no MSI Mystic Light controller found (expected USB 1462:7d67)")?;
    push_color(&board, rgb, opts.leds, opts.header)?;

    if let Some(n) = push_openrgb(rgb) {
        if n > 0 {
            println!("also set {n} OpenRGB device(s) (memory/GPU)");
        }
    }

    let scope = match opts.header {
        Some(h) => format!("header {h}"),
        None => "all headers".to_string(),
    };
    if color.is_some() {
        println!(
            "set #{:02x}{:02x}{:02x} on {scope} ({} LEDs each)",
            rgb.0, rgb.1, rgb.2, opts.leds
        );
    } else {
        println!("turned off on {scope}");
    }
    Ok(())
}

fn apply_rainbow(opts: &Options) -> Result<(), String> {
    if opts.takeover {
        stop_signalrgb();
    } else if signalrgb_running() {
        eprintln!("note: SignalRGB is running and will overwrite this within a moment.");
    }
    let board =
        open_board().ok_or("no MSI Mystic Light controller found (expected USB 1462:7d67)")?;
    let leds = opts.leds;
    let pixels = protocol::rainbow(leds);
    board.set_frame(leds, &pixels, &pixels, (255, 255, 255))?;
    println!("rainbow across {leds} LEDs on each header");
    Ok(())
}

/// Paint the board.
///
/// With no header selected this sends a single combined frame, which is the only
/// frame that carries the 12 V header colours. With a header selected it sends a
/// per-header frame, which deliberately leaves the 12 V headers alone.
fn push_color(
    board: &Board,
    rgb: (u8, u8, u8),
    leds: u16,
    only_header: Option<u8>,
) -> Result<(), String> {
    let pixels = protocol::solid(leds, rgb);
    match only_header {
        Some(1) => board.set_header(0, leds, &pixels, rgb),
        Some(2) => board.set_header(1, leds, &pixels, rgb),
        Some(_) => Err("--header needs 1 or 2".into()),
        None => board.set_frame(leds, &pixels, &pixels, rgb),
    }
}

fn open_board() -> Option<Board> {
    Board::open()
}

/// Push one flat colour to every device the OpenRGB server knows about (RGB
/// memory, graphics cards, ...). Returns None when no server is running.
fn push_openrgb(rgb: (u8, u8, u8)) -> Option<usize> {
    let mut client = glow::openrgb::Client::connect(glow::openrgb::DEFAULT_ADDR).ok()?;
    let devices = client.devices().ok()?;
    let mut done = 0;
    for dev in &devices {
        // Only memory, GPUs and coolers: never the keyboard.
        if dev.leds == 0 || !dev.driveable() {
            continue;
        }
        let colors = vec![rgb; dev.leds as usize];
        if client.set_colors(dev, &colors).is_ok() {
            done += 1;
        }
    }
    Some(done)
}

// ---- persistence -----------------------------------------------------------

/// The colour glow re-applies at logon.
#[derive(Clone, Copy)]
struct Saved {
    rgb: (u8, u8, u8),
    leds: u16,
    brightness: u8,
}

impl Default for Saved {
    fn default() -> Self {
        Saved {
            rgb: (255, 140, 0),
            leds: protocol::MAX_LEDS_PER_HEADER,
            brightness: 100,
        }
    }
}

fn config_path() -> Option<std::path::PathBuf> {
    std::env::var_os("APPDATA").map(|base| {
        std::path::PathBuf::from(base)
            .join("glow")
            .join("settings.txt")
    })
}

fn write_settings(s: Saved) -> Result<(), String> {
    let path = config_path().ok_or("APPDATA is not set")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    let text = format!(
        "# written by glow\ncolor={:02x}{:02x}{:02x}\nbrightness={}\nleds={}\n",
        s.rgb.0, s.rgb.1, s.rgb.2, s.brightness, s.leds
    );
    std::fs::write(&path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn read_settings() -> Option<Saved> {
    let text = std::fs::read_to_string(config_path()?).ok()?;
    let mut s = Saved::default();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "color" => {
                if let Some(c) = parse_hex(value.trim()) {
                    s.rgb = c;
                }
            }
            "brightness" => {
                if let Ok(n) = value.trim().parse() {
                    s.brightness = n;
                }
            }
            "leds" => {
                if let Ok(n) = value.trim().parse() {
                    s.leds = n;
                }
            }
            _ => {}
        }
    }
    Some(s)
}

fn save(color: Option<(u8, u8, u8)>, opts: &Options) -> Result<(), String> {
    let rgb = color.ok_or("save needs a colour, e.g. `glow save #ff8800`")?;
    write_settings(Saved {
        rgb,
        leds: opts.leds,
        brightness: opts.brightness,
    })?;
    apply(Some(rgb), opts)?;
    if let Some(path) = config_path() {
        println!("saved to {}", path.display());
    }
    Ok(())
}

fn apply_saved() -> Result<(), String> {
    let s = read_settings().ok_or("no saved colour yet - run `glow save <colour>` first")?;
    let opts = Options {
        color: Some(s.rgb),
        leds: s.leds,
        brightness: s.brightness,
        ..Default::default()
    };
    apply(Some(s.rgb), &opts)
}

const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

fn autostart_installed() -> bool {
    std::process::Command::new("reg")
        .args(["query", RUN_KEY, "/v", "Glow"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn install() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot find own path: {e}"))?;
    let cmd = format!("\"{}\" apply", exe.display());
    let out = std::process::Command::new("reg")
        .args([
            "add", RUN_KEY, "/v", "Glow", "/t", "REG_SZ", "/d", &cmd, "/f",
        ])
        .output()
        .map_err(|e| format!("cannot run reg: {e}"))?;
    if !out.status.success() {
        return Err("could not add the logon entry".into());
    }
    println!("glow will re-apply your saved colour at every logon:");
    println!("  {cmd}");
    println!("undo any time with: glow uninstall");
    if signalrgb_autostarts() {
        println!();
        println!("heads up: SignalRGB is also registered to start at logon, so it will");
        println!("grab the LEDs right back. Remove its entry with:");
        println!("  reg delete \"{RUN_KEY}\" /v SignalRgb /f");
    }
    Ok(())
}

fn signalrgb_autostarts() -> bool {
    std::process::Command::new("reg")
        .args(["query", RUN_KEY, "/v", "SignalRgb"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn uninstall() -> Result<(), String> {
    let out = std::process::Command::new("reg")
        .args(["delete", RUN_KEY, "/v", "Glow", "/f"])
        .output()
        .map_err(|e| format!("cannot run reg: {e}"))?;
    if out.status.success() {
        println!("removed the logon entry");
    } else {
        println!("nothing to remove");
    }
    Ok(())
}

fn stop_signalrgb() {
    let mut stopped = false;
    for exe in glow::procs::SIGNALRGB {
        let out = std::process::Command::new("taskkill")
            .args(["/IM", exe, "/F"])
            .output();
        if let Ok(out) = out {
            if out.status.success() {
                println!("stopped {exe}");
                stopped = true;
            }
        }
    }
    if !stopped {
        println!("SignalRGB was not running");
    }
}

fn scale(c: (u8, u8, u8), level: u8) -> (u8, u8, u8) {
    let f = level as u32;
    (
        (c.0 as u32 * f / 100) as u8,
        (c.1 as u32 * f / 100) as u8,
        (c.2 as u32 * f / 100) as u8,
    )
}

fn parse_color(s: &str) -> Option<(u8, u8, u8)> {
    let t = s.trim().to_ascii_lowercase();
    let named = match t.as_str() {
        "red" => Some((255, 0, 0)),
        "orange" => Some((255, 96, 0)),
        "yellow" => Some((255, 220, 0)),
        "green" => Some((0, 255, 0)),
        "cyan" | "teal" => Some((0, 255, 200)),
        "blue" => Some((0, 80, 255)),
        "purple" | "violet" => Some((150, 0, 255)),
        "pink" | "magenta" => Some((255, 0, 160)),
        "white" => Some((255, 255, 255)),
        "warm" | "amber" => Some((255, 160, 70)),
        "off" | "black" => Some((0, 0, 0)),
        _ => None,
    };
    if named.is_some() {
        return named;
    }

    if let Some(inner) = t.strip_prefix("rgb(").and_then(|v| v.strip_suffix(')')) {
        let parts: Vec<u8> = inner
            .split(',')
            .filter_map(|p| p.trim().parse::<u8>().ok())
            .collect();
        if parts.len() == 3 {
            return Some((parts[0], parts[1], parts[2]));
        }
    }

    let hex = t.strip_prefix('#').unwrap_or(&t);
    match hex.len() {
        6 => parse_hex(hex),
        3 => {
            let d: Vec<u8> = hex
                .chars()
                .filter_map(|c| c.to_digit(16).map(|v| (v * 17) as u8))
                .collect();
            (d.len() == 3).then(|| (d[0], d[1], d[2]))
        }
        _ => None,
    }
}

fn parse_hex(s: &str) -> Option<(u8, u8, u8)> {
    if s.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some(((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

fn fail(msg: &str) -> ExitCode {
    eprintln!("glow: {msg}");
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_colours() {
        assert_eq!(parse_color("#ff8800"), Some((255, 136, 0)));
        assert_eq!(parse_color("ff8800"), Some((255, 136, 0)));
        assert_eq!(parse_color("#f80"), Some((255, 136, 0)));
        assert_eq!(parse_color("rgb(1,2,3)"), Some((1, 2, 3)));
    }

    #[test]
    fn parses_named_colours() {
        assert_eq!(parse_color("red"), Some((255, 0, 0)));
        assert_eq!(parse_color("Blue"), Some((0, 80, 255)));
        assert_eq!(parse_color("off"), Some((0, 0, 0)));
        assert_eq!(parse_color("chartreuse"), None);
    }

    #[test]
    fn brightness_scales_channels() {
        assert_eq!(scale((255, 100, 0), 100), (255, 100, 0));
        assert_eq!(scale((255, 100, 0), 50), (127, 50, 0));
        assert_eq!(scale((255, 100, 0), 0), (0, 0, 0));
    }
}
