use block::{BlockDevice, Region};

use crate::{FileId, Status, Storage};

const DB_HEADER: u64 = 8192;
const DB_DATA: u64 = 12288;
const JOURNAL_HEADER: u64 = 4 * 1024 * 1024;
const JOURNAL_DATA: u64 = JOURNAL_HEADER + 4096;
const SECTOR: usize = 4096;

#[derive(Clone, Copy)]
struct Extent {
    header: u64,
    data: u64,
    capacity: u64,
    magic: [u8; 8],
    len: Option<u64>,
}

/// One database and one rollback journal on an exclusively owned disk.
/// Each file length is published in its own device block.
pub struct MappedDisk<'a, D> {
    disk: &'a mut D,
    block: u64,
    extents: [Extent; 2],
    failed: bool,
}

impl<'a, D: BlockDevice> MappedDisk<'a, D> {
    pub fn open(disk: &'a mut D) -> Result<Self, &'static str> {
        let block = disk.block_size() as u64;
        if !matches!(block, 512 | 1024 | 2048 | 4096) {
            return Err("Unsupported SQLite disk block size");
        }
        let disk_size = disk
            .block_count()
            .checked_mul(block)
            .filter(|&size| size <= i64::MAX as u64)
            .ok_or("Invalid SQLite disk size")?;
        if disk_size < JOURNAL_DATA + SECTOR as u64 {
            return Err("SQLite disk is too small");
        }
        let mut files = Self {
            disk,
            block,
            failed: false,
            extents: [
                Extent {
                    header: DB_HEADER,
                    data: DB_DATA,
                    capacity: JOURNAL_HEADER - DB_DATA,
                    magic: *b"SQLDBv1\0",
                    len: None,
                },
                Extent {
                    header: JOURNAL_HEADER,
                    data: JOURNAL_DATA,
                    capacity: disk_size - JOURNAL_DATA,
                    magic: *b"SQLJRv1\0",
                    len: None,
                },
            ],
        };
        for id in [FileId::Database, FileId::Journal] {
            let extent = files.extents[id as usize];
            let mut header = [0; 16];
            files
                .region(extent.header, 16)
                .and_then(|mut region| region.read_at(0, &mut header).map_err(|_| Status::Io))
                .map_err(|_| "Cannot read SQLite file metadata")?;
            if header == [0; 16] && id == FileId::Journal {
                continue;
            }
            let len = u64::from_le_bytes(header[8..].try_into().unwrap());
            if header[..8] != extent.magic || len > extent.capacity {
                return Err("Invalid SQLite file metadata");
            }
            files.extents[id as usize].len = Some(len);
        }
        Ok(files)
    }

    fn region(&mut self, offset: u64, len: u64) -> Result<Region<'_, D>, Status> {
        if self.failed {
            return Err(Status::Io);
        }
        Region::new(self.disk, offset / self.block, len).map_err(|_| Status::Io)
    }

    fn set_len(&mut self, id: FileId, len: Option<u64>) -> Result<(), Status> {
        let extent = self.extents[id as usize];
        let mut header = [0; 16];
        if let Some(len) = len {
            header[..8].copy_from_slice(&extent.magic);
            header[8..].copy_from_slice(&len.to_le_bytes());
        }
        if self
            .region(extent.header, 16)?
            .write_at(0, &header)
            .is_err()
        {
            // Reopen from disk after an ambiguous metadata write.
            self.failed = true;
            return Err(Status::Io);
        }
        self.extents[id as usize].len = len;
        Ok(())
    }

    fn zero(&mut self, extent: Extent, mut start: u64, end: u64) -> Result<(), Status> {
        let zeros = [0; SECTOR];
        let mut region = self.region(extent.data, extent.capacity)?;
        while start < end {
            let count = (end - start).min(SECTOR as u64) as usize;
            region
                .write_at(start, &zeros[..count])
                .map_err(|_| Status::Io)?;
            start += count as u64;
        }
        Ok(())
    }
}

impl<D: BlockDevice> Storage for MappedDisk<'_, D> {
    const WRITABLE: bool = true;

    fn size(&self, id: FileId) -> Option<u64> {
        self.extents[id as usize].len
    }

    fn read(&mut self, id: FileId, offset: u64, data: &mut [u8]) -> Result<usize, Status> {
        let extent = self.extents[id as usize];
        self.region(extent.data, extent.len.ok_or(Status::Io)?)?
            .read_at(offset, data)
            .map_err(|_| Status::Io)
    }

    fn write(&mut self, id: FileId, offset: u64, data: &[u8]) -> Result<(), Status> {
        let extent = self.extents[id as usize];
        let len = extent.len.ok_or(Status::Io)?;
        let end = offset
            .checked_add(data.len() as u64)
            .filter(|&end| end <= extent.capacity)
            .ok_or(Status::Full)?;
        self.zero(extent, len, offset)?;
        self.region(extent.data, extent.capacity)?
            .write_at(offset, data)
            .map_err(|_| Status::Io)?;
        if end > len {
            self.set_len(id, Some(end))?;
        }
        Ok(())
    }

    fn resize(&mut self, id: FileId, len: Option<u64>) -> Result<(), Status> {
        let extent = self.extents[id as usize];
        if len == extent.len {
            return Ok(());
        }
        if let Some(len) = len {
            if len > extent.capacity {
                return Err(Status::Full);
            }
            if extent.len.is_none() {
                // Clear any old journal header before publishing a new journal.
                self.zero(extent, 0, SECTOR as u64)?;
                self.sync()?;
            }
            self.zero(extent, extent.len.unwrap_or(0), len)?;
        }
        self.set_len(id, len)
    }

    fn sync(&mut self) -> Result<(), Status> {
        if self.failed || self.disk.flush().is_err() {
            self.failed = true;
            return Err(Status::Io);
        }
        Ok(())
    }
}
