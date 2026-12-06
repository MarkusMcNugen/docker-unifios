//! Version 5 UUIDs, the kind UniFi Network requires for UOS_UUID. RFC 4122
//! defines them as SHA-1 of a namespace and a name; nothing here relies on
//! SHA-1 resisting collisions.

use sha1::{Digest, Sha1};

/// RFC 4122's DNS namespace, which UOS_UUID's version 5 UUID is made in.
const DNS_NAMESPACE: [u8; 16] = [
    0x6b, 0xa7, 0xb8, 0x10, 0x9d, 0xad, 0x11, 0xd1, 0x80, 0xb4, 0x00, 0xc0, 0x4f, 0xd4, 0x30, 0xc8,
];

/// The version 5 UUID of `name` in the DNS namespace, in its 36-character
/// form.
pub fn v5(name: &[u8]) -> String {
    let mut hasher = Sha1::new();
    hasher.update(DNS_NAMESPACE);
    hasher.update(name);
    let digest = hasher.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = data_encoding::HEXLOWER.encode(&bytes);
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_version_5_uuids() {
        let id = v5(b"name");
        assert_eq!(id.len(), 36);
        assert_eq!(id.as_bytes()[14], b'5');
        assert!(matches!(id.as_bytes()[19], b'8' | b'9' | b'a' | b'b'));
        assert_eq!(v5(b"name"), id);
    }
}
