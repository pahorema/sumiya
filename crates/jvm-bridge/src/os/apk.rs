//! Android checks the signature. Require a whole-file signing scheme so the system
//! cannot fall back to checking only individual entries of the ZIP file.

const MAGIC: &[u8] = b"APK Sig Block 42";
const V2: u32 = 0x7109_871a;
const V3: u32 = 0xf053_68c0;

pub(super) fn is_signed_whole(apk: &[u8]) -> bool {
    signing_pairs(apk).is_some_and(|mut pairs| {
        while let Some((size, rest)) = pairs.split_first_chunk::<8>() {
            let Ok(size) = usize::try_from(u64::from_le_bytes(*size)) else {
                return false;
            };
            let Some((entry, next)) = rest.split_at_checked(size) else {
                return false;
            };
            let Some((id, value)) = entry.split_first_chunk::<4>() else {
                return false;
            };
            if matches!(u32::from_le_bytes(*id), V2 | V3) && !value.is_empty() {
                return true;
            }
            pairs = next;
        }
        false
    })
}

fn signing_pairs(apk: &[u8]) -> Option<&[u8]> {
    // As on Android, the ZIP comment has to end at the end of the file.
    let last = apk.len().checked_sub(22)?;
    let end = (last.saturating_sub(u16::MAX as usize)..=last)
        .rev()
        .find(|&at| {
            &apk[at..at + 4] == b"PK\x05\x06"
                && u16::from_le_bytes([apk[at + 20], apk[at + 21]]) as usize == last - at
        })?;
    let directory = u32::from_le_bytes(apk[end + 16..end + 20].try_into().ok()?) as usize;
    let length = u32::from_le_bytes(apk[end + 12..end + 16].try_into().ok()?) as usize;
    if directory.checked_add(length)? != end {
        return None;
    }
    let before = apk[..directory].strip_suffix(MAGIC)?;
    let (body, footer) = before.split_last_chunk::<8>()?;
    let size = usize::try_from(u64::from_le_bytes(*footer)).ok()?;
    let start = directory.checked_sub(size)?.checked_sub(8)?;
    body.get(start..)?.strip_prefix(footer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(id: u32) -> Vec<u8> {
        let mut bytes = 37u64.to_le_bytes().to_vec();
        bytes.extend(5u64.to_le_bytes());
        bytes.extend(id.to_le_bytes());
        bytes.push(1);
        bytes.extend(37u64.to_le_bytes());
        bytes.extend(MAGIC);
        let directory = bytes.len() as u32;
        bytes.extend(b"PK\x05\x06");
        bytes.extend([0; 12]);
        bytes.extend(directory.to_le_bytes());
        bytes.extend([0; 2]);
        bytes
    }

    #[test]
    fn the_block_marker_alone_is_not_a_whole_file_signature() {
        assert!(!is_signed_whole(&package(0)));
        for scheme in [V2, V3] {
            let mut apk = package(scheme);
            assert!(is_signed_whole(&apk));
            apk[8..16].copy_from_slice(&u64::MAX.to_le_bytes());
            assert!(!is_signed_whole(&apk));
        }
        let mut apk = package(V2);
        apk[0] = 9;
        assert!(!is_signed_whole(&apk));
    }
}
