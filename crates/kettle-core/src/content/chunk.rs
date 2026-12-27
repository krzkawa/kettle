//! Turning a downloaded chunk back into file data.

use super::{DepotKey, decrypt};
use anyhow::{Context, Result, bail};
use lzma_rs::decompress::{Options, UnpackedSize};
use sha1::{Digest, Sha1};
use std::io::{Cursor, Read};

/// Chunks are about 1 MiB. Anything far larger is malformed.
pub const MAX_CHUNK: u32 = 32 * 1024 * 1024;

/// Decrypt, decompress and verify a chunk against the hash in its manifest.
pub fn unpack(data: &[u8], key: &DepotKey, size: u32, sha: &[u8; 20]) -> Result<Vec<u8>> {
    if size > MAX_CHUNK {
        bail!("chunk claims an unreasonable size of {size} bytes");
    }
    let plain = decompress(&decrypt(data, key)?, size as usize)?;
    if !matches(&plain, sha) {
        bail!("downloaded data failed its integrity check");
    }
    Ok(plain)
}

pub fn matches(data: &[u8], sha: &[u8; 20]) -> bool {
    Sha1::digest(data).as_slice() == sha
}

fn decompress(data: &[u8], size: usize) -> Result<Vec<u8>> {
    let limit = size as u64 + 1;
    let mut out = Vec::with_capacity(size);
    if let Some(rest) = data.strip_prefix(b"VSZa") {
        // 4-byte checksum, zstd frame, 15-byte footer.
        let end = rest.len().checked_sub(15).context("short zstd chunk")?;
        let body = rest.get(4..end).context("short zstd chunk")?;
        zstd::Decoder::new(body)?
            .take(limit)
            .read_to_end(&mut out)?;
    } else if let Some(rest) = data.strip_prefix(b"VZa") {
        // 4-byte checksum, LZMA properties and stream, 10-byte footer.
        let end = rest.len().checked_sub(10).context("short LZMA chunk")?;
        let mut body = rest.get(4..end).context("short LZMA chunk")?;
        let options = Options {
            unpacked_size: UnpackedSize::UseProvided(Some(size as u64)),
            ..Default::default()
        };
        lzma_rs::lzma_decompress_with_options(&mut body, &mut out, &options)
            .map_err(|e| anyhow::anyhow!("bad LZMA chunk: {e:?}"))?;
    } else if data.starts_with(b"PK\x03\x04") {
        zip::ZipArchive::new(Cursor::new(data))?
            .by_index(0)?
            .take(limit)
            .read_to_end(&mut out)?;
    } else {
        bail!("chunk uses an unknown compression format");
    }
    if out.len() != size {
        bail!("chunk unpacked to {} bytes instead of {size}", out.len());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::encrypt;
    use std::io::Write;

    const KEY: DepotKey = [9; 32];

    fn sha(data: &[u8]) -> [u8; 20] {
        Sha1::digest(data).into()
    }

    fn zstd_chunk(data: &[u8]) -> Vec<u8> {
        let mut out = b"VSZa\0\0\0\0".to_vec();
        out.extend(zstd::encode_all(data, 3).unwrap());
        out.extend([0; 15]);
        encrypt(&out, &KEY)
    }

    #[test]
    fn unpacks_every_format() {
        let data = b"tea ".repeat(5000);
        let size = data.len() as u32;

        assert_eq!(
            unpack(&zstd_chunk(&data), &KEY, size, &sha(&data)).unwrap(),
            data
        );

        let mut lzma = Vec::new();
        lzma_rs::lzma_compress(&mut &data[..], &mut lzma).unwrap();
        let mut vz = b"VZa\0\0\0\0".to_vec();
        vz.extend(&lzma[..5]);
        vz.extend(&lzma[13..]); // the format leaves out the size field
        vz.extend([0; 10]);
        assert_eq!(
            unpack(&encrypt(&vz, &KEY), &KEY, size, &sha(&data)).unwrap(),
            data
        );

        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("z", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&data).unwrap();
        let zip = zip.finish().unwrap().into_inner();
        assert_eq!(
            unpack(&encrypt(&zip, &KEY), &KEY, size, &sha(&data)).unwrap(),
            data
        );
    }

    #[test]
    fn rejects_tampered_wrong_sized_and_garbage_chunks() {
        let data = vec![1u8; 100];
        let good = zstd_chunk(&data);
        assert!(unpack(&good, &KEY, 100, &[0; 20]).is_err());
        assert!(unpack(&good, &KEY, 99, &sha(&data)).is_err());
        assert!(unpack(&good, &[1; 32], 100, &sha(&data)).is_err());
        assert!(unpack(&good, &KEY, u32::MAX, &sha(&data)).is_err());
        assert!(unpack(b"short", &KEY, 5, &sha(&data)).is_err());
        assert!(unpack(&encrypt(b"VSZa", &KEY), &KEY, 5, &sha(&data)).is_err());
        assert!(unpack(&encrypt(b"VZa", &KEY), &KEY, 5, &sha(&data)).is_err());
    }
}
