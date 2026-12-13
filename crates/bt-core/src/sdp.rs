//! Minimal SDP client PDUs (Bluetooth Core, Vol. 3, Part B).
//!
//! Used to confirm that a remote device advertises the A2DP Sink service
//! (UUID 0x110B). Only the Service Search request/response is implemented;
//! attribute extraction will come with the AVDTP milestone.

pub const SDP_PSM: u16 = 0x0001;

pub const SDP_SERVICE_SEARCH_REQUEST: u8 = 0x02;
pub const SDP_SERVICE_SEARCH_RESPONSE: u8 = 0x03;

/// UUID of the A2DP Sink service.
pub const UUID_A2DP_SINK: u16 = 0x110B;
/// UUID of the A2DP Source service.
pub const UUID_A2DP_SOURCE: u16 = 0x110A;

fn pdu_header(pdu_id: u8, transaction_id: u16, param_len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + param_len);
    out.push(pdu_id);
    out.extend_from_slice(&transaction_id.to_be_bytes());
    out.extend_from_slice(&(param_len as u16).to_be_bytes());
    out
}

/// Build a Service Search Request for one 16-bit UUID.
///
/// Search pattern is a data element sequence (0x35) holding one UUID16
/// (0x19) element; `MaximumServiceRecordCount` and the one-byte
/// continuation state follow.
pub fn service_search_request(transaction_id: u16, uuid: u16, max_records: u16) -> Vec<u8> {
    let mut params = Vec::with_capacity(8);
    params.extend_from_slice(&[0x35, 0x03, 0x19]);
    params.extend_from_slice(&uuid.to_be_bytes());
    params.extend_from_slice(&max_records.to_be_bytes());
    params.push(0x00); // continuation state
    let mut pdu = pdu_header(SDP_SERVICE_SEARCH_REQUEST, transaction_id, params.len());
    pdu.extend_from_slice(&params);
    pdu
}

/// Parsed Service Search Response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceSearchResponse {
    pub transaction_id: u16,
    pub total_records: u16,
    pub current_records: u16,
    pub handles: Vec<u32>,
}

pub fn parse_service_search_response(pdu: &[u8]) -> Option<ServiceSearchResponse> {
    if pdu.len() < 7 || pdu[0] != SDP_SERVICE_SEARCH_RESPONSE {
        return None;
    }
    let transaction_id = u16::from_be_bytes([pdu[1], pdu[2]]);
    let param_len = u16::from_be_bytes([pdu[3], pdu[4]]) as usize;
    let params = pdu.get(5..5 + param_len)?;
    if params.len() < 5 {
        return None;
    }
    let total_records = u16::from_be_bytes([params[0], params[1]]);
    let current_records = u16::from_be_bytes([params[2], params[3]]);
    let mut handles = Vec::new();
    let mut pos = 4;
    for _ in 0..current_records {
        let bytes = params.get(pos..pos + 4)?;
        handles.push(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]));
        pos += 4;
    }
    Some(ServiceSearchResponse { transaction_id, total_records, current_records, handles })
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_layout() {
        let pdu = service_search_request(1, UUID_A2DP_SINK, 1);
        assert_eq!(pdu[0], SDP_SERVICE_SEARCH_REQUEST);
        assert_eq!(&pdu[1..3], &[0x00, 0x01]);
        // 0x35 0x03 0x19 0x11 0x0B, max records, continuation
        assert_eq!(&pdu[5..], &[0x35, 0x03, 0x19, 0x11, 0x0B, 0x00, 0x01, 0x00]);
    }

    #[test]
    fn parse_search_response() {
        let pdu = [0x03, 0x00, 0x01, 0x00, 0x09, 0x00, 0x01, 0x00, 0x01, 0x00,
                   0x01, 0x00, 0x01, 0x00];
        let parsed = parse_service_search_response(&pdu).unwrap();
        assert_eq!(parsed.total_records, 1);
        assert_eq!(parsed.handles, vec![0x00010001]);
    }
}
