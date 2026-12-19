use core::{arch::asm, ptr};

/// Bus, device and function packed into 16 bits, from high to low.
#[derive(Clone, Copy)]
pub struct Address(u16);

const HOST: Address = Address(0);

pub trait ConfigSpace {
    fn read_u32(&self, address: Address, offset: u16) -> u32;
    fn write_u16(&self, address: Address, offset: u16, value: u16);
}

pub struct PortConfig;

impl PortConfig {
    pub fn probe() -> Option<Self> {
        let ports = Self;
        (ports.read_u32(HOST, 8) >> 16 == 0x0600).then_some(ports)
    }

    // The address latch and data port are used by the single boot CPU.
    fn select(address: Address, offset: u16) {
        let selector = 0x8000_0000 | (u32::from(address.0) << 8) | u32::from(offset & !3);
        unsafe { asm!("out dx, eax", in("dx") 0xcf8u16, in("eax") selector) };
    }
}

impl ConfigSpace for PortConfig {
    fn read_u32(&self, address: Address, offset: u16) -> u32 {
        if offset >= 256 || offset & 3 != 0 {
            return u32::MAX;
        }
        Self::select(address, offset);
        let value: u32;
        unsafe { asm!("in eax, dx", in("dx") 0xcfcu16, out("eax") value) };
        value
    }

    fn write_u16(&self, address: Address, offset: u16, value: u16) {
        if offset < 256 && offset & 1 == 0 {
            Self::select(address, offset);
            let port = 0xcfcu16 + (offset & 2);
            unsafe { asm!("out dx, ax", in("dx") port, in("ax") value) };
        }
    }
}

pub struct Ecam {
    base: usize,
    size: usize,
}

impl Ecam {
    pub fn q35(ports: &PortConfig) -> Option<Self> {
        // The Q35 host bridge's PCIEXBAR locates the firmware-enabled ECAM window.
        if ports.read_u32(HOST, 0) != 0x29c0_8086 || ports.read_u32(HOST, 0x64) != 0 {
            return None;
        }
        let bar = ports.read_u32(HOST, 0x60);
        let size = match bar & 7 {
            1 => 256 << 20,
            3 => 128 << 20,
            5 => 64 << 20,
            _ => return None,
        };
        let base = mmio_page(bar & !(size - 1))?;
        Some(Self {
            base,
            size: size as usize,
        })
    }

    fn register(&self, address: Address, offset: u16, align: u16) -> Option<usize> {
        let relative = (usize::from(address.0) << 12) + usize::from(offset);
        (offset < 4096 && offset % align == 0 && relative < self.size).then(|| self.base + relative)
    }
}

impl ConfigSpace for Ecam {
    fn read_u32(&self, address: Address, offset: u16) -> u32 {
        self.register(address, offset, 4)
            .map_or(u32::MAX, |register| unsafe {
                ptr::read_volatile(register as *const u32)
            })
    }

    fn write_u16(&self, address: Address, offset: u16, value: u16) {
        if let Some(register) = self.register(address, offset, 2) {
            unsafe { ptr::write_volatile(register as *mut u16, value) };
        }
    }
}

pub struct Function<'a> {
    config: &'a dyn ConfigSpace,
    address: Address,
}

pub fn root_functions(config: &dyn ConfigSpace) -> impl Iterator<Item = Function<'_>> {
    (0..32).flat_map(move |slot| {
        let address = Address(slot << 3);
        let first = Function { config, address };
        let count = if !first.present() {
            0
        } else if first.read(0x0c) & (1 << 23) != 0 {
            8
        } else {
            1
        };
        (0..count)
            .map(move |function| Function {
                config,
                address: Address(address.0 + function),
            })
            .filter(Function::present)
    })
}

impl Function<'_> {
    pub fn read(&self, offset: u16) -> u32 {
        self.config.read_u32(self.address, offset)
    }

    pub fn vendor_device(&self) -> u32 {
        self.read(0)
    }

    fn present(&self) -> bool {
        self.vendor_device() as u16 != 0xffff
    }

    pub fn class(&self) -> u32 {
        self.read(8) >> 8
    }

    pub fn enable_bus_master(&self) {
        // The neighboring PCI status bits are write-one-to-clear.
        self.config
            .write_u16(self.address, 4, self.read(4) as u16 | 4);
    }

    pub fn capabilities(&self) -> impl Iterator<Item = u16> + '_ {
        let mut next = if self.read(4) & (1 << 20) != 0 {
            (self.read(0x34) & 0xfc) as u16
        } else {
            0
        };
        // Each capability takes at least four bytes in the 192-byte list area.
        core::iter::from_fn(move || {
            if next < 0x40 {
                return None;
            }
            let offset = next;
            next = ((self.read(offset) >> 8) & 0xfc) as u16;
            Some(offset)
        })
        .take(48)
    }

    pub fn memory_bar(&self, index: u8) -> Option<usize> {
        // Only firmware-assigned endpoint BARs in our mapped PCI window.
        if index >= 6 || self.read(4) & 2 == 0 || self.read(0x0c) & 0x007f_0000 != 0 {
            return None;
        }
        let mut bar = 0;
        while bar <= index {
            let offset = 0x10 + 4 * u16::from(bar);
            let low = self.read(offset);
            let is_64_bit = low & 7 == 4;
            if bar == index {
                let address = low & !0xf;
                let mapped = address >= 0x8000_0000;
                let supported =
                    low & 7 == 0 || (is_64_bit && bar < 5 && self.read(offset + 4) == 0);
                return (mapped && supported).then_some(address as usize);
            }
            bar += if is_64_bit { 2 } else { 1 };
        }
        None
    }
}

fn mmio_page(address: u32) -> Option<usize> {
    // Match the bootloader's uncached 2–4 GiB window and require page alignment.
    (address >= 0x8000_0000 && address & 0xfff == 0).then_some(address as usize)
}
