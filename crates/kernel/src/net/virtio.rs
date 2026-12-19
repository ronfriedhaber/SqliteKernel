use crate::pcie::{self, ConfigSpace, Function};
use core::{
    hint::spin_loop,
    mem::size_of,
    ptr::{self, addr_of_mut},
    sync::atomic::{Ordering, fence},
};

use super::{EthernetDevice, MAX_FRAME};

const PAGE: usize = 4096;
// These two DMA pages follow the five reserved for NVMe.
const RX_PAGE: usize = 0x15000;
const TX_PAGE: usize = RX_PAGE + PAGE;
const HEADER: usize = 12;
const POLLS: usize = 1_000_000;
const STATUS: usize = 20;
const ACKNOWLEDGE: u8 = 1;
const DRIVER: u8 = 2;
const DRIVER_OK: u8 = 4;
const FEATURES_OK: u8 = 8;
const FAILED: u8 = 128;

type Result<T> = core::result::Result<T, &'static str>;

#[derive(Clone, Copy)]
struct Mmio {
    base: usize,
    len: usize,
}

impl Mmio {
    // These offsets and integer widths follow the VirtIO PCI register layout.
    fn read<T>(&self, offset: usize) -> T {
        unsafe { ptr::read_volatile((self.base + offset) as *const T) }
    }

    fn write<T>(&self, offset: usize, value: T) {
        unsafe { ptr::write_volatile((self.base + offset) as *mut T, value) }
    }
}

fn reset(common: Mmio) -> Result<()> {
    common.write(STATUS, 0u8);
    for _ in 0..POLLS {
        if common.read::<u8>(STATUS) == 0 {
            return Ok(());
        }
        spin_loop();
    }
    Err("VirtIO net reset timed out")
}

struct Transport {
    common: Mmio,
    notify: Mmio,
    multiplier: usize,
    device: Mmio,
}

impl Transport {
    fn discover(function: &Function<'_>) -> Option<Self> {
        let (mut common, mut notify, mut device) = (None, None, None);
        for cap in function.capabilities() {
            let header = function.read(cap);
            let len = ((header >> 16) & 0xff) as u16;
            let kind = header >> 24;
            if header as u8 != 9 || len < 16 || cap + len > 256 || !matches!(kind, 1 | 2 | 4) {
                continue;
            }
            let Some(bar) = function.memory_bar(function.read(cap + 4) as u8) else {
                continue;
            };
            let base = bar + function.read(cap + 8) as usize;
            let len_mmio = function.read(cap + 12) as usize;
            if base + len_mmio > 0x1_0000_0000 {
                continue;
            }
            let mmio = Mmio {
                base,
                len: len_mmio,
            };
            match kind {
                1 if base % 8 == 0 && len_mmio >= 56 => {
                    common.get_or_insert(mmio);
                }
                2 if len >= 20 && base % 2 == 0 && len_mmio >= 2 => {
                    notify.get_or_insert((mmio, function.read(cap + 16) as usize));
                }
                4 if len_mmio >= 6 => {
                    device.get_or_insert(mmio);
                }
                _ => {}
            }
        }
        let (notify, multiplier) = notify?;
        Some(Self {
            common: common?,
            notify,
            multiplier,
            device: device?,
        })
    }

    fn configure(&self) -> Result<[u8; 6]> {
        let common = self.common;
        reset(common)?;
        common.write(STATUS, ACKNOWLEDGE);
        common.write(STATUS, ACKNOWLEDGE | DRIVER);
        for (word, required) in [(0u32, 1u32 << 5), (1, 1)] {
            common.write(0, word);
            if common.read::<u32>(4) & required == 0 {
                return Err("VirtIO net requires MAC and VERSION_1 features");
            }
            common.write(8, word);
            common.write(12, required);
        }
        common.write(STATUS, ACKNOWLEDGE | DRIVER | FEATURES_OK);
        if common.read::<u8>(STATUS) & FEATURES_OK == 0 {
            return Err("VirtIO net feature negotiation failed");
        }
        for _ in 0..32 {
            let generation = common.read::<u8>(21);
            let mac = core::array::from_fn(|byte| self.device.read::<u8>(byte));
            if generation == common.read::<u8>(21) {
                return Ok(mac);
            }
        }
        Err("VirtIO net configuration kept changing")
    }

    fn queue(&self, id: u16, page: usize) -> Result<Queue> {
        let common = self.common;
        common.write(22, id);
        if common.read::<u16>(24) == 0 {
            return Err("VirtIO net queue unavailable");
        }
        let offset = usize::from(common.read::<u16>(30)) * self.multiplier;
        if offset % 2 != 0 || offset + 2 > self.notify.len {
            return Err("Invalid VirtIO net notify offset");
        }
        let memory = page as *mut QueueMemory;
        unsafe {
            ptr::write_bytes(memory, 0, 1);
            // Polling driver: suppress used-buffer interrupts.
            addr_of_mut!((*memory).available.flags).write_volatile(1);
            common.write(24, 1u16);
            common.write(32, addr_of_mut!((*memory).descriptor) as u64);
            common.write(40, addr_of_mut!((*memory).available) as u64);
            common.write(48, addr_of_mut!((*memory).used) as u64);
        }
        fence(Ordering::SeqCst);
        common.write(28, 1u16);
        Ok(Queue {
            memory,
            notify: (self.notify.base + offset) as *mut u16,
            id,
            submitted: 0,
            consumed: 0,
        })
    }
}

