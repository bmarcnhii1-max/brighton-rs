//! HFS+ journal replay: stopped iOS can leave committed catalog changes only
//! in the journal, so host edits must see them (ported from `HFSPlusJournal.swift`).

use std::collections::HashMap;

use crate::hfs::{be32, be64, HFSPlusError, HFSPlusVolumeHeader, VolumeByteSource};

const LIMIT: u64 = 128 << 20;

pub struct HFSPlusJournal {
    source: Box<dyn VolumeByteSource>,
    sectors: HashMap<u64, Vec<u8>>,
}

impl HFSPlusJournal {
    pub fn recovered(
        mut source: Box<dyn VolumeByteSource>,
    ) -> Result<Box<dyn VolumeByteSource>, HFSPlusError> {
        let header = HFSPlusVolumeHeader::new(source.read_bytes(512, 1024)?);
        let signature = header.signature();
        if !(signature == HFSPlusVolumeHeader::SIGNATURE_HFS_PLUS
            || signature == HFSPlusVolumeHeader::SIGNATURE_HFSX)
            || header.attributes() & HFSPlusVolumeHeader::JOURNALED_ATTRIBUTE == 0
        {
            return Ok(source);
        }
        let block_size = u64::from(header.block_size());
        let info_block = u64::from(be32(&header.bytes, 12));
        let volume_size = block_size * u64::from(header.total_blocks());
        if block_size < 512
            || block_size > 1 << 20
            || block_size & (block_size - 1) != 0
            || info_block == 0
            || info_block >= u64::from(header.total_blocks())
        {
            return Err(HFSPlusError::corrupt("journal info block"));
        }
        let info = source.read_bytes(512, info_block * block_size)?;
        let flags = be32(&info, 0);
        if flags & 4 != 0 {
            return Ok(source);
        }
        if flags & 3 != 1 {
            return Err(HFSPlusError::unsupported("external HFS+ journal"));
        }
        let offset = be64(&info, 36);
        let size = be64(&info, 44);
        if size < 512 || size > LIMIT || offset > volume_size || size > volume_size - offset {
            return Err(HFSPlusError::corrupt("journal range"));
        }
        let bytes = source.read_bytes(size as usize, offset)?;
        let journal = HFSPlusJournal::new(source, bytes, volume_size)?;
        Ok(Box::new(journal))
    }

    pub fn checksum(bytes: &[u8]) -> u32 {
        let mut value: u32 = 0;
        for &byte in bytes {
            value = (value << 8) ^ value.wrapping_add(u32::from(byte));
        }
        !value
    }

