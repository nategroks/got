//! FastCDC (v2020) content-defined chunking.
//!
//! Cut points are a pure, deterministic function of the input bytes and the
//! (min, avg, max) parameters — the property the determinism proptest pins
//! down. We pin the **v2020** module explicitly (see `CLAUDE.md`) so boundaries
//! stay reproducible forever.

use std::io::Read;

use fastcdc::v2020::{FastCDC, StreamCDC};
use got_core::{Digest, HashAlgo};

use crate::config::StoreConfig;
use crate::error::{Result, StoreError};

/// One content-defined chunk boundary plus its identity hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CutPoint {
    /// Offset of the chunk within the input.
    pub offset: u64,
    /// Length of the chunk in bytes.
    pub length: usize,
    /// Identity (SHA-256) hash of the chunk bytes.
    pub hash: Digest,
}

/// Chunk an in-memory buffer, returning cut points with identity hashes.
///
/// This is the deterministic reference path used by tests. Ingest uses
/// [`stream_chunks`] so it never has to hold the whole input in memory.
pub fn chunk_slice(data: &[u8], cfg: &StoreConfig, algo: HashAlgo) -> Vec<CutPoint> {
    FastCDC::new(data, cfg.fastcdc_min, cfg.fastcdc_avg, cfg.fastcdc_max)
        .map(|c| CutPoint {
            offset: c.offset as u64,
            length: c.length,
            hash: algo.hash(&data[c.offset..c.offset + c.length]),
        })
        .collect()
}

/// Stream chunks from a reader, invoking `sink` for each one in order.
///
/// The whole input is never buffered: `StreamCDC` reads incrementally and
/// yields owned chunk data as boundaries are found, so multi-GiB controller
/// checkpoints ingest in bounded memory. `sink` receives the chunk's identity
/// hash and its raw bytes.
pub fn stream_chunks<R, F>(reader: R, cfg: &StoreConfig, algo: HashAlgo, mut sink: F) -> Result<()>
where
    R: Read,
    F: FnMut(&Digest, &[u8]) -> Result<()>,
{
    let chunker = StreamCDC::new(reader, cfg.fastcdc_min, cfg.fastcdc_avg, cfg.fastcdc_max);
    for item in chunker {
        let chunk = item.map_err(|e| StoreError::Encoding(format!("chunker: {e}")))?;
        let hash = algo.hash(&chunk.data);
        sink(&hash, &chunk.data)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_input_yields_no_chunks() {
        let cfg = StoreConfig::default();
        assert!(chunk_slice(&[], &cfg, HashAlgo::Sha256).is_empty());
    }

    #[test]
    fn stream_and_slice_agree() {
        let cfg = StoreConfig::default();
        // Enough data to force several cut points.
        let data: Vec<u8> = (0..500_000u32)
            .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
            .collect();
        let sliced = chunk_slice(&data, &cfg, HashAlgo::Sha256);

        let mut streamed = Vec::new();
        let mut offset = 0u64;
        stream_chunks(
            std::io::Cursor::new(&data),
            &cfg,
            HashAlgo::Sha256,
            |h, bytes| {
                streamed.push(CutPoint {
                    offset,
                    length: bytes.len(),
                    hash: *h,
                });
                offset += bytes.len() as u64;
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(sliced, streamed);
        let total: usize = sliced.iter().map(|c| c.length).sum();
        assert_eq!(total, data.len());
    }
}
