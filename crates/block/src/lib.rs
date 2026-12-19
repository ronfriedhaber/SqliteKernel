#![no_std]

use core::ops::Range;

pub const MAX_BLOCK_SIZE: usize = 4096;

pub trait BlockDevice {
    type Error;

    fn block_size(&self) -> usize;
    fn block_count(&self) -> u64;
    // Each buffer must be exactly one logical block.
    fn read_block(&mut self, lba: u64, data: &mut [u8]) -> Result<(), Self::Error>;
    fn write_block(&mut self, lba: u64, data: &[u8]) -> Result<(), Self::Error>;
    fn flush(&mut self) -> Result<(), Self::Error>;
}

#[derive(Debug)]
pub enum Error<E> {
    OutOfBounds,
    Device(E),
}

/// Byte access to a fixed region beginning on a logical block boundary.
/// A SQLite VFS can use this for xRead, xWrite, and xSync. It owns file
/// placement, size, locking, and the journal lifecycle.
pub struct Region<'a, D> {
    device: &'a mut D,
    first_block: u64,
    block_size: usize,
    len: u64,
}

impl<'a, D: BlockDevice> Region<'a, D> {
    pub fn new(device: &'a mut D, first_block: u64, len: u64) -> Result<Self, Error<D::Error>> {
        let block_size = device.block_size();
        if !(1..=MAX_BLOCK_SIZE).contains(&block_size)
            || first_block > device.block_count()
            || len.div_ceil(block_size as u64) > device.block_count() - first_block
        {
            return Err(Error::OutOfBounds);
        }
        Ok(Self {
            device,
            first_block,
            block_size,
            len,
        })
    }

    pub fn byte_len(&self) -> u64 {
        self.len
    }

    /// Returns the bytes read and zero-fills past EOF, as required by SQLite xRead.
    pub fn read_at(&mut self, offset: u64, output: &mut [u8]) -> Result<usize, Error<D::Error>> {
        let count = self.len.saturating_sub(offset).min(output.len() as u64) as usize;
        output[count..].fill(0);
        self.transfer(offset, count, |device, lba, block, window, bytes| {
            device.read_block(lba, block)?;
            output[bytes].copy_from_slice(&block[window]);
            Ok(())
        })?;
        Ok(count)
    }

    pub fn write_at(&mut self, offset: u64, input: &[u8]) -> Result<(), Error<D::Error>> {
        if offset
            .checked_add(input.len() as u64)
            .is_none_or(|end| end > self.len)
        {
            return Err(Error::OutOfBounds);
        }
        self.transfer(offset, input.len(), |device, lba, block, window, bytes| {
            let input = &input[bytes];
            if input.len() == block.len() {
                return device.write_block(lba, input);
            }
            device.read_block(lba, block)?;
            block[window].copy_from_slice(input);
            device.write_block(lba, block)
        })
    }

    pub fn sync(&mut self) -> Result<(), Error<D::Error>> {
        self.device.flush().map_err(Error::Device)
    }

    fn transfer(
        &mut self,
        mut offset: u64,
        count: usize,
        mut block_io: impl FnMut(
            &mut D,
            u64,
            &mut [u8],
            Range<usize>,
            Range<usize>,
        ) -> Result<(), D::Error>,
    ) -> Result<(), Error<D::Error>> {
        let mut scratch = [0; MAX_BLOCK_SIZE];
        let mut done = 0;
        while done < count {
            let lba = self.first_block + offset / self.block_size as u64;
            let start = (offset % self.block_size as u64) as usize;
            let size = (self.block_size - start).min(count - done);
            block_io(
                self.device,
                lba,
                &mut scratch[..self.block_size],
                start..start + size,
                done..done + size,
            )
            .map_err(Error::Device)?;
            offset += size as u64;
            done += size;
        }
        Ok(())
    }
}
