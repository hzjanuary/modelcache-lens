//! Bounded, conservative GGUF eligibility check (not a model decoder).
//! Format: https://github.com/ggml-org/ggml/blob/master/docs/gguf.md
//! Split keys: https://github.com/ggml-org/llama.cpp/blob/master/common/common.h
use super::Result;
use sha2::{Digest, Sha256};
use std::{collections::HashSet, io::Read};

const MAX_HEADER_BYTES: u64 = 128 * 1024 * 1024;
const MAX_METADATA: u64 = 65_536;
const MAX_TENSORS: u64 = 100_000;
const MAX_ARRAY_ITEMS: u64 = 2_000_000;
const MAX_NAME_BYTES: u64 = 1024;

struct Header<'a, R> {
    reader: &'a mut R,
    digest: &'a mut Sha256,
    consumed: u64,
    limit: u64,
}

impl<R: Read> Header<'_, R> {
    fn read(&mut self, bytes: &mut [u8]) -> Result<()> {
        self.consumed = self
            .consumed
            .checked_add(bytes.len() as u64)
            .filter(|&n| n <= self.limit)
            .ok_or("GGUF header is truncated or exceeds safety bounds.")?;
        self.reader
            .read_exact(bytes)
            .map_err(|_| "GGUF header is truncated or unreadable.")?;
        self.digest.update(bytes);
        Ok(())
    }
    fn fixed<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut bytes = [0; N];
        self.read(&mut bytes)?;
        Ok(bytes)
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.fixed()?))
    }
    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.fixed()?))
    }
    fn skip(&mut self, mut len: u64) -> Result<()> {
        if len > self.limit.saturating_sub(self.consumed) {
            return Err("GGUF value is truncated or exceeds safety bounds.".into());
        }
        let mut buf = [0u8; 8192];
        while len > 0 {
            let n = len.min(buf.len() as u64) as usize;
            self.read(&mut buf[..n])?;
            len -= n as u64;
        }
        Ok(())
    }
    fn name(&mut self) -> Result<String> {
        let len = self.u64()?;
        if len == 0 || len > MAX_NAME_BYTES {
            return Err("GGUF name is empty or exceeds safety bounds.".into());
        }
        let mut bytes = vec![0; len as usize];
        self.read(&mut bytes)?;
        if !bytes.iter().all(|&b| b.is_ascii_graphic()) {
            return Err("GGUF name must be unambiguous printable ASCII.".into());
        }
        String::from_utf8(bytes).map_err(|_| "Invalid GGUF name.".into())
    }
    fn boolean(&mut self) -> Result<()> {
        if self.fixed::<1>()?[0] > 1 {
            Err("Invalid GGUF boolean.".into())
        } else {
            Ok(())
        }
    }
    fn value(&mut self, ty: u32) -> Result<()> {
        match ty {
            7 => self.boolean(),
            8 => {
                let n = self.u64()?;
                self.skip(n)
            }
            9 => {
                let element = self.u32()?;
                let n = self.u64()?;
                if n > MAX_ARRAY_ITEMS || element == 9 {
                    return Err("Nested or oversized GGUF metadata array is unsupported.".into());
                }
                if matches!(element, 7 | 8) {
                    for _ in 0..n {
                        self.value(element)?;
                    }
                    Ok(())
                } else {
                    let width = scalar_width(element)?;
                    self.skip(n.checked_mul(width).ok_or("GGUF array length overflow.")?)
                }
            }
            _ => self.skip(scalar_width(ty)?),
        }
    }
}

fn scalar_width(ty: u32) -> Result<u64> {
    match ty {
        0 | 1 => Ok(1),
        2 | 3 => Ok(2),
        4..=6 => Ok(4),
        10..=12 => Ok(8),
        _ => Err("Unknown GGUF metadata value type.".into()),
    }
}

