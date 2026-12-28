//! Compact versioned little-endian binary cache with CRC32 integrity checking
//! and atomic temp-file replacement. Used for hot local caches only:
//!   - `official-v2.bin` / `community-v2.bin` (named server catalogs)
//!   - `verified-v2.bin` (consolidated Windows USN file revision index)
//!   - `font-cache-v1.bin` (launcher's own rasterized Arial DirectWrite atlases)
//!
//! Never stores extracted DayZ artwork. Tiny user preferences remain JSON.
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

const HEADER_LEN: usize = 16; // 8-byte magic + u32 version + u32 crc32

/// IEEE 802.3 CRC-32 lookup table (0xEDB88320 reflected polynomial).
const CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u32;
        let mut j = 0;
        while j < 8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
            j += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in bytes {
        crc = CRC_TABLE[((crc as u8) ^ b) as usize] ^ (crc >> 8);
    }
    !crc
}

pub struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    pub fn with_capacity(cap: usize) -> Self {
        Self {
            buf: Vec::with_capacity(cap),
        }
    }

    #[inline]
    pub fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    #[inline]
    pub fn u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    #[inline]
    pub fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    #[inline]
    pub fn i64(&mut self, v: i64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    #[inline]
    pub fn u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    #[inline]
    pub fn f32(&mut self, v: f32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    #[inline]
    pub fn bytes(&mut self, b: &[u8]) {
        self.u32(b.len() as u32);
        self.buf.extend_from_slice(b);
    }

    #[inline]
    pub fn raw(&mut self, b: &[u8]) {
        self.buf.extend_from_slice(b);
    }

    #[inline]
    pub fn str(&mut self, s: &str) {
        self.bytes(s.as_bytes());
    }

    pub fn opt_u32(&mut self, v: Option<u32>) {
        match v {
            Some(n) => {
                self.u8(1);
                self.u32(n);
            }
            None => self.u8(0),
        }
    }

    pub fn opt_str(&mut self, s: Option<&str>) {
        match s {
            Some(v) => {
                self.u8(1);
                self.str(v);
            }
            None => self.u8(0),
        }
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.buf
    }
}

pub struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    #[cfg(test)]
    #[inline]
    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    #[inline]
    pub fn raw(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(len)?;
        let slice = self.data.get(self.pos..end)?;
        self.pos = end;
        Some(slice)
    }

    #[inline]
    pub fn u8(&mut self) -> Option<u8> {
        Some(self.raw(1)?[0])
    }

    #[inline]
    pub fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.raw(2)?.try_into().ok()?))
    }

    #[inline]
    pub fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.raw(4)?.try_into().ok()?))
    }

    #[inline]
    pub fn i64(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.raw(8)?.try_into().ok()?))
    }

    #[inline]
    pub fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.raw(8)?.try_into().ok()?))
    }

    #[inline]
    pub fn f32(&mut self) -> Option<f32> {
        Some(f32::from_le_bytes(self.raw(4)?.try_into().ok()?))
    }

    #[inline]
    pub fn bytes(&mut self) -> Option<&'a [u8]> {
        let len = self.u32()? as usize;
        self.raw(len)
    }

    #[inline]
    pub fn str(&mut self) -> Option<String> {
        let b = self.bytes()?;
        std::str::from_utf8(b).ok().map(str::to_owned)
    }

    pub fn opt_u32(&mut self) -> Option<Option<u32>> {
        match self.u8()? {
            0 => Some(None),
            1 => Some(Some(self.u32()?)),
            _ => None,
        }
    }

    pub fn opt_str(&mut self) -> Option<Option<String>> {
        match self.u8()? {
            0 => Some(None),
            1 => Some(Some(self.str()?)),
            _ => None,
        }
    }
}

pub fn save(path: &Path, magic: &[u8; 8], version: u32, payload: &[u8]) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing parent dir"))?;
    fs::create_dir_all(dir)?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let sum = crc32(payload);
    {
        let mut f = fs::File::create(&tmp)?;
        let mut header = [0u8; HEADER_LEN];
        header[0..8].copy_from_slice(magic);
        header[8..12].copy_from_slice(&version.to_le_bytes());
        header[12..16].copy_from_slice(&sum.to_le_bytes());
        f.write_all(&header)?;
        f.write_all(payload)?;
    }
    fs::rename(&tmp, path)
}

pub fn load(path: &Path, magic: &[u8; 8], version: u32, max_bytes: u64) -> Option<Vec<u8>> {
    let meta = fs::metadata(path).ok()?;
    if meta.len() < HEADER_LEN as u64 || meta.len() > max_bytes {
        return None;
    }
    let mut bytes = fs::read(path).ok()?;
    if bytes.len() < HEADER_LEN || &bytes[0..8] != magic {
        return None;
    }
    let v = u32::from_le_bytes(bytes[8..12].try_into().ok()?);
    let expected = u32::from_le_bytes(bytes[12..16].try_into().ok()?);
    if v != version {
        return None;
    }
    let payload = &bytes[HEADER_LEN..];
    if crc32(payload) != expected {
        return None;
    }
    Some(bytes.split_off(HEADER_LEN))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_corruption_detection() {
        let path = std::env::temp_dir().join(format!("dayz-bincache-{}.bin", std::process::id()));
        let magic = b"DZTEST01";
        let mut w = Writer::with_capacity(64);
        w.u32(42);
        w.u64(0x1234_5678_9abc_def0);
        w.str("Chernarusplus");
        w.opt_u32(Some(99));
        w.opt_str(None);
        let payload = w.into_bytes();
        save(&path, magic, 1, &payload).unwrap();

        let loaded = load(&path, magic, 1, 1024).unwrap();
        let mut r = Reader::new(&loaded);
        assert_eq!(r.u32(), Some(42));
        assert_eq!(r.u64(), Some(0x1234_5678_9abc_def0));
        assert_eq!(r.str().as_deref(), Some("Chernarusplus"));
        assert_eq!(r.opt_u32(), Some(Some(99)));
        assert_eq!(r.opt_str(), Some(None));
        assert_eq!(r.remaining(), 0);

        // Wrong version or flipped bit must be rejected.
        assert!(load(&path, magic, 2, 1024).is_none());
        let mut raw = fs::read(&path).unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 1;
        fs::write(&path, raw).unwrap();
        assert!(load(&path, magic, 1, 1024).is_none());
        let _ = fs::remove_file(path);
    }
}
