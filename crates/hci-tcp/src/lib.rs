//! H4 over TCP: the "virtual controller" transport.
//!
//! BlueCaster's `tools/emu/emu_sink.py` serves a Bumble virtual controller on
//! a TCP socket in H4 framing. This transport lets the whole stack run
//! against that sink without Bluetooth hardware, which is how the L2CAP /
//! SDP / AVDTP milestones can be tested before a real headset is available.
//!
//! H4 framing is one type byte followed by the HCI packet:
//! `0x01` command, `0x02` ACL, `0x03` SCO, `0x04` event.

use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use ldacbridge_bt_core::HciTransport;

pub const H4_COMMAND: u8 = 0x01;
pub const H4_ACL: u8 = 0x02;
pub const H4_SCO: u8 = 0x03;
pub const H4_EVENT: u8 = 0x04;

pub struct TcpH4 {
    stream: TcpStream,
    pending_acl: VecDeque<Vec<u8>>,
    pending_events: VecDeque<Vec<u8>>,
}

impl TcpH4 {
    pub fn connect(address: &str) -> Result<Self> {
        let stream = TcpStream::connect(address).with_context(|| format!("cannot connect to {address}"))?;
        stream.set_nodelay(true).ok();
        Ok(Self { stream, pending_acl: VecDeque::new(), pending_events: VecDeque::new() })
    }

    fn read_exact_timeout(&mut self, buf: &mut [u8], timeout: Duration) -> Result<bool> {
        self.stream.set_read_timeout(Some(timeout))?;
        let mut filled = 0;
        while filled < buf.len() {
            match self.stream.read(&mut buf[filled..]) {
                Ok(0) => bail!("virtual controller closed the connection"),
                Ok(n) => filled += n,
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => return Ok(false),
                Err(e) => return Err(e).context("reading from the virtual controller"),
            }
        }
        Ok(true)
    }

    /// Read one H4 packet (type + payload). Returns None on timeout.
    pub fn read_packet(&mut self, timeout: Duration) -> Result<Option<(u8, Vec<u8>)>> {
        let mut type_byte = [0u8; 1];
        if !self.read_exact_timeout(&mut type_byte, timeout)? {
            return Ok(None);
        }
        let header_len = match type_byte[0] {
            H4_COMMAND | H4_EVENT => 2,
            H4_ACL => 4,
            H4_SCO => 3,
            other => bail!("unknown H4 packet type 0x{other:02X}"),
        };
        let mut header = vec![0u8; header_len];
        if !self.read_exact_timeout(&mut header, timeout)? {
            return Ok(None);
        }
        let payload_len = match type_byte[0] {
            H4_COMMAND | H4_EVENT => header[1] as usize,
            H4_ACL => u16::from_le_bytes([header[2], header[3]]) as usize,
            H4_SCO => header[2] as usize,
            _ => unreachable!(),
        };
        let mut payload = vec![0u8; payload_len];
        if !self.read_exact_timeout(&mut payload, timeout)? {
            return Ok(None);
        }
        let mut packet = Vec::with_capacity(header_len + payload_len);
        packet.extend_from_slice(&header);
        packet.extend_from_slice(&payload);
        Ok(Some((type_byte[0], packet)))
    }

    /// Write an H4 packet.
    pub fn write_packet(&mut self, packet_type: u8, payload: &[u8]) -> Result<()> {
        self.stream.write_all(&[packet_type])?;
        self.stream.write_all(payload)?;
        self.stream.flush()?;
        Ok(())
    }
}

impl HciTransport for TcpH4 {
    fn send_command(&mut self, packet: &[u8], _timeout: Duration) -> Result<()> {
        self.write_packet(H4_COMMAND, packet)
    }

    fn read_event_transfer(&mut self, timeout: Duration) -> Result<Vec<u8>> {
        if let Some(event) = self.pending_events.pop_front() {
            return Ok(event);
        }
        // ACL packets that arrive while waiting for events are stashed for
        // read_acl.
        loop {
            match self.read_packet(timeout)? {
                Some((H4_EVENT, payload)) => return Ok(payload),
                Some((H4_ACL, payload)) => self.pending_acl.push_back(payload),
                Some((_other, _)) => continue,
                None => return Ok(Vec::new()),
            }
        }
    }

    fn send_acl(&mut self, packet: &[u8], _timeout: Duration) -> Result<()> {
        self.write_packet(H4_ACL, packet)
    }

    fn read_acl(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>> {
        if let Some(packet) = self.pending_acl.pop_front() {
            return Ok(Some(packet));
        }
        loop {
            match self.read_packet(timeout)? {
                Some((H4_ACL, payload)) => return Ok(Some(payload)),
                Some((H4_EVENT, payload)) => {
                    // Keep events for the next pump_events call instead of
                    // dropping them (e.g. Number Of Completed Packets).
                    self.pending_events.push_back(payload);
                }
                Some((_other, _)) => continue,
                None => return Ok(None),
            }
        }
    }
}
