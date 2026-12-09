//! MSI Mystic Light "185 byte" protocol, as used by MSI 600/700/800-series
//! motherboards that expose a USB HID "MYSTIC LIGHT" device (e.g. `1462:7d67`
//! on the PRO X670-P WIFI).
//!
//! Two feature reports matter:
//!
//! * `0x52` — 185-byte *config* report describing every LED zone and, for the
//!   addressable headers, how many LEDs are attached. It also sets per-LED
//!   ("efficiency") mode, which is what makes per-pixel colours work.
//! * `0x53` — 725-byte *colour* report, one per addressable header:
//!   `53 25 04 <header> 00` followed by R,G,B triples.
//!
//! Command layout verified against SignalRGB's `MSI_185Byte_Controller.js`
//! plugin shipped for this board.

pub const REPORT_CONFIG: u8 = 0x52;
pub const REPORT_COLOR: u8 = 0x53;

/// Length of the config report in bytes, including the report ID.
pub const CONFIG_LEN: usize = 185;
/// Length of each colour report in bytes, including the report ID.
pub const COLOR_LEN: usize = 725;

/// Colour packet type byte for the addressable (ARGB) headers.
const CMD_ARGB: u8 = 0x04;

/// Maximum pixels one addressable header accepts.
pub const MAX_LEDS_PER_HEADER: u16 = 120;

/// A zone record in the config report: 10 bytes, optionally +1 LED count.
#[derive(Clone, Copy)]
struct Zone {
    a: u8,
    b: u8,
    c: u8,
}

impl Zone {
    const fn new(a: u8, b: u8, c: u8) -> Self {
        Zone { a, b, c }
    }

    fn push(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&[self.a, 0, 0, 0, self.b, 0, 0, 0, self.c, 0]);
    }
}

const JRGB1: Zone = Zone::new(0x01, 0x08, 0x80);
const JPIPE: Zone = Zone::new(0x01, 0x2a, 0x80);
const JRAINBOW: Zone = Zone::new(0x01, 0x29, 0x80);
const JRAINBOW_LAST: Zone = Zone::new(0x01, 0x29, 0x82);
const JCORSAIR: Zone = Zone::new(0x01, 0x28, 0x80);
const JONBOARD1: Zone = Zone::new(0x25, 0xa9, 0xbf);
const JRGB2: Zone = Zone::new(0x01, 0x2a, 0x80);

/// Build the 185-byte per-LED config report.
///
/// `led_counts` is the number of pixels on each addressable header (JARGB1..3).
/// Zones this board does not have still get a record — the firmware expects the
/// full table — so they are filled with placeholder values.
pub fn config_packet(led_counts: [u16; 3]) -> Vec<u8> {
    let mut p = Vec::with_capacity(CONFIG_LEN);
    p.push(REPORT_CONFIG);

    JRGB1.push(&mut p);
    JPIPE.push(&mut p);
    JPIPE.push(&mut p);

    for (i, count) in led_counts.iter().enumerate() {
        let z = if i == 2 { JRAINBOW_LAST } else { JRAINBOW };
        z.push(&mut p);
        p.push((*count).clamp(1, MAX_LEDS_PER_HEADER) as u8);
    }

    JCORSAIR.push(&mut p);
    JONBOARD1.push(&mut p);
    for _ in 0..9 {
        JCORSAIR.push(&mut p);
    }
    JRGB2.push(&mut p);

    p.push(0x00); // save flag
    debug_assert_eq!(p.len(), CONFIG_LEN);
    p
}

/// Build a colour report for one addressable header.
///
/// `pixels` is a flat R,G,B buffer; it is zero-padded to the full report
/// length so unused pixels stay dark.
pub fn color_packet(header: u8, pixels: &[u8]) -> Vec<u8> {
    let mut p = vec![0u8; COLOR_LEN];
    p[0] = REPORT_COLOR;
    p[1] = 0x25;
    p[2] = CMD_ARGB;
    p[3] = header;
    p[4] = 0x00;

    let room = COLOR_LEN - 5;
    let n = pixels.len().min(room);
    p[5..5 + n].copy_from_slice(&pixels[..n]);
    p
}

/// Report length 0x53 carries. The combined frame below must fit in it.
pub const MAX_COMBINED_LEDS: u16 = 119;

