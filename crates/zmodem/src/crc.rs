//! The two checksums ZMODEM uses: CRC-16/XMODEM for headers and 16-bit subpackets,
//! and the usual reflected CRC-32 for 32-bit frames.

/// Updates CRC-16/XMODEM (polynomial 0x1021, initial state 0) with one byte.
pub fn crc16_raw(mut crc: u16, byte: u8) -> u16 {
    crc ^= u16::from(byte) << 8;
    for _ in 0..8 {
        crc = match crc & 0x8000 != 0 {
            true => (crc << 1) ^ 0x1021,
            false => crc << 1,
        };
    }
    crc
}

/// The CRC-16 value ZMODEM puts after a header or subpacket.
pub fn crc16(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0, |crc, &b| crc16_raw(crc, b))
}

/// Checks bytes that end with the two big-endian CRC-16 bytes.
pub fn check_crc16(bytes: &[u8]) -> bool {
    bytes.iter().fold(0, |crc, &b| crc16_raw(crc, b)) == 0
}

/// Updates the raw CRC-32 state (reflected 0xEDB88320, initial state 0xFFFFFFFF).
pub fn crc32_raw(mut crc: u32, byte: u8) -> u32 {
    crc ^= u32::from(byte);
    for _ in 0..8 {
        crc = match crc & 1 != 0 {
            true => (crc >> 1) ^ 0xedb8_8320,
            false => crc >> 1,
        };
    }
    crc
}

/// The finished CRC-32 value, as sent little-endian.
pub fn crc32(bytes: &[u8]) -> u32 {
    let raw = bytes.iter().fold(0xffff_ffff, |crc, &b| crc32_raw(crc, b));
    !raw
}

/// The residue a raw CRC-32 state reaches after the sent CRC bytes.
pub const CRC32_RESIDUE: u32 = 0xdebb_20e3;

/// Checks bytes that end with the four little-endian CRC-32 bytes.
pub fn check_crc32(bytes: &[u8]) -> bool {
    bytes.iter().fold(0xffff_ffff, |crc, &b| crc32_raw(crc, b)) == CRC32_RESIDUE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_vectors() {
        assert_eq!(crc16(b"123456789"), 0x31c3);
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn sent_checksums_verify_to_zero_or_residue() {
        let some = [0x01, 0, 0, 0, 0x23];
        let crc = crc16(&some);
        let mut with = some.to_vec();
        with.extend([(crc >> 8) as u8, crc as u8]);
        assert!(check_crc16(&with));
        assert_eq!(crc, 0xbe50);

        let crc = crc32(b"hello zmodem");
        let mut with = b"hello zmodem".to_vec();
        with.extend(crc.to_le_bytes());
        assert!(check_crc32(&with));
    }
}
