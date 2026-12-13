//! L2CAP framing and signaling (Bluetooth Core, Vol. 3, Part A).
//!
//! Only the subset needed for A2DP is here: the ACL packet wrapper, the
//! basic L2CAP header, and the signaling commands that open and configure a
//! connection-oriented channel. A2DP uses PSM 0x0019 (AVDTP); SDP uses
//! PSM 0x0001.

/// L2CAP signaling channel CID.
pub const CID_SIGNALING: u16 = 0x0001;
/// SDP PSM.
pub const PSM_SDP: u16 = 0x0001;
/// AVDTP PSM.
pub const PSM_AVDTP: u16 = 0x0019;

/// HCI ACL packet flags (two bits).
pub const PB_FIRST: u8 = 0b10;
pub const PB_CONTINUATION: u8 = 0b01;

/// Build an HCI ACL data packet around an L2CAP PDU.
pub fn build_acl(handle: u16, pb: u8, l2cap_pdu: &[u8]) -> Vec<u8> {
    let flags = (handle & 0x0FFF) | (((pb as u16) & 0x3) << 12);
    let mut packet = Vec::with_capacity(4 + l2cap_pdu.len());
    packet.extend_from_slice(&flags.to_le_bytes());
    packet.extend_from_slice(&(l2cap_pdu.len() as u16).to_le_bytes());
    packet.extend_from_slice(l2cap_pdu);
    packet
}

/// Parsed HCI ACL packet.
#[derive(Debug, Clone, Copy)]
pub struct AclPacket<'a> {
    pub handle: u16,
    pub pb: u8,
    pub payload: &'a [u8],
}

pub fn parse_acl(packet: &[u8]) -> Option<AclPacket<'_>> {
    if packet.len() < 4 {
        return None;
    }
    let flags = u16::from_le_bytes([packet[0], packet[1]]);
    let len = u16::from_le_bytes([packet[2], packet[3]]) as usize;
    if packet.len() < 4 + len {
        return None;
    }
    Some(AclPacket {
        handle: flags & 0x0FFF,
        pb: ((flags >> 12) & 0x3) as u8,
        payload: &packet[4..4 + len],
    })
}

/// Reassembles an L2CAP PDU from ACL fragments.
#[derive(Default)]
pub struct AclReassembler {
    buffer: Vec<u8>,
}

impl AclReassembler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed an ACL packet; returns the complete L2CAP PDU when the packet
    /// completes one.
    pub fn push(&mut self, packet: &[u8]) -> Option<Vec<u8>> {
        let acl = parse_acl(packet)?;
        if acl.pb == PB_CONTINUATION {
            self.buffer.extend_from_slice(acl.payload);
        } else {
            self.buffer.clear();
            self.buffer.extend_from_slice(acl.payload);
        }
        // An L2CAP PDU: length (2), CID (2), payload (length)
        if self.buffer.len() >= 4 {
            let len = u16::from_le_bytes([self.buffer[0], self.buffer[1]]) as usize;
            if self.buffer.len() >= 4 + len {
                let pdu = self.buffer[..4 + len].to_vec();
                self.buffer.drain(..4 + len);
                return Some(pdu);
            }
        }
        None
    }
}

/// Build an L2CAP PDU.
pub fn build_l2cap(cid: u16, payload: &[u8]) -> Vec<u8> {
    let mut pdu = Vec::with_capacity(4 + payload.len());
    pdu.extend_from_slice(&(payload.len() as u16).to_le_bytes());
    pdu.extend_from_slice(&cid.to_le_bytes());
    pdu.extend_from_slice(payload);
    pdu
}

/// Parse an L2CAP PDU into (CID, payload).
pub fn parse_l2cap(pdu: &[u8]) -> Option<(u16, &[u8])> {
    if pdu.len() < 4 {
        return None;
    }
    let len = u16::from_le_bytes([pdu[0], pdu[1]]) as usize;
    if pdu.len() < 4 + len {
        return None;
    }
    Some((u16::from_le_bytes([pdu[2], pdu[3]]), &pdu[4..4 + len]))
}

