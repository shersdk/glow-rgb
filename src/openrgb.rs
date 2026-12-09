//! Minimal client for the OpenRGB SDK network protocol.
//!
//! OpenRGB is used as the "everything that isn't the motherboard" backend: RGB
//! memory and graphics cards sit on the SMBus, which needs OpenRGB's signed
//! kernel driver (PawnIO), so re-implementing them here is not practical.
//!
//! Protocol notes (OpenRGB SDK v6 server, but we announce version 0 so the
//! server serialises the oldest and simplest controller description):
//!
//! * header: `"ORGB"`, device index u32, packet id u32, payload size u32
//! * every request/response payload begins with a u32 holding the *total*
//!   payload size, including that u32 itself
//! * a colour list is `u16 count` followed by `count` RGBA quads

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const MAGIC: [u8; 4] = *b"ORGB";

const PKT_CONTROLLER_COUNT: u32 = 0;
const PKT_CONTROLLER_DATA: u32 = 1;
const PKT_PROTOCOL_VERSION: u32 = 40;
const PKT_CLIENT_NAME: u32 = 50;
const PKT_UPDATE_LEDS: u32 = 1050;
const PKT_SET_CUSTOM_MODE: u32 = 1100;

/// We announce the oldest protocol so the server sends the simplest layout.
const CLIENT_PROTOCOL_VERSION: u32 = 0;

pub const DEFAULT_ADDR: &str = "127.0.0.1:6742";

/// OpenRGB device types.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Motherboard,
    Dram,
    Gpu,
    Cooler,
    LedStrip,
    Keyboard,
    Mouse,
    Headset,
    Other(u32),
}

impl Kind {
    fn from_raw(v: u32) -> Kind {
        match v {
            1 => Kind::Motherboard,
            2 => Kind::Dram,
            3 => Kind::Gpu,
            4 => Kind::Cooler,
            5 => Kind::LedStrip,
            6 => Kind::Keyboard,
            7 => Kind::Mouse,
            8 => Kind::Headset,
            other => Kind::Other(other),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Motherboard => "Motherboard",
            Kind::Dram => "Memory",
            Kind::Gpu => "Graphics card",
            Kind::Cooler => "Cooler",
            Kind::LedStrip => "Light strip",
            Kind::Keyboard => "Keyboard",
            Kind::Mouse => "Mouse",
            Kind::Headset => "Headset",
            Kind::Other(_) => "Device",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Zone {
    pub name: String,
    pub leds: u32,
}

#[derive(Clone, Debug)]
pub struct Device {
    pub index: u32,
    pub name: String,
    pub description: String,
    pub kind: Kind,
    pub leds: u16,
    pub zones: Vec<Zone>,
    pub colors: Vec<(u8, u8, u8)>,
}

impl Device {
    /// A short human label.
    pub fn label(&self) -> String {
        if self.name.is_empty() {
            self.description.clone()
        } else {
            self.name.clone()
        }
    }

    /// Whether glow should drive this device.
    ///
    /// Deliberately narrow: RGB memory, graphics cards and coolers. OpenRGB
    /// reports some keyboards (HID LampArray) as "light strips", so filtering on
    /// the kind of the peripheral itself is the only reliable way to leave
    /// keyboards, mice and gamepads alone.
    pub fn driveable(&self) -> bool {
        matches!(self.kind, Kind::Dram | Kind::Gpu | Kind::Cooler)
    }
}

pub struct Client {
    stream: TcpStream,
    custom_mode_done: Vec<u32>,
}

impl Client {
    pub fn connect(addr: &str) -> io::Result<Client> {
        let stream = TcpStream::connect_timeout(
            &addr
                .parse()
                .unwrap_or_else(|_| "127.0.0.1:6742".parse().unwrap()),
            Duration::from_millis(700),
        )?;
        stream.set_read_timeout(Some(Duration::from_millis(2500)))?;
        stream.set_write_timeout(Some(Duration::from_millis(2500)))?;
        stream.set_nodelay(true).ok();
        let mut client = Client {
            stream,
            custom_mode_done: Vec::new(),
        };
        client.send_packet(0, PKT_CLIENT_NAME, b"glow")?;
        client.send_packet(
            0,
            PKT_PROTOCOL_VERSION,
            &CLIENT_PROTOCOL_VERSION.to_le_bytes(),
        )?;
        Ok(client)
    }

    fn send_packet(&mut self, dev: u32, packet: u32, payload: &[u8]) -> io::Result<()> {
        let mut buf = Vec::with_capacity(16 + payload.len());
        buf.extend_from_slice(&MAGIC);
        buf.extend_from_slice(&dev.to_le_bytes());
        buf.extend_from_slice(&packet.to_le_bytes());
        buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        buf.extend_from_slice(payload);
        self.stream.write_all(&buf)?;
        self.stream.flush()
    }

    /// Request/response helper: send, then wait for the matching reply.
    fn transact(&mut self, dev: u32, packet: u32, payload: &[u8]) -> io::Result<(u32, Vec<u8>)> {
        self.send_packet(dev, packet, payload)?;
        let deadline = Instant::now() + Duration::from_millis(2500);
        loop {
            let (rdev, rtype, data) = self.read_packet()?;
            if rtype == packet && rdev == dev {
                return Ok((rtype, data));
            }
            if Instant::now() > deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "no matching reply from OpenRGB",
                ));
            }
        }
    }