#[repr(C)]
struct Descriptor {
    address: u64,
    len: u32,
    flags: u16,
    next: u16,
}

#[repr(C)]
struct Available {
    flags: u16,
    index: u16,
    descriptor: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct UsedElement {
    id: u32,
    len: u32,
}

#[repr(C)]
struct Used {
    flags: u16,
    index: u16,
    element: UsedElement,
}

#[repr(C)]
struct QueueMemory {
    descriptor: Descriptor,
    available: Available,
    used: Used,
    buffer: [u8; HEADER + MAX_FRAME],
}

const _: () = assert!(size_of::<QueueMemory>() <= PAGE);

struct Queue {
    memory: *mut QueueMemory,
    notify: *mut u16,
    id: u16,
    submitted: u16,
    consumed: u16,
}

impl Queue {
    fn buffer(&self) -> *mut u8 {
        unsafe { addr_of_mut!((*self.memory).buffer).cast() }
    }

    fn submit(&mut self, len: usize, device_writes: bool) {
        let descriptor = Descriptor {
            address: self.buffer() as u64,
            len: len as u32,
            flags: if device_writes { 2 } else { 0 },
            next: 0,
        };
        self.submitted = self.submitted.wrapping_add(1);
        unsafe {
            addr_of_mut!((*self.memory).descriptor).write_volatile(descriptor);
            fence(Ordering::SeqCst);
            // The single available ring slot always names descriptor zero.
            addr_of_mut!((*self.memory).available.index).write_volatile(self.submitted);
            fence(Ordering::SeqCst);
            self.notify.write_volatile(self.id);
        }
    }

    fn completion(&mut self) -> Result<Option<usize>> {
        let index = unsafe { addr_of_mut!((*self.memory).used.index).read_volatile() };
        if index == self.consumed {
            return Ok(None);
        }
        fence(Ordering::SeqCst);
        let entry = unsafe { addr_of_mut!((*self.memory).used.element).read_volatile() };
        if index != self.submitted || entry.id != 0 {
            return Err("Invalid VirtIO net completion");
        }
        self.consumed = index;
        Ok(Some(entry.len as usize))
    }
}

pub struct VirtioNet {
    common: Mmio,
    rx: Queue,
    tx: Queue,
    mac: [u8; 6],
}

impl VirtioNet {
    /// The boot task must exclusively own the controller and its two DMA pages.
    pub unsafe fn open(pci: &dyn ConfigSpace) -> Result<Option<Self>> {
        let Some(function) = pcie::root_functions(pci)
            .find(|function| matches!(function.vendor_device(), 0x1041_1af4 | 0x1000_1af4))
        else {
            return Ok(None);
        };
        let transport =
            Transport::discover(&function).ok_or("VirtIO net PCI capabilities missing")?;
        let configured = (|| {
            let mac = transport.configure()?;
            function.enable_bus_master();
            let mut rx = transport.queue(0, RX_PAGE)?;
            let tx = transport.queue(1, TX_PAGE)?;
            transport
                .common
                .write(STATUS, ACKNOWLEDGE | DRIVER | FEATURES_OK | DRIVER_OK);
            rx.submit(HEADER + MAX_FRAME, true);
            Ok(Self {
                common: transport.common,
                rx,
                tx,
                mac,
            })
        })();
        if configured.is_err() {
            let status = transport.common.read::<u8>(STATUS);
            transport.common.write(STATUS, status | FAILED);
        }
        configured.map(Some)
    }
}

impl EthernetDevice for VirtioNet {
    fn mac_address(&self) -> [u8; 6] {
        self.mac
    }

    fn transmit(&mut self, frame: &[u8]) -> Result<()> {
        if !(14..=MAX_FRAME).contains(&frame.len()) {
            return Err("Invalid Ethernet frame length");
        }
        if self.tx.submitted != self.tx.consumed {
            return Err("VirtIO net transmit queue busy");
        }
        unsafe {
            let buffer = self.tx.buffer();
            ptr::write_bytes(buffer, 0, HEADER); // Software provides the complete frame.
            ptr::copy_nonoverlapping(frame.as_ptr(), buffer.add(HEADER), frame.len());
        }
        self.tx.submit(HEADER + frame.len(), false);
        for _ in 0..POLLS {
            if self.tx.completion()?.is_some() {
                return Ok(());
            }
            spin_loop();
        }
        Err("VirtIO net transmit timed out")
    }

    fn receive(&mut self, frame: &mut [u8]) -> Result<Option<usize>> {
        let Some(len) = self.rx.completion()? else {
            return Ok(None);
        };
        let payload = len.saturating_sub(HEADER);
        let valid = (14..=MAX_FRAME).contains(&payload) && payload <= frame.len();
        if valid {
            unsafe {
                ptr::copy_nonoverlapping(self.rx.buffer().add(HEADER), frame.as_mut_ptr(), payload);
            }
        }
        self.rx.submit(HEADER + MAX_FRAME, true);
        if valid {
            Ok(Some(payload))
        } else {
            Err("Invalid or oversized received Ethernet frame")
        }
    }
}

impl Drop for VirtioNet {
    fn drop(&mut self) {
        // The demo session ends after ARP. DMA pages remain reserved.
        let _ = reset(self.common);
    }
}