/// One L2CAP signaling command/response.
#[derive(Debug, Clone)]
pub struct Signal {
    pub code: u8,
    pub id: u8,
    pub data: Vec<u8>,
}

pub const SIGNAL_COMMAND_REJECT: u8 = 0x01;
pub const SIGNAL_CONNECTION_REQUEST: u8 = 0x02;
pub const SIGNAL_CONNECTION_RESPONSE: u8 = 0x03;
pub const SIGNAL_CONFIGURATION_REQUEST: u8 = 0x04;
pub const SIGNAL_CONFIGURATION_RESPONSE: u8 = 0x05;
pub const SIGNAL_DISCONNECTION_REQUEST: u8 = 0x06;
pub const SIGNAL_DISCONNECTION_RESPONSE: u8 = 0x07;
pub const SIGNAL_INFORMATION_REQUEST: u8 = 0x0A;
pub const SIGNAL_INFORMATION_RESPONSE: u8 = 0x0B;

/// Build a signaling command/response payload (to go on CID 1).
pub fn build_signal(code: u8, id: u8, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + data.len());
    out.push(code);
    out.push(id);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

/// Parse the signaling commands in an L2CAP signaling payload.
pub fn parse_signals(payload: &[u8]) -> Vec<Signal> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos + 4 <= payload.len() {
        let code = payload[pos];
        let id = payload[pos + 1];
        let len = u16::from_le_bytes([payload[pos + 2], payload[pos + 3]]) as usize;
        if pos + 4 + len > payload.len() {
            break;
        }
        out.push(Signal { code, id, data: payload[pos + 4..pos + 4 + len].to_vec() });
        pos += 4 + len;
    }
    out
}

/// Configuration option: MTU (type 0x01).
pub fn mtu_option(mtu: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(4);
    out.push(0x01);
    out.push(0x02);
    out.extend_from_slice(&mtu.to_le_bytes());
    out
}

/// Connection Response result codes.
pub const CONNECTION_SUCCESS: u16 = 0x0000;
pub const CONNECTION_PENDING: u16 = 0x0001;

/// Parse a Connection Response: (DCID, SCID, result, status).
pub fn parse_connection_response(data: &[u8]) -> Option<(u16, u16, u16, u16)> {
    if data.len() < 8 {
        return None;
    }
    Some((
        u16::from_le_bytes([data[0], data[1]]),
        u16::from_le_bytes([data[2], data[3]]),
        u16::from_le_bytes([data[4], data[5]]),
        u16::from_le_bytes([data[6], data[7]]),
    ))
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn l2cap_round_trip() {
        let pdu = build_l2cap(CID_SIGNALING, &[1, 2, 3]);
        assert_eq!(parse_l2cap(&pdu), Some((CID_SIGNALING, &[1u8, 2, 3][..])));
    }

    #[test]
    fn acl_reassembles_two_fragments() {
        let pdu = build_l2cap(0x0040, &[0xAA; 10]);
        let first = build_acl(1, PB_FIRST, &pdu[..6]);
        let second = build_acl(1, PB_CONTINUATION, &pdu[6..]);
        let mut r = AclReassembler::new();
        assert!(r.push(&first).is_none());
        assert_eq!(r.push(&second).as_deref(), Some(pdu.as_slice()));
    }

    #[test]
    fn signaling_parse() {
        let payload = build_signal(SIGNAL_CONNECTION_REQUEST, 7, &[0x19, 0x00, 0x80, 0x00]);
        let signals = parse_signals(&payload);
        assert_eq!(signals.len(), 1);
        assert_eq!(signals[0].code, SIGNAL_CONNECTION_REQUEST);
        assert_eq!(signals[0].id, 7);
        assert_eq!(signals[0].data, [0x19, 0x00, 0x80, 0x00]);
    }
}
