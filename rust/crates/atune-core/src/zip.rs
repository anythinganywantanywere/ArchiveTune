//! Minimal ZIP reader (stored + deflate) — enough for `.arch` module
//! packages and backup archives. No `zip` crate in the local registry
//! cache, so this reads the central directory directly.
//!
//! Deliberately small: no ZIP64, no encryption, no multi-disk archives.
//! CRC32 is verified on every read (table-driven, standard polynomial).

use std::io::Read;

use crate::{AtuneError, Result};

const EOCD_SIG: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
const CENTRAL_SIG: [u8; 4] = [0x50, 0x4b, 0x01, 0x02];
const LOCAL_SIG: [u8; 4] = [0x50, 0x4b, 0x03, 0x04];

fn crc32(data: &[u8]) -> u32 {
    // Table built once per call is wasteful; the table is small and the
    // archives here are small. Correctness first.
    let mut table = [0u32; 256];
    for (i, entry) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *entry = c;
    }
    let mut crc: u32 = 0xffff_ffff;
    for &b in data {
        // Index is masked to 0..=255, so `.get` always hits.
        let entry = table
            .get(((crc ^ u32::from(b)) & 0xff) as usize)
            .copied()
            .unwrap_or(0);
        crc = entry ^ (crc >> 8);
    }
    !crc
}

#[derive(Debug, Clone)]
pub struct ZipEntry {
    pub name: String,
    pub method: u16,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub crc32: u32,
    pub local_header_offset: u64,
}

pub struct ZipArchive<'a> {
    data: &'a [u8],
    pub entries: Vec<ZipEntry>,
}

fn u16le(b: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*b.get(off)?, *b.get(off + 1)?]))
}

fn u32le(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes([
        *b.get(off)?,
        *b.get(off + 1)?,
        *b.get(off + 2)?,
        *b.get(off + 3)?,
    ]))
}

fn parse_err(msg: &str) -> AtuneError {
    AtuneError::Parse {
        context: "zip",
        message: msg.to_string(),
    }
}

impl<'a> ZipArchive<'a> {
    /// Parse the central directory of `data`.
    ///
    /// # Errors
    /// Returns `AtuneError::Parse` on a malformed archive or ZIP64.
    pub fn open(data: &'a [u8]) -> Result<Self> {
        let eocd = find_eocd(data).ok_or_else(|| parse_err("no end-of-central-directory"))?;
        let total = u16le(data, eocd + 10).ok_or_else(|| parse_err("truncated EOCD"))? as usize;
        let cd_offset = u32le(data, eocd + 16).ok_or_else(|| parse_err("truncated EOCD"))? as usize;
        let cd_size = u32le(data, eocd + 12).ok_or_else(|| parse_err("truncated EOCD"))? as usize;
        if total == 0xffff || cd_offset == 0xffff_ffff || cd_size == 0xffff_ffff {
            return Err(parse_err("ZIP64 archives are not supported"));
        }
        let mut entries = Vec::with_capacity(total);
        let mut off = cd_offset;
        for _ in 0..total {
            if data.get(off..off + 4) != Some(&CENTRAL_SIG) {
                return Err(parse_err("bad central directory signature"));
            }
            let method = u16le(data, off + 10).ok_or_else(|| parse_err("truncated entry"))?;
            let crc = u32le(data, off + 16).ok_or_else(|| parse_err("truncated entry"))?;
            let comp = u32le(data, off + 20).ok_or_else(|| parse_err("truncated entry"))? as u64;
            let uncomp = u32le(data, off + 24).ok_or_else(|| parse_err("truncated entry"))? as u64;
            let name_len =
                u16le(data, off + 28).ok_or_else(|| parse_err("truncated entry"))? as usize;
            let extra_len =
                u16le(data, off + 30).ok_or_else(|| parse_err("truncated entry"))? as usize;
            let comment_len =
                u16le(data, off + 32).ok_or_else(|| parse_err("truncated entry"))? as usize;
            let local_off =
                u32le(data, off + 42).ok_or_else(|| parse_err("truncated entry"))? as u64;
            let name_bytes = data
                .get(off + 46..off + 46 + name_len)
                .ok_or_else(|| parse_err("truncated entry name"))?;
            let name = String::from_utf8_lossy(name_bytes).into_owned();
            entries.push(ZipEntry {
                name,
                method,
                compressed_size: comp,
                uncompressed_size: uncomp,
                crc32: crc,
                local_header_offset: local_off,
            });
            off += 46 + name_len + extra_len + comment_len;
        }
        Ok(Self { data, entries })
    }

    pub fn names(&self) -> Vec<&str> {
        self.entries.iter().map(|e| e.name.as_str()).collect()
    }

    pub fn get(&self, name: &str) -> Option<&ZipEntry> {
        self.entries.iter().find(|e| e.name == name)
    }

    /// Read and decompress one entry, verifying size and CRC32.
    ///
    /// # Errors
    /// Returns `AtuneError::Parse` on unknown names, unsupported
    /// compression, truncated data, or CRC mismatch.
    pub fn read(&self, name: &str) -> Result<Vec<u8>> {
        let entry = self
            .get(name)
            .ok_or_else(|| parse_err(&format!("entry not found: {name}")))?;
        let off = entry.local_header_offset as usize;
        if self.data.get(off..off + 4) != Some(&LOCAL_SIG) {
            return Err(parse_err("bad local header signature"));
        }
        let name_len = u16le(self.data, off + 26).ok_or_else(|| parse_err("truncated local"))?;
        let extra_len = u16le(self.data, off + 28).ok_or_else(|| parse_err("truncated local"))?;
        let start = off + 30 + name_len as usize + extra_len as usize;
        let end = start
            .checked_add(entry.compressed_size as usize)
            .ok_or_else(|| parse_err("entry size overflow"))?;
        let raw = self
            .data
            .get(start..end)
            .ok_or_else(|| parse_err("truncated entry data"))?;
        let out = match entry.method {
            0 => raw.to_vec(),
            8 => {
                let mut decoder = flate2::read::DeflateDecoder::new(raw);
                let mut buf = Vec::with_capacity(entry.uncompressed_size as usize);
                decoder
                    .read_to_end(&mut buf)
                    .map_err(|e| parse_err(&e.to_string()))?;
                buf
            }
            m => return Err(parse_err(&format!("unsupported compression method {m}"))),
        };
        if out.len() as u64 != entry.uncompressed_size {
            return Err(parse_err(&format!("size mismatch for {name}")));
        }
        if crc32(&out) != entry.crc32 {
            return Err(parse_err(&format!("CRC32 mismatch for {name}")));
        }
        Ok(out)
    }
}

fn find_eocd(data: &[u8]) -> Option<usize> {
    if data.len() < 22 {
        return None;
    }
    let start = data.len().saturating_sub(65_535 + 22);
    let mut i = data.len() - 22;
    loop {
        if data.get(i..i + 4) == Some(&EOCD_SIG) {
            return Some(i);
        }
        if i == start {
            return None;
        }
        i -= 1;
    }
}
