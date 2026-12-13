//! AVDTP signaling messages (A2DP, Bluetooth SIG).
//!
//! AVDTP runs over an L2CAP connection-oriented channel on PSM 0x0019.
//! This module holds the signal identifiers and the Discover / Get
//! Capabilities codecs needed to inspect an A2DP sink.

pub const SIGNAL_DISCOVER: u8 = 0x01;
pub const SIGNAL_GET_CAPABILITIES: u8 = 0x02;
pub const SIGNAL_SET_CONFIGURATION: u8 = 0x03;
pub const SIGNAL_GET_CONFIGURATION: u8 = 0x04;
pub const SIGNAL_RECONFIGURE: u8 = 0x05;
pub const SIGNAL_OPEN: u8 = 0x06;
pub const SIGNAL_START: u8 = 0x07;
pub const SIGNAL_CLOSE: u8 = 0x08;
pub const SIGNAL_SUSPEND: u8 = 0x09;
pub const SIGNAL_ABORT: u8 = 0x0A;
pub const SIGNAL_SECURITY_CONTROL: u8 = 0x0B;
pub const SIGNAL_GET_ALL_CAPABILITIES: u8 = 0x0C;
pub const SIGNAL_DELAYREPORT: u8 = 0x0D;

pub const MSG_COMMAND: u8 = 0;
pub const MSG_GENERAL_REJECT: u8 = 1;
pub const MSG_ACCEPT: u8 = 2;
pub const MSG_REJECT: u8 = 3;

/// Build the one-byte AVDTP signal header:
/// transaction label (bits 7..4), packet type (bits 3..2), message type
/// (bits 1..0).
pub fn signal_header(label: u8, message_type: u8) -> u8 {
    ((label & 0x0F) << 4) | (message_type & 0x03)
}

/// Returns (transaction label, message type, packet type).
pub fn parse_signal_header(byte: u8) -> (u8, u8, u8) {
    ((byte >> 4) & 0x0F, byte & 0x03, (byte >> 2) & 0x03)
}

/// Build a Discover command.
pub fn discover_command(label: u8) -> Vec<u8> {
    vec![signal_header(label, MSG_COMMAND), SIGNAL_DISCOVER]
}

/// Build a Get Capabilities command for an SEID.
pub fn get_capabilities_command(label: u8, seid: u8) -> Vec<u8> {
    vec![signal_header(label, MSG_COMMAND), SIGNAL_GET_CAPABILITIES, seid << 2]
}

/// One Stream End Point from a Discover response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sep {
    pub seid: u8,
    pub in_use: bool,
    pub media_type: u8,
    pub tsep: u8,
}

impl Sep {
    pub fn kind(&self) -> &'static str {
        match self.tsep {
            0x00 => "Source",
            0x01 => "Sink",
            _ => "reserved",
        }
    }
}

/// Parse a Discover response body (after signal id). Each SEP is 2 bytes:
/// SEID(6) + in-use(1) + reserved, then media type(4) + TSEP(6).
pub fn parse_discover(body: &[u8]) -> Vec<Sep> {
    body.chunks_exact(2)
        .map(|c| Sep {
            seid: c[0] >> 2,
            in_use: c[0] & 0x02 != 0,
            media_type: c[1] >> 4,
            tsep: (c[1] >> 3) & 0x01,
        })
        .collect()
}

/// A parsed AVDTP service capability.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capability {
    pub category: u8,
    pub data: Vec<u8>,
}

pub fn parse_capabilities(body: &[u8]) -> Vec<Capability> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos + 2 <= body.len() {
        let category = body[pos];
        let len = body[pos + 1] as usize;
        if pos + 2 + len > body.len() {
            break;
        }
        out.push(Capability { category, data: body[pos + 2..pos + 2 + len].to_vec() });
        pos += 2 + len;
    }
    out
}

pub fn category_name(category: u8) -> &'static str {
    match category {
        0x01 => "Media Transport",
        0x02 => "Reporting",
        0x03 => "Recovery",
        0x04 => "Content Protection",
        0x05 => "Header Compression",
        0x06 => "Multiplexing",
        0x07 => "Media Codec",
        0x08 => "Delay Reporting",
        _ => "Unknown",
    }
}

