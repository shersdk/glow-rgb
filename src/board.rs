//! High-level control of the motherboard's addressable and 12 V LED headers.

use std::thread::sleep;
use std::time::Duration;

use crate::hid::Device;
use crate::protocol;

pub const BOARD_VID: u16 = 0x1462;
pub const BOARD_PID: u16 = 0x7d67;

/// Pause between feature reports, mirroring SignalRGB's own pacing.
const REPORT_GAP: Duration = Duration::from_millis(5);

pub struct Board {
    dev: Device,
}

impl Board {
    pub fn open() -> Option<Board> {
        let desc = crate::enumerate()
            .into_iter()
            .find(|d| d.vendor_id == BOARD_VID && d.product_id == BOARD_PID)?;
        Some(Board {
            dev: Device::open(&desc.path)?,
        })
    }

    pub fn report_len(&self, id: u8) -> Option<usize> {
        self.dev.report_len(id)
    }

    fn send(&self, id: u8, mut packet: Vec<u8>) -> Result<(), String> {
        let want = self
            .dev
            .report_len(id)
            .ok_or_else(|| format!("device does not accept report 0x{id:02x}"))?;
        if packet.len() != want {
            packet.resize(want, 0);
        }
        self.dev.write(&packet).map_err(crate::hid::error_text)
    }

    /// One complete frame: zone config, then a single colour report carrying
    /// both addressable headers *and* the 12 V headers.
    ///
    /// The 12 V colours only exist inside that combined frame, so above
    /// `MAX_COMBINED_LEDS` we fall back to per-header frames (which cannot set
    /// the 12 V headers, but keep the addressable ones working).
    pub fn set_frame(
        &self,
        leds: u16,
        header1: &[u8],
        header2: &[u8],
        twelve_volt: (u8, u8, u8),
    ) -> Result<(), String> {
        self.send(
            protocol::REPORT_CONFIG,
            protocol::config_packet([leds, leds, 1]),
        )?;
        sleep(REPORT_GAP);

        if leds <= protocol::MAX_COMBINED_LEDS {
            let packet = protocol::combined_packet(leds, twelve_volt, header1, header2);
            return self.send(protocol::REPORT_COLOR, packet);
        }

        self.send(protocol::REPORT_COLOR, protocol::color_packet(0, header1))?;
        sleep(REPORT_GAP);
        self.send(protocol::REPORT_COLOR, protocol::color_packet(1, header2))?;
        Ok(())
    }

    /// Paint a single addressable header, leaving the others alone.
    pub fn set_header(
        &self,
        index: u8,
        leds: u16,
        pixels: &[u8],
        _twelve: (u8, u8, u8),
    ) -> Result<(), String> {
        self.send(
            protocol::REPORT_CONFIG,
            protocol::config_packet([leds, leds, 1]),
        )?;
        sleep(REPORT_GAP);
        self.send(
            protocol::REPORT_COLOR,
            protocol::color_packet(index, pixels),
        )
    }

    /// Flat colour on both addressable headers.
    pub fn solid(&self, rgb: (u8, u8, u8), leds: u16) -> Result<(), String> {
        let pixels = protocol::solid(leds, rgb);
        self.set_frame(leds, &pixels, &pixels, rgb)
    }

    /// Turn everything off.
    pub fn off(&self) -> Result<(), String> {
        self.solid((0, 0, 0), protocol::MAX_LEDS_PER_HEADER)
    }
}
