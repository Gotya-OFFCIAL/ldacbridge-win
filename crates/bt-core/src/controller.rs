//! A synchronous HCI command channel on top of a packet transport.
//!
//! M0/M1 only need one outstanding command at a time. Streaming will add a
//! proper dispatcher; the transport trait keeps that change local.

use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

use crate::{command, parse_event, Event, EventReassembler};

/// A raw HCI packet transport (HCI USB today, H4 over TCP later).
pub trait HciTransport {
    fn send_command(&mut self, packet: &[u8], timeout: Duration) -> Result<()>;
    fn read_event_transfer(&mut self, timeout: Duration) -> Result<Vec<u8>>;

    /// Send one ACL data packet (HCI ACL header included).
    fn send_acl(&mut self, _packet: &[u8], _timeout: Duration) -> Result<()> {
        Err(anyhow::anyhow!("this transport does not support ACL data"))
    }

    /// Read one ACL data packet, or None on timeout.
    fn read_acl(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }
}

/// Return parameters of a Command Complete event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandComplete {
    pub status: u8,
    pub ret: Vec<u8>,
}

/// A controller driven one command at a time.
pub struct Controller<T: HciTransport> {
    transport: T,
    events: EventReassembler,
}

impl<T: HciTransport> Controller<T> {
    pub fn new(transport: T) -> Self {
        Self { transport, events: EventReassembler::new() }
    }

    pub fn transport(&mut self) -> &mut T {
        &mut self.transport
    }

    /// Send one command and wait for its Command Complete event.
    pub fn command(&mut self, opcode: u16, params: &[u8], timeout: Duration) -> Result<CommandComplete> {
        self.transport.send_command(&command(opcode, params), timeout)?;
        let deadline = Instant::now() + timeout.max(Duration::from_millis(500));
        let mut found: Option<CommandComplete> = None;
        while Instant::now() < deadline && found.is_none() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let data = self
                .transport
                .read_event_transfer(remaining.min(Duration::from_millis(500)))
                .context("waiting for HCI command complete")?;
            self.events.push(&data, |packet| {
                if found.is_some() {
                    return;
                }
                match parse_event(packet) {
                    Some(Event::CommandComplete { opcode: got, status, ret }) if got == opcode => {
                        found = Some(CommandComplete { status, ret: ret.to_vec() });
                    }
                    Some(Event::CommandStatus { opcode: got, status }) if got == opcode => {
                        eprintln!("note: command 0x{opcode:04X} returned status 0x{status:02X}");
                    }
                    _ => {}
                }
            });
        }
        found.with_context(|| format!("timeout waiting for command complete 0x{opcode:04X}"))
    }

    /// Send one command and require `status == 0`.
    pub fn command_ok(&mut self, opcode: u16, params: &[u8], timeout: Duration) -> Result<CommandComplete> {
        let complete = self.command(opcode, params, timeout)?;
        if complete.status != 0 {
            bail!("command 0x{opcode:04X} failed with status 0x{:02X}", complete.status);
        }
        Ok(complete)
    }

    /// Send a raw HCI packet without waiting for a reply (commands that
    /// answer with Command Status and a later event, e.g. Inquiry).
    pub fn send_packet(&mut self, packet: &[u8], timeout: Duration) -> Result<()> {
        self.transport.send_command(packet, timeout)
    }

    /// Send one ACL data packet (HCI ACL header included).
    pub fn send_acl(&mut self, packet: &[u8], timeout: Duration) -> Result<()> {
        self.transport.send_acl(packet, timeout)
    }

    /// Read one ACL data packet, or None on timeout.
    pub fn read_acl(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>> {
        self.transport.read_acl(timeout)
    }

    /// Read events for up to `timeout` and hand each complete event to
    /// `deliver`.
    pub fn pump_events(
        &mut self,
        timeout: Duration,
        mut deliver: impl FnMut(Event<'_>),
    ) -> Result<()> {
        let data = self.transport.read_event_transfer(timeout)?;
        self.events.push(&data, |packet| {
            if let Some(event) = parse_event(packet) {
                deliver(event);
            }
        });
        Ok(())
    }
}