/// Read and hash the same header bytes, then return the exact byte count to
/// continue streaming the remainder into the same digest. No unbounded
/// allocation, recursive arrays, model loading, or arbitrary dependencies inferred.
pub(super) fn validate<R: Read>(reader: &mut R, digest: &mut Sha256, file_len: u64) -> Result<u64> {
    let mut h = Header {
        reader,
        digest,
        consumed: 0,
        limit: file_len.min(MAX_HEADER_BYTES),
    };
    if h.fixed::<4>()? != *b"GGUF" || !matches!(h.u32()?, 2 | 3) {
        return Err("Unsupported GGUF version or byte order; only little-endian v2/v3.".into());
    }
    let tensors = h.u64()?;
    let metadata = h.u64()?;
    if tensors == 0 || tensors > MAX_TENSORS || metadata > MAX_METADATA {
        return Err("GGUF tensor or metadata count is outside safety bounds.".into());
    }
    let mut keys = HashSet::new();
    let mut alignment = 32u64;
    for _ in 0..metadata {
        let key = h.name()?;
        if !key.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        }) {
            return Err("Malformed GGUF metadata key.".into());
        }
        if key == "split" || key.starts_with("split.") {
            return Err("GGUF split metadata detected; sharded models are ineligible.".into());
        }
        let ty = h.u32()?;
        if key == "general.alignment" {
            if ty != 4 {
                return Err("Invalid GGUF alignment metadata.".into());
            }
            alignment = u64::from(h.u32()?);
            if !(8..=4096).contains(&alignment) || !alignment.is_multiple_of(8) {
                return Err("GGUF alignment is outside safety bounds.".into());
            }
        } else {
            h.value(ty)?;
        }
        if !keys.insert(key) {
            return Err("Duplicate GGUF metadata key.".into());
        }
    }

    // Check descriptor boundaries and the existence of tensor storage. This
    // does not decode or claim to validate the contents of quantized tensors.
    let mut names = HashSet::new();
    let mut extents = Vec::new();
    for _ in 0..tensors {
        let name = h.name()?;
        if name.len() > 64 || !names.insert(name) {
            return Err("Oversized or duplicate GGUF tensor name.".into());
        }
        let dims = h.u32()?;
        if !(1..=4).contains(&dims) {
            return Err("Invalid GGUF tensor dimensions.".into());
        }
        let mut elements = 1u64;
        for _ in 0..dims {
            let n = h.u64()?;
            if n == 0 {
                return Err("Empty GGUF tensor.".into());
            }
            elements = elements
                .checked_mul(n)
                .ok_or("GGUF tensor dimensions overflow.")?;
        }
        // Scalar widths and conservative one-byte minimum for recognized
        // quantized encodings. Future/reserved type IDs fail closed.
        let min_bytes = match h.u32()? {
            0 | 26 => elements.checked_mul(4),
            1 | 25 | 30 => elements.checked_mul(2),
            24 | 43 => Some(elements),
            27 | 28 => elements.checked_mul(8),
            2 | 3 | 6..=23 | 29 | 34 | 35 | 39..=42 => Some(1),
            _ => return Err("Unsupported GGUF tensor type.".into()),
        }
        .ok_or("GGUF tensor size overflow.")?;
        let offset = h.u64()?;
        if !offset.is_multiple_of(alignment) {
            return Err("Misaligned GGUF tensor offset.".into());
        }
        extents.push((offset, min_bytes));
    }
    let padding = (alignment - h.consumed % alignment) % alignment;
    let mut pad = [0; 4096];
    h.read(&mut pad[..padding as usize])?;
    if pad[..padding as usize].iter().any(|&byte| byte != 0) {
        return Err("Invalid GGUF header padding.".into());
    }
    let data_len = file_len
        .checked_sub(h.consumed)
        .ok_or("Truncated GGUF tensor storage.")?;
    extents.sort_unstable();
    let mut previous_end = 0;
    for (offset, min_bytes) in extents {
        let end = offset
            .checked_add(min_bytes)
            .filter(|&n| n <= data_len)
            .ok_or("Truncated GGUF tensor storage.")?;
        if offset < previous_end {
            return Err("Overlapping GGUF tensor storage.".into());
        }
        previous_end = end;
    }
    Ok(h.consumed)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(metadata: &[(&str, u32, &[u8])]) -> Vec<u8> {
        let mut bytes = b"GGUF".to_vec();
        bytes.extend(3u32.to_le_bytes());
        bytes.extend(1u64.to_le_bytes());
        bytes.extend((metadata.len() as u64).to_le_bytes());
        for (key, ty, value) in metadata {
            bytes.extend((key.len() as u64).to_le_bytes());
            bytes.extend(key.as_bytes());
            bytes.extend(ty.to_le_bytes());
            bytes.extend_from_slice(value);
        }
        bytes.extend(14u64.to_le_bytes());
        bytes.extend(b"fixture.tensor");
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(1u64.to_le_bytes());
        bytes.extend(0u32.to_le_bytes());
        bytes.extend(0u64.to_le_bytes());
        bytes.resize(bytes.len().div_ceil(32) * 32, 0);
        bytes.extend(0f32.to_le_bytes());
        bytes
    }
    fn check(mut bytes: &[u8]) -> Result<u64> {
        let len = bytes.len() as u64;
        validate(&mut bytes, &mut Sha256::new(), len)
    }
    #[test]
    fn valid_minimal_and_string_array() {
        let mut value = 8u32.to_le_bytes().to_vec();
        value.extend(2u64.to_le_bytes());
        value.extend(1u64.to_le_bytes());
        value.push(b'a');
        value.extend(2u64.to_le_bytes());
        value.extend(b"bc");
        assert!(check(&fixture(&[])).is_ok());
        let mut v2 = fixture(&[]);
        v2[4] = 2;
        assert!(check(&v2).is_ok());
        assert!(check(&fixture(&[("tokenizer.ggml.tokens", 9, &value)])).is_ok());
    }
    #[test]
    fn split_keys_rejected_independently_of_filename() {
        for key in [
            "split.no",
            "split.count",
            "split.tensors.count",
            "split.other",
        ] {
            assert!(check(&fixture(&[(key, 2, &1u16.to_le_bytes())]))
                .unwrap_err()
                .contains("split metadata"));
        }
    }
    #[test]
    fn rejects_invalid_version_and_truncation() {
        let mut bytes = fixture(&[]);
        bytes[4] = 4;
        assert!(check(&bytes).is_err());
        let bytes = fixture(&[]);
        let mut bad_padding = bytes.clone();
        bad_padding[71] = 1;
        assert!(check(&bad_padding).is_err());
        for cutoff in [0, 4, 23, 60, bytes.len() - 1] {
            assert!(check(&bytes[..cutoff]).is_err());
        }
        assert!(check(b"not GGUF").is_err());
    }
    #[test]
    fn rejects_oversized_and_ambiguous_metadata() {
        assert!(check(&fixture(&[("general.name", 8, &u64::MAX.to_le_bytes())])).is_err());
        assert!(check(&fixture(&[("general.name", 100, &[])])).is_err());
        assert!(check(&fixture(&[("general.name", 7, &[2])])).is_err());
        assert!(check(&fixture(&[("Split.Count", 2, &[1, 0])])).is_err());
        assert!(check(&fixture(&[
            ("general.name", 0, &[1]),
            ("general.name", 0, &[2])
        ]))
        .is_err());
        assert!(check(&fixture(&[("general.alignment", 4, &0u32.to_le_bytes())])).is_err());
        let mut nested = 9u32.to_le_bytes().to_vec();
        nested.extend(1u64.to_le_bytes());
        assert!(check(&fixture(&[("general.array", 9, &nested)])).is_err());
        let declared = fixture(&[("general.name", 8, &MAX_HEADER_BYTES.to_le_bytes())]);
        assert!(validate(
            &mut declared.as_slice(),
            &mut Sha256::new(),
            MAX_HEADER_BYTES + 100
        )
        .unwrap_err()
        .contains("bounds"));
        let mut array = 4u32.to_le_bytes().to_vec();
        array.extend((MAX_ARRAY_ITEMS + 1).to_le_bytes());
        assert!(check(&fixture(&[("general.array", 9, &array)])).is_err());
        let mut header = fixture(&[]);
        header[16..24].copy_from_slice(&(MAX_METADATA + 1).to_le_bytes());
        assert!(check(&header).is_err());
    }
}