    fn new(
        source: Box<dyn VolumeByteSource>,
        bytes: Vec<u8>,
        volume_size: u64,
    ) -> Result<Self, HFSPlusError> {
        let little = if be32(&bytes, 4) == 0x7856_3412 {
            true
        } else if be32(&bytes, 4) == 0x1234_5678 {
            false
        } else {
            return Err(HFSPlusError::corrupt("journal byte order"));
        };
        let number = |data: &[u8], offset: usize, count: usize| -> u64 {
            let mut value: u64 = 0;
            for index in 0..count {
                let position = offset + if little { count - index - 1 } else { index };
                value = (value << 8) | u64::from(data[position]);
            }
            value
        };
        let mut check = bytes[..44].to_vec();
        check[36..40].copy_from_slice(&[0, 0, 0, 0]);
        if number(&bytes, 0, 4) != 0x4A4E_4C78
            || number(&bytes, 24, 8) != bytes.len() as u64
            || u64::from(Self::checksum(&check)) != number(&bytes, 36, 4)
        {
            return Err(HFSPlusError::corrupt("journal header checksum"));
        }
        let sector_size = number(&bytes, 40, 4);
        let list_size = number(&bytes, 32, 4);
        let start = number(&bytes, 8, 8);
        let end = number(&bytes, 16, 8);
        let size = bytes.len() as u64;
        if sector_size < 512
            || sector_size > 65536
            || sector_size >= size
            || sector_size & (sector_size - 1) != 0
            || list_size < 32
            || list_size > size - sector_size
            || list_size % sector_size != 0
            || start < sector_size
            || start > size
            || end < sector_size
            || end > size
            || start % sector_size != 0
            || end % sector_size != 0
        {
            return Err(HFSPlusError::corrupt("journal layout"));
        }
        let capacity = size - sector_size;
        let advance = |offset: u64, count: u64| -> u64 {
            sector_size + (offset - sector_size + count) % capacity
        };
        let bytes_len = bytes.len();
        let ring = |offset: u64, count: usize| -> Vec<u8> {
            let position = advance(offset, 0) as usize;
            let first = count.min(bytes_len - position);
            let mut result = Vec::with_capacity(count);
            result.extend_from_slice(&bytes[position..position + first]);
            let second = count - first;
            if second > 0 {
                let start = sector_size as usize;
                result.extend_from_slice(&bytes[start..start + second]);
            }
            result
        };
        let mut cursor = advance(start, 0);
        let finish = advance(end, 0);
        let mut remaining = if finish >= cursor {
            finish - cursor
        } else {
            capacity - (cursor - finish)
        };
        let mut sequence: Option<u64> = None;
        let mut sectors: HashMap<u64, Vec<u8>> = HashMap::new();
        while remaining > 0 {
            if remaining < list_size {
                return Err(HFSPlusError::corrupt("truncated journal transaction"));
            }
            let list = ring(cursor, list_size as usize);
            let mut check = list[..32].to_vec();
            check[8..12].copy_from_slice(&[0, 0, 0, 0]);
            let maximum = number(&list, 0, 2);
            let count = number(&list, 2, 2);
            let used = number(&list, 4, 4);
            let flags = number(&list, 12, 4);
            let next_sequence = number(&list, 28, 4);
            if u64::from(Self::checksum(&check)) != number(&list, 8, 4)
                || maximum == 0
                || maximum > (list_size - 16) / 16
                || count == 0
                || count > maximum
                || used < list_size
                || used > remaining
                || used % sector_size != 0
                || flags & !3 != 0
            {
                return Err(HFSPlusError::corrupt("journal transaction header"));
            }
            if let Some(previous) = sequence {
                if next_sequence != 0
                    && previous != 0
                    && next_sequence != previous
                    && next_sequence != ((previous + 1) & 0xFFFF_FFFF)
                {
                    return Err(HFSPlusError::corrupt("journal transaction sequence"));
                }
            }
            sequence = Some(next_sequence);
            let mut consumed = list_size;
            for index in 1..count {
                let entry = 16 + index as usize * 16;
                let block = number(&list, entry, 8);
                let length = number(&list, entry + 8, 4);
                if length == 0 || length % sector_size != 0 || length > used - consumed {
                    return Err(HFSPlusError::corrupt("journal block length"));
                }
                if block != u64::MAX {
                    if block > volume_size / sector_size
                        || length > volume_size - block * sector_size
                    {
                        return Err(HFSPlusError::corrupt("journal block range"));
                    }
                    let payload = ring(advance(cursor, consumed), length as usize);
                    let expected = number(&list, entry + 12, 4);
                    if flags & 1 != 0
                        && expected != 0
                        && u64::from(Self::checksum(&payload)) != expected
                    {
                        return Err(HFSPlusError::corrupt("journal block checksum"));
                    }
                    for part in (0..payload.len()).step_by(512) {
                        sectors.insert(
                            (block * sector_size + part as u64) / 512,
                            payload[part..part + 512].to_vec(),
                        );
                    }
                }
                consumed += length;
            }
            if consumed != used {
                return Err(HFSPlusError::corrupt("journal transaction size"));
            }
            cursor = advance(cursor, used);
            remaining -= used;
        }
        Ok(Self { source, sectors })
    }
}

impl VolumeByteSource for HFSPlusJournal {
    fn read_bytes(&mut self, count: usize, at: u64) -> Result<Vec<u8>, HFSPlusError> {
        if count as u64 > u64::MAX - at {
            return Err(HFSPlusError::corrupt("journal read range"));
        }
        let mut result = self.source.read_bytes(count, at)?;
        let mut done = 0usize;
        while done < count {
            let position = at + done as u64;
            let within = (position % 512) as usize;
            let length = (count - done).min(512 - within);
            if let Some(sector) = self.sectors.get(&(position / 512)) {
                result[done..done + length]
                    .copy_from_slice(&sector[within..within + length]);
            }
            done += length;
        }
        Ok(result)
    }
}
