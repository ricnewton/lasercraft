//! Additive offline CRC-16/ARC inspection for PROTO-001 envelope matches.
//!
//! This module has no transport or device I/O. CRC matches are observations
//! over synthetic or caller-supplied bytes, not authenticity or safety claims.

use crate::envelope::{self, EnvelopeStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrcStatus {
    Match,
    Mismatch,
    NotAttempted,
}

/// The two independent CRC comparisons; no combined packet-validity result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChecksumInspection {
    pub body_crc_status: CrcStatus,
    pub header_crc_status: CrcStatus,
}

/// Inspect body and header CRC-16/ARC values after independently checking the
/// input with PROTO-001. Inputs that do not have an exact matched envelope are
/// never indexed for CRC fields.
pub fn inspect(input: &[u8]) -> ChecksumInspection {
    if envelope::inspect(input).envelope_status != EnvelopeStatus::Match {
        return ChecksumInspection {
            body_crc_status: CrcStatus::NotAttempted,
            header_crc_status: CrcStatus::NotAttempted,
        };
    }

    let observed_body_crc = u16::from_be_bytes([input[6], input[7]]);
    let observed_header_crc = u16::from_be_bytes([input[8], input[9]]);
    ChecksumInspection {
        body_crc_status: compare_crc(observed_body_crc, &input[envelope::PREFIX_BYTES..]),
        header_crc_status: compare_crc(observed_header_crc, &input[..8]),
    }
}

fn compare_crc(observed: u16, bytes: &[u8]) -> CrcStatus {
    if crc16_arc(bytes) == observed {
        CrcStatus::Match
    } else {
        CrcStatus::Mismatch
    }
}

pub fn crc16_arc(bytes: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &byte in bytes {
        crc ^= u16::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xA001
            } else {
                crc >> 1
            };
        }
    }
    crc
}

#[cfg(test)]
mod tests {
    use super::crc16_arc;

    #[test]
    fn crc16_arc_standard_check_values() {
        assert_eq!(crc16_arc(b"123456789"), 0xBB3D);
        assert_eq!(crc16_arc(b""), 0x0000);
    }
}
