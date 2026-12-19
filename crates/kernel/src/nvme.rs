use crate::pcie::{self, ConfigSpace};
use block::BlockDevice;
use core::{
    hint::spin_loop,
    ptr,
    sync::atomic::{Ordering, fence},
};

// Boot maps and reserves these five physical pages for coherent DMA.
const PAGE: usize = 4096;
const DMA: usize = 0x10000;
const BUFFER: usize = DMA + 4 * PAGE;
const DEPTH: u32 = 2;
const POLLS: usize = 10_000_000;
const NSID: u32 = 1;
const CSTS: usize = 0x1c;

type Result<T> = core::result::Result<T, &'static str>;

pub struct Controller {
    registers: Registers,
    io: Queue,
    block_size: usize,
    blocks: u64,
}

#[derive(Clone, Copy)]
struct Registers {
    base: usize,
    stride: usize,
}

impl Registers {
    fn read(self, offset: usize) -> u32 {
        unsafe { ptr::read_volatile((self.base + offset) as *const u32) }
    }

    fn write(self, offset: usize, value: u32) {
        unsafe { ptr::write_volatile((self.base + offset) as *mut u32, value) }
    }

    fn write_address(self, offset: usize, address: usize) {
        unsafe { ptr::write_volatile((self.base + offset) as *mut u64, address as u64) }
    }

    fn wait_ready(self, ready: bool) -> Result<()> {
        for _ in 0..POLLS {
            let status = self.read(CSTS);
            if ready && status & 2 != 0 {
                return Err("NVMe controller fatal status");
            }
            if (status & 1 != 0) == ready {
                return Ok(());
            }
            spin_loop();
        }
        Err("NVMe ready timeout")
    }
}

struct Queue {
    id: u32,
    index: u32,
    phase: u32,
    failed: bool,
}

impl Queue {
    fn new(id: u32) -> Self {
        let queue = Self {
            id,
            index: 0,
            phase: 1,
            failed: false,
        };
        unsafe { ptr::write_bytes(queue.sq() as *mut u8, 0, 2 * PAGE) };
        queue
    }

    fn sq(&self) -> usize {
        DMA + self.id as usize * 2 * PAGE
    }

    fn cq(&self) -> usize {
        self.sq() + PAGE
    }

    fn submit(&mut self, regs: Registers, command: [u32; 16]) -> Result<()> {
        if self.failed {
            return Err("NVMe queue unavailable");
        }
        let index = self.index as usize;
        let entry = self.sq() + 64 * index;
        let completion = (self.cq() + 16 * index + 12) as *const u32;
        let doorbell = 0x1000 + 2 * self.id as usize * regs.stride;
        unsafe { ptr::write_volatile(entry as *mut [u32; 16], command) };
        fence(Ordering::SeqCst);
        self.index = (self.index + 1) % DEPTH;
        regs.write(doorbell, self.index);

        // One command in flight. SQ tail and CQ head advance together.
        for _ in 0..POLLS {
            let status = unsafe { ptr::read_volatile(completion) };
            if (status >> 16) & 1 == self.phase {
                fence(Ordering::SeqCst);
                if self.index == 0 {
                    self.phase ^= 1;
                }
                regs.write(doorbell + regs.stride, self.index);
                return if (status >> 17) & 0x7ff == 0 {
                    Ok(())
                } else {
                    Err("NVMe command failed")
                };
            }
            spin_loop();
        }
        self.failed = true;
        Err("NVMe completion timeout")
    }
}

fn command(opcode: u32, nsid: u32, buffer: usize, words: [u32; 3]) -> [u32; 16] {
    let mut command = [0; 16];
    command[0] = opcode;
    command[1] = nsid;
    command[6] = buffer as u32;
    command[10..13].copy_from_slice(&words);
    command
}