/// A decoded media codec capability.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaCodec {
    Sbc(Vec<u8>),
    Aac(Vec<u8>),
    Ldac(Vec<u8>),
    Vendor { vendor_id: u32, codec_id: u16, info: Vec<u8> },
    Unknown { codec_type: u8, data: Vec<u8> },
}

/// Parse a Media Codec capability's data:
/// media type (1 byte), codec type (1 byte), codec data.
pub fn parse_media_codec(data: &[u8]) -> Option<MediaCodec> {
    if data.len() < 2 {
        return None;
    }
    let codec_type = data[1];
    let info = &data[2..];
    Some(match codec_type {
        0x00 => MediaCodec::Sbc(info.to_vec()),
        0x02 => MediaCodec::Aac(info.to_vec()),
        0xFF => {
            // Non-A2DP: vendor id (4 bytes, little endian) + codec id (2)
            if info.len() >= 6 {
                let vendor_id = u32::from_le_bytes([info[0], info[1], info[2], info[3]]);
                let codec_id = u16::from_le_bytes([info[4], info[5]]);
                if vendor_id == 0x0000_012D && codec_id == 0x00AA {
                    MediaCodec::Ldac(info[6..].to_vec())
                } else {
                    MediaCodec::Vendor { vendor_id, codec_id, info: info[6..].to_vec() }
                }
            } else {
                MediaCodec::Unknown { codec_type, data: info.to_vec() }
            }
        }
        _ => MediaCodec::Unknown { codec_type, data: info.to_vec() },
    })
}


/// Build a Set Configuration command for a media codec with one media
/// transport capability and the given codec-specific info (media type and
/// codec type included).
pub fn set_configuration_command(
    label: u8,
    acp_seid: u8,
    int_seid: u8,
    media_type: u8,
    codec_type: u8,
    codec_info: &[u8],
) -> Vec<u8> {
    let mut command = vec![
        signal_header(label, MSG_COMMAND),
        SIGNAL_SET_CONFIGURATION,
        acp_seid << 2,
        int_seid << 2,
        0x01, // Media Transport category
        0x00,
        0x07, // Media Codec category
        (2 + codec_info.len()) as u8,
        media_type,
        codec_type,
    ];
    command.extend_from_slice(codec_info);
    command
}

/// Build an Open command for an SEID.
pub fn open_command(label: u8, seid: u8) -> Vec<u8> {
    vec![signal_header(label, MSG_COMMAND), SIGNAL_OPEN, seid << 2]
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signal_header_fields() {
        let h = signal_header(1, MSG_ACCEPT);
        assert_eq!(h, 0x12);
        assert_eq!(parse_signal_header(h), (1, MSG_ACCEPT, 0));
    }

    #[test]
    fn discover_parse() {
        let seps = parse_discover(&[0x04, 0x08, 0x08, 0x08]);
        assert_eq!(seps.len(), 2);
        assert_eq!(seps[0].seid, 1);
        assert_eq!(seps[0].tsep, 1);
        assert_eq!(seps[1].seid, 2);
    }

    #[test]
    fn ldac_media_codec() {
        let data = [0x00, 0xFF, 0x2D, 0x01, 0x00, 0x00, 0xAA, 0x00, 0x3C, 0x07];
        assert_eq!(parse_media_codec(&data), Some(MediaCodec::Ldac(vec![0x3C, 0x07])));
    }
}


/// Build a Start command for one or more SEIDs.
pub fn start_command(label: u8, seids: &[u8]) -> Vec<u8> {
    let mut command = vec![signal_header(label, MSG_COMMAND), SIGNAL_START];
    for &seid in seids {
        command.push(seid << 2);
    }
    command
}

/// Build a Suspend command for one or more SEIDs.
pub fn suspend_command(label: u8, seids: &[u8]) -> Vec<u8> {
    let mut command = vec![signal_header(label, MSG_COMMAND), SIGNAL_SUSPEND];
    for &seid in seids {
        command.push(seid << 2);
    }
    command
}

/// Build a Close command for one SEID.
pub fn close_command(label: u8, seid: u8) -> Vec<u8> {
    vec![signal_header(label, MSG_COMMAND), SIGNAL_CLOSE, seid << 2]
}