/// Build the "everything at once" colour report.
///
/// This is the frame SignalRGB actually sends for boards like this one, and it
/// is the only frame that carries colours for the 12 V headers: the firmware
/// parses it positionally as
/// `onboard LEDs, 12 V header 1, 12 V header 2, JARGB1 pixels, JARGB2 pixels`.
/// Sending a bare 12 V-only frame leaves the addressable headers at zero, which
/// is why the case went dark when that was tried.
///
/// Fits while `5 + 6 + 6*leds <= 725`, i.e. up to 119 LEDs per header.
pub fn combined_packet(
    leds: u16,
    twelve_volt: (u8, u8, u8),
    argb1: &[u8],
    argb2: &[u8],
) -> Vec<u8> {
    let mut p = vec![0u8; COLOR_LEN];
    p[0] = REPORT_COLOR;
    p[1] = 0x25;
    p[2] = 0x06;
    p[3] = 0x00;
    p[4] = 0x00;

    // This board has no onboard LEDs, so the frame starts with the two 12 V
    // headers.
    let mut i = 5;
    for _ in 0..2 {
        p[i] = twelve_volt.0;
        p[i + 1] = twelve_volt.1;
        p[i + 2] = twelve_volt.2;
        i += 3;
    }

    for pixels in [argb1, argb2] {
        let n = pixels.len().min((leds as usize) * 3).min(COLOR_LEN - i);
        p[i..i + n].copy_from_slice(&pixels[..n]);
        i += n;
    }
    p
}

/// Flat R,G,B buffer of `count` identical pixels.
pub fn solid(count: u16, rgb: (u8, u8, u8)) -> Vec<u8> {
    let n = count.min(MAX_LEDS_PER_HEADER) as usize;
    let mut v = Vec::with_capacity(n * 3);
    for _ in 0..n {
        v.extend_from_slice(&[rgb.0, rgb.1, rgb.2]);
    }
    v
}

/// Flat R,G,B buffer where pixel `i` of `count` sits on a 0..=1 hue sweep.
pub fn rainbow(count: u16) -> Vec<u8> {
    let n = count.min(MAX_LEDS_PER_HEADER) as usize;
    let mut v = Vec::with_capacity(n * 3);
    for i in 0..n {
        let hue = i as f32 / n.max(1) as f32;
        let (r, g, b) = hue_to_rgb(hue);
        v.extend_from_slice(&[r, g, b]);
    }
    v
}

/// HSV hue (0..1, full saturation and value) to RGB.
pub fn hue_to_rgb(hue: f32) -> (u8, u8, u8) {
    let h = (hue.fract() + 1.0).fract() * 6.0;
    let x = (1.0 - (h % 2.0 - 1.0).abs()) * 255.0;
    let (r, g, b) = match h as u32 {
        0 => (255.0, x, 0.0),
        1 => (x, 255.0, 0.0),
        2 => (0.0, 255.0, x),
        3 => (0.0, x, 255.0),
        4 => (x, 0.0, 255.0),
        _ => (255.0, 0.0, x),
    };
    (r as u8, g as u8, b as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_is_185_bytes() {
        let p = config_packet([60, 60, 1]);
        assert_eq!(p.len(), CONFIG_LEN);
        assert_eq!(p[0], REPORT_CONFIG);
        assert_eq!(*p.last().unwrap(), 0x00);
    }

    #[test]
    fn config_encodes_led_counts() {
        let p = config_packet([40, 32, 1]);
        // records: id(1) + 3 zones(30) = 31, then JRainbow1 record + count
        assert_eq!(p[1 + 30 + 10], 40);
        assert_eq!(p[1 + 30 + 11 + 10], 32);
    }

    #[test]
    fn color_header_bytes() {
        let p = color_packet(1, &solid(2, (255, 0, 0)));
        assert_eq!(p.len(), COLOR_LEN);
        assert_eq!(&p[..5], &[REPORT_COLOR, 0x25, CMD_ARGB, 1, 0x00]);
        assert_eq!(&p[5..11], &[255, 0, 0, 255, 0, 0]);
        assert!(p[11..].iter().all(|b| *b == 0));
    }

    #[test]
    fn solid_clamps_to_header_max() {
        assert_eq!(solid(1000, (1, 2, 3)).len(), 120 * 3);
    }
}

#[cfg(test)]
mod combined_tests {
    use super::*;

    #[test]
    fn combined_frame_layout() {
        let a1 = solid(2, (255, 0, 0));
        let a2 = solid(2, (0, 0, 255));
        let p = combined_packet(2, (0, 255, 0), &a1, &a2);
        assert_eq!(p.len(), COLOR_LEN);
        assert_eq!(&p[..5], &[REPORT_COLOR, 0x25, 0x06, 0x00, 0x00]);
        // two 12 V headers, one colour each
        assert_eq!(&p[5..11], &[0, 255, 0, 0, 255, 0]);
        // then JARGB1 pixels, then JARGB2 pixels
        assert_eq!(&p[11..17], &[255, 0, 0, 255, 0, 0]);
        assert_eq!(&p[17..23], &[0, 0, 255, 0, 0, 255]);
        assert!(p[23..].iter().all(|b| *b == 0));
    }

    #[test]
    fn combined_frame_fits_at_the_limit() {
        let a = solid(MAX_COMBINED_LEDS, (1, 2, 3));
        let p = combined_packet(MAX_COMBINED_LEDS, (9, 9, 9), &a, &a);
        assert_eq!(p.len(), COLOR_LEN);
        let used = 5 + 6 + a.len() * 2;
        assert!(used <= COLOR_LEN, "needs {used} bytes");
    }
}