impl Controller {
    /// The caller must own the controller and the reserved DMA pages for this boot.
    pub unsafe fn open(config: &dyn ConfigSpace) -> Result<Self> {
        let (base, function) = pcie::root_functions(config)
            .filter(|function| function.class() == 0x01_08_02)
            .find_map(|function| {
                let bar = function.memory_bar(0).filter(|base| base & 0xfff == 0)?;
                Some((bar, function))
            })
            .ok_or("No mapped NVMe controller on PCI bus 0")?;
        let cap = unsafe { ptr::read_volatile(base as *const u64) };
        let stride = 4 << ((cap >> 32) & 15);
        if cap as u16 as u32 + 1 < DEPTH
            || (cap >> 37) & 1 == 0
            || (cap >> 48) & 15 != 0
            || base + 0x1000 + 3 * stride + 4 > 0x1_0000_0000
        {
            return Err("Unsupported NVMe controller configuration");
        }

        function.enable_bus_master();
        let registers = Registers { base, stride };
        registers.write(0x14, 0); // Disable the controller before replacing firmware queues.
        registers.wait_ready(false)?;
        let mut admin = Queue::new(0);
        let io = Queue::new(1);
        registers.write(0x0c, u32::MAX); // Mask legacy interrupt vectors.
        registers.write(0x24, ((DEPTH - 1) << 16) | (DEPTH - 1));
        registers.write_address(0x28, admin.sq());
        registers.write_address(0x30, admin.cq());
        fence(Ordering::SeqCst);
        registers.write(0x14, (4 << 20) | (6 << 16) | 1); // 16-byte CQE, 64-byte SQE, enable.
        registers.wait_ready(true)?;

        admin.submit(registers, command(0x06, NSID, BUFFER, [0, 0, 0]))?; // Identify Namespace.
        let namespace = unsafe { core::slice::from_raw_parts(BUFFER as *const u8, PAGE) };
        let blocks = u64::from_le_bytes(namespace[..8].try_into().unwrap());
        let format = namespace[26];
        let lbaf = 128 + 4 * usize::from(format & 15);
        let metadata = u16::from_le_bytes([namespace[lbaf], namespace[lbaf + 1]]);
        let shift = namespace[lbaf + 2];
        if blocks == 0 || format & 0x60 != 0 || metadata != 0 || !(9..=12).contains(&shift) {
            return Err("Unsupported NVMe namespace format");
        }

        let size_and_id = ((DEPTH - 1) << 16) | 1;
        admin.submit(registers, command(0x05, 0, io.cq(), [size_and_id, 1, 0]))?;
        admin.submit(
            registers,
            command(0x01, 0, io.sq(), [size_and_id, (1 << 16) | 1, 0]),
        )?;
        Ok(Self {
            registers,
            io,
            block_size: 1 << shift,
            blocks,
        })
    }

    fn check_block(&self, lba: u64, len: usize) -> Result<()> {
        if self.io.failed {
            return Err("NVMe queue unavailable");
        }
        if lba >= self.blocks || len != self.block_size {
            return Err("Invalid NVMe block request");
        }
        Ok(())
    }

    fn transfer(&mut self, opcode: u32, lba: u64) -> Result<()> {
        self.io.submit(
            self.registers,
            command(opcode, NSID, BUFFER, [lba as u32, (lba >> 32) as u32, 0]),
        )
    }
}

impl BlockDevice for Controller {
    type Error = &'static str;

    fn block_size(&self) -> usize {
        self.block_size
    }

    fn block_count(&self) -> u64 {
        self.blocks
    }

    fn read_block(&mut self, lba: u64, data: &mut [u8]) -> Result<()> {
        self.check_block(lba, data.len())?;
        self.transfer(0x02, lba)?;
        unsafe { ptr::copy_nonoverlapping(BUFFER as *const u8, data.as_mut_ptr(), data.len()) };
        Ok(())
    }

    fn write_block(&mut self, lba: u64, data: &[u8]) -> Result<()> {
        self.check_block(lba, data.len())?;
        unsafe { ptr::copy_nonoverlapping(data.as_ptr(), BUFFER as *mut u8, data.len()) };
        self.transfer(0x01, lba)
    }

    fn flush(&mut self) -> Result<()> {
        self.io.submit(self.registers, command(0, NSID, 0, [0; 3]))
    }
}