    fn read_packet(&mut self) -> io::Result<(u32, u32, Vec<u8>)> {
        let mut header = [0u8; 16];
        self.stream.read_exact(&mut header)?;
        if header[0..4] != MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "not an OpenRGB packet",
            ));
        }
        let dev = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
        let packet = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
        let size = u32::from_le_bytes([header[12], header[13], header[14], header[15]]) as usize;
        if size > 8 * 1024 * 1024 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "packet too big"));
        }
        let mut data = vec![0u8; size];
        self.stream.read_exact(&mut data)?;
        Ok((dev, packet, data))
    }

    pub fn controller_count(&mut self) -> io::Result<u32> {
        let (_, data) = self.transact(0, PKT_CONTROLLER_COUNT, &[])?;
        Ok(Reader::new(&data).u32().unwrap_or(0))
    }

    /// A protocol-0 client sends an empty payload here; sending bytes would be
    /// read as the protocol version to serialise the reply with.
    pub fn raw_controller_data(&mut self, index: u32) -> io::Result<Vec<u8>> {
        let (_, data) = self.transact(index, PKT_CONTROLLER_DATA, &[])?;
        Ok(data)
    }

    pub fn devices(&mut self) -> io::Result<Vec<Device>> {
        let count = self.controller_count()?;
        let mut out = Vec::new();
        for index in 0..count {
            let data = self.raw_controller_data(index)?;
            match parse_device(index, &data) {
                Ok(d) => out.push(d),
                Err(e) => eprintln!("glow: could not parse OpenRGB device {index}: {e}"),
            }
        }
        Ok(out)
    }

    /// Set every LED of one device to the same sequence of colours.
    pub fn set_colors(&mut self, dev: &Device, colors: &[(u8, u8, u8)]) -> io::Result<()> {
        if !self.custom_mode_done.contains(&dev.index) {
            let mut payload = Vec::new();
            payload.extend_from_slice(&(4u32).to_le_bytes());
            self.send_packet(dev.index, PKT_SET_CUSTOM_MODE, &payload)?;
            self.custom_mode_done.push(dev.index);
        }

        let count = colors.len().min(dev.leds as usize);
        let body = 2 + count * 4;
        let mut payload = Vec::with_capacity(4 + body);
        payload.extend_from_slice(&((4 + body) as u32).to_le_bytes());
        payload.extend_from_slice(&(count as u16).to_le_bytes());
        for c in &colors[..count] {
            payload.extend_from_slice(&[c.0, c.1, c.2, 0]);
        }
        self.send_packet(dev.index, PKT_UPDATE_LEDS, &payload)
    }
}

