//! HCI command/event codec (Bluetooth Core specification, Vol. 4).
//!
//! HCI over USB ("H2") carries commands as class-specific control transfers
//! with this packet layout (no H4 type byte):
//!
//! `[opcode_lo, opcode_hi, parameter_length, parameters...]`
//!
//! Events arrive on the interrupt IN pipe without a type byte:
//!
//! `[event_code, parameter_length, parameters...]`

/// HCI command packet marker (H4). HCI USB uses no type byte, but captures
/// and the later H4 transport need the value.
pub const HCI_COMMAND_PACKET: u8 = 0x01;
/// HCI ACL data packet marker (H4).
pub const HCI_ACL_DATA_PACKET: u8 = 0x02;
/// HCI event packet marker (H4).
pub const HCI_EVENT_PACKET: u8 = 0x04;

// ---- Opcodes used by M0 --------------------------------------------------

/// HCI_Reset
pub const OP_HCI_RESET: u16 = 0x0C03;
/// HCI_Read_Local_Version_Information
pub const OP_READ_LOCAL_VERSION: u16 = 0x1001;
/// HCI_Read_Local_Supported_Features
pub const OP_READ_LOCAL_FEATURES: u16 = 0x1003;
/// HCI_Read_Buffer_Size
pub const OP_READ_BUFFER_SIZE: u16 = 0x1005;
/// HCI_Read_BD_ADDR
pub const OP_READ_BD_ADDR: u16 = 0x1009;

/// Build an HCI command packet (opcode, parameter length, parameters).
pub fn command(opcode: u16, params: &[u8]) -> Vec<u8> {
    let [lo, hi] = opcode.to_le_bytes();
    let mut packet = Vec::with_capacity(3 + params.len());
    packet.push(lo);
    packet.push(hi);
    packet.push(params.len() as u8);
    packet.extend_from_slice(params);
    packet
}

/// A parsed HCI event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event<'a> {
    /// Command Complete: opcode, status and the return parameters after the
    /// status byte.
    CommandComplete {
        opcode: u16,
        status: u8,
        ret: &'a [u8],
    },
    /// Command Status: opcode and status.
    CommandStatus { opcode: u16, status: u8 },
    /// Any other event: code and parameters.
    Other { code: u8, params: &'a [u8] },
}

/// Length of the whole HCI event packet at the start of `data`, when the
/// header is complete.
pub fn event_packet_len(data: &[u8]) -> Option<usize> {
    data.get(1).map(|len| 2 + *len as usize)
}

/// Parse one complete HCI event packet (`[code, len, params...]`).
pub fn parse_event(packet: &[u8]) -> Option<Event<'_>> {
    let len = event_packet_len(packet)?;
    if packet.len() < len {
        return None;
    }
    let code = packet[0];
    let params = &packet[2..len];
    match (code, params) {
        (0x0E, [_, op_lo, op_hi, status, ret @ ..]) => Some(Event::CommandComplete {
            opcode: u16::from_le_bytes([*op_lo, *op_hi]),
            status: *status,
            ret,
        }),
        (0x0F, [status, _, op_lo, op_hi]) => Some(Event::CommandStatus {
            opcode: u16::from_le_bytes([*op_lo, *op_hi]),
            status: *status,
        }),
        (code, params) => Some(Event::Other { code, params }),
    }
}

/// Reassembles HCI event packets from USB interrupt transfers. A transfer
/// may hold several events or only part of one.
#[derive(Default)]
pub struct EventReassembler {
    buffer: Vec<u8>,
}

impl EventReassembler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed received bytes; calls `deliver` once per complete event.
    pub fn push(&mut self, data: &[u8], mut deliver: impl FnMut(&[u8])) {
        self.buffer.extend_from_slice(data);
        let mut start = 0;
        while let Some(len) = event_packet_len(&self.buffer[start..]) {
            if self.buffer.len() - start < len {
                break;
            }
            deliver(&self.buffer[start..start + len]);
            start += len;
        }
        self.buffer.drain(..start);
    }

    pub fn clear(&mut self) {
        self.buffer.clear();
    }
}

// ---- Controller information ---------------------------------------------

/// Return parameters of HCI_Read_Local_Version_Information.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalVersion {
    pub hci_version: u8,
    pub hci_revision: u16,
    pub lmp_version: u8,
    pub manufacturer: u16,
    pub lmp_subversion: u16,
}

impl LocalVersion {
    /// Parse the bytes after the status byte.
    pub fn parse(ret: &[u8]) -> Option<Self> {
        if ret.len() < 8 {
            return None;
        }
        Some(Self {
            hci_version: ret[0],
            hci_revision: u16::from_le_bytes([ret[1], ret[2]]),
            lmp_version: ret[3],
            manufacturer: u16::from_le_bytes([ret[4], ret[5]]),
            lmp_subversion: u16::from_le_bytes([ret[6], ret[7]]),
        })
    }

    /// Human-readable version name ("Bluetooth 5.4" etc.).
    pub fn version_name(&self) -> &'static str {
        match self.hci_version {
            0x00 => "1.0b",
            0x01 => "1.1",
            0x02 => "1.2",
            0x03 => "2.0",
            0x04 => "2.1",
            0x05 => "3.0",
            0x06 => "4.0",
            0x07 => "4.1",
            0x08 => "4.2",
            0x09 => "5.0",
            0x0A => "5.1",
            0x0B => "5.2",
            0x0C => "5.3",
            0x0D => "5.4",
            0x0E => "6.0",
            _ => "unknown",
        }
    }
}

/// Return parameters of HCI_Read_Buffer_Size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BufferSize {
    pub acl_mtu: u16,
    pub sco_mtu: u8,
    pub acl_max_packets: u16,
    pub sco_max_packets: u16,
}

impl BufferSize {
    /// Parse the bytes after the status byte.
    pub fn parse(ret: &[u8]) -> Option<Self> {
        if ret.len() < 7 {
            return None;
        }
        Some(Self {
            acl_mtu: u16::from_le_bytes([ret[0], ret[1]]),
            sco_mtu: ret[2],
            acl_max_packets: u16::from_le_bytes([ret[3], ret[4]]),
            sco_max_packets: u16::from_le_bytes([ret[5], ret[6]]),
        })
    }
}

/// Format a Bluetooth device address from its HCI wire order (little endian,
/// i.e. the six bytes reversed relative to the usual colon notation).
pub fn format_bd_addr(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 6 {
        return None;
    }
    Some(
        bytes[..6]
            .iter()
            .rev()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(":"),
    )
}

/// Manufacturer names used in the diagnostics we print. Unknown ids fall
/// back to a hex number.
pub fn manufacturer_name(id: u16) -> &'static str {
    match id {
        0x000D => "Texas Instruments",
        0x001D => "Qualcomm",
        0x005D => "Realtek Semiconductor Corp.",
        0x000A => "Cambridge Silicon Radio",
        0x0002 => "Intel Corp.",
        0x000F => "Broadcom",
        0x0046 => "MediaTek",
        _ => "unknown",
    }
}