// ---- controller description parsing ----------------------------------------

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Reader { buf, pos: 0 }
    }

    fn u16(&mut self) -> Option<u16> {
        let b = self.buf.get(self.pos..self.pos + 2)?;
        self.pos += 2;
        Some(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Option<u32> {
        let b = self.buf.get(self.pos..self.pos + 4)?;
        self.pos += 4;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// Length-prefixed (u16) NUL-terminated string.
    fn str16(&mut self) -> Option<String> {
        let len = self.u16()? as usize;
        let bytes = self.buf.get(self.pos..self.pos + len)?;
        self.pos += len;
        let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
        Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
    }

    fn skip(&mut self, n: usize) -> Option<()> {
        self.buf.get(self.pos..self.pos + n)?;
        self.pos += n;
        Some(())
    }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.buf.get(self.pos..self.pos + n)?;
        self.pos += n;
        Some(s)
    }
}

/// Parse a controller description in OpenRGB protocol 0 layout.
///
/// Layout (verified against OpenRGB 1.1 by re-reading a live server):
/// type, name, description, version, serial, location, modes, zones, LEDs,
/// colours. Protocol 0 has no vendor string, no segment list, no zone flags and
/// no mode brightness fields, which makes it by far the easiest to parse.
pub fn parse_device(index: u32, data: &[u8]) -> Result<Device, String> {
    let mut r = Reader::new(data);
    let get_u32 =
        |r: &mut Reader, stage: &str| r.u32().ok_or_else(|| format!("truncated at {stage}"));
    let get_u16 =
        |r: &mut Reader, stage: &str| r.u16().ok_or_else(|| format!("truncated at {stage}"));
    let get_str =
        |r: &mut Reader, stage: &str| r.str16().ok_or_else(|| format!("truncated at {stage}"));
    let skip = |r: &mut Reader, n: usize, stage: &str| {
        r.skip(n).ok_or_else(|| format!("truncated at {stage}"))
    };

    let _total = get_u32(&mut r, "total size")?;
    let type_raw = get_u32(&mut r, "device type")?;
    let name = get_str(&mut r, "name")?;
    // protocol 0 carries no vendor string
    let description = get_str(&mut r, "description")?;
    let _version = get_str(&mut r, "version")?;
    let _serial = get_str(&mut r, "serial")?;
    let _location = get_str(&mut r, "location")?;

    let num_modes = get_u16(&mut r, "mode count")?;
    let _active_mode = get_u32(&mut r, "active mode")?;
    for _ in 0..num_modes {
        let _name = get_str(&mut r, "mode name")?;
        // value, flags, speed_min, speed_max
        skip(&mut r, 16, "mode values")?;
        // colors_min, colors_max, speed
        skip(&mut r, 12, "mode ranges")?;
        // direction, color_mode
        skip(&mut r, 8, "mode direction")?;
        let colors = get_u16(&mut r, "mode colours")? as usize;
        skip(&mut r, colors * 4, "mode colour data")?;
    }

    let num_zones = get_u16(&mut r, "zone count")?;
    let mut zones = Vec::with_capacity(num_zones as usize);
    for _ in 0..num_zones {
        let zname = get_str(&mut r, "zone name")?;
        let _ztype = get_u32(&mut r, "zone type")?;
        let _min = get_u32(&mut r, "zone min")?;
        let _max = get_u32(&mut r, "zone max")?;
        let count = get_u32(&mut r, "zone leds")?;
        // the matrix map is always preceded by its own size, even when empty
        let map_size = get_u16(&mut r, "matrix map size")? as usize;
        skip(&mut r, map_size, "matrix map")?;
        zones.push(Zone {
            name: zname,
            leds: count,
        });
    }

    let leds = get_u16(&mut r, "led count")?;
    for _ in 0..leds {
        let _name = get_str(&mut r, "led name")?;
        let _value = get_u32(&mut r, "led value")?;
    }

    let mut colors = Vec::new();
    if let Some(num_colors) = r.u16() {
        colors.reserve(num_colors as usize);
        for _ in 0..num_colors {
            let bytes = r.take(4).ok_or("truncated in colour list")?;
            colors.push((bytes[0], bytes[1], bytes[2]));
        }
    }

    Ok(Device {
        index,
        name,
        description,
        kind: Kind::from_raw(type_raw),
        leds,
        zones,
        colors,
    })
}

// ---- server lifecycle ------------------------------------------------------

/// Where OpenRGB lives on this machine, if we can find it.
pub fn find_openrgb() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(p) = std::env::var("GLOW_OPENRGB") {
        candidates.push(PathBuf::from(p));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("openrgb").join("OpenRGB.exe"));
            candidates.push(
                dir.join("openrgb")
                    .join("OpenRGB Windows 64-bit")
                    .join("OpenRGB.exe"),
            );
        }
    }
    candidates.push(PathBuf::from(
        r"C:\Games\glow\openrgb\OpenRGB Windows 64-bit\OpenRGB.exe",
    ));
    if let Ok(pf) = std::env::var("ProgramFiles") {
        candidates.push(PathBuf::from(&pf).join("OpenRGB").join("OpenRGB.exe"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Make sure a server is listening, starting OpenRGB if it is not, and wait
/// until it has finished device detection.
pub fn ensure_server(log: &mut dyn FnMut(&str)) -> Option<Client> {
    let mut client = match Client::connect(DEFAULT_ADDR) {
        Ok(c) => {
            log("connected to the running OpenRGB server");
            c
        }
        Err(_) => {
            let Some(exe) = find_openrgb() else {
                log("OpenRGB was not found, so RAM and GPU lighting is unavailable");
                return None;
            };
            log("starting OpenRGB in server mode...");
            let mut cmd = std::process::Command::new(&exe);
            cmd.args(["--server", "--startminimized"]);
            if let Some(dir) = exe.parent() {
                cmd.current_dir(dir);
            }
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
            let _ = cmd.spawn();

            let mut connected = None;
            for _ in 0..60 {
                std::thread::sleep(Duration::from_millis(250));
                if let Ok(c) = Client::connect(DEFAULT_ADDR) {
                    connected = Some(c);
                    break;
                }
            }
            match connected {
                Some(c) => {
                    log("OpenRGB server is up");
                    c
                }
                None => {
                    log("OpenRGB did not start a server in time");
                    return None;
                }
            }
        }
    };

    // Detection runs asynchronously after the server starts; wait for it.
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        match client.controller_count() {
            Ok(n) if n > 0 => {
                log(&format!("OpenRGB reports {n} device(s)"));
                return Some(client);
            }
            _ => {}
        }
        if Instant::now() > deadline {
            log("OpenRGB finished detection but reported no devices");
            return Some(client);
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_string(buf: &mut Vec<u8>, text: &str) {
        let bytes = format!("{text}\0").into_bytes();
        buf.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
        buf.extend_from_slice(&bytes);
    }

    /// Build a synthetic protocol-0 controller description.
    fn sample(device_type: u32, leds: u16) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(&0u32.to_le_bytes()); // total size, patched below
        b.extend_from_slice(&device_type.to_le_bytes());
        put_string(&mut b, "Test device");
        put_string(&mut b, "Test description");
        put_string(&mut b, "v1");
        put_string(&mut b, "");
        put_string(&mut b, "slot 1");
        b.extend_from_slice(&0u16.to_le_bytes()); // num modes
        b.extend_from_slice(&0u32.to_le_bytes()); // active mode
        b.extend_from_slice(&1u16.to_le_bytes()); // num zones
        put_string(&mut b, "Zone A");
        b.extend_from_slice(&1u32.to_le_bytes()); // linear
        b.extend_from_slice(&1u32.to_le_bytes()); // min
        b.extend_from_slice(&10u32.to_le_bytes()); // max
        b.extend_from_slice(&(leds as u32).to_le_bytes()); // count
        b.extend_from_slice(&0u16.to_le_bytes()); // matrix map size
        b.extend_from_slice(&leds.to_le_bytes()); // num leds
        for i in 0..leds {
            put_string(&mut b, &format!("LED {i}"));
            b.extend_from_slice(&(i as u32).to_le_bytes());
        }
        b.extend_from_slice(&leds.to_le_bytes()); // colour count
        for _ in 0..leds {
            b.extend_from_slice(&[1, 2, 3, 0]);
        }
        let total = b.len() as u32;
        b[0..4].copy_from_slice(&total.to_le_bytes());
        b
    }

    #[test]
    fn parses_a_controller_description() {
        let data = sample(2, 8);
        let dev = parse_device(3, &data).expect("parses");
        assert_eq!(dev.index, 3);
        assert_eq!(dev.name, "Test device");
        assert_eq!(dev.description, "Test description");
        assert_eq!(dev.kind, Kind::Dram);
        assert_eq!(dev.leds, 8);
        assert_eq!(dev.zones.len(), 1);
        assert_eq!(dev.zones[0].leds, 8);
        assert_eq!(dev.colors.len(), 8);
        assert_eq!(dev.colors[0], (1, 2, 3));
    }

    #[test]
    fn truncated_descriptions_are_rejected() {
        let mut data = sample(2, 4);
        data.truncate(data.len() - 6);
        assert!(parse_device(0, &data).is_err());
    }

    #[test]
    fn only_memory_gpu_and_coolers_are_driveable() {
        for (raw, expected) in [
            (2u32, true), // DRAM
            (3, true),    // GPU
            (4, true),    // cooler
            (6, false),   // keyboard
            (5, false),   // light strip (some keyboards report this)
            (7, false),   // mouse
            (8, false),   // headset
            (0, false),   // unknown
        ] {
            let data = sample(raw, 2);
            let dev = parse_device(0, &data).expect("parses");
            assert_eq!(dev.driveable(), expected, "device type {raw}");
        }
    }
}
