#![no_std]
#![no_main]

mod net;
mod nvme;
mod pcie;
mod serial;
mod shell;

use block::{BlockDevice, Region};
use core::{arch::asm, fmt::Write, panic::PanicInfo};

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut serial = serial::Serial::init();
    let _ = writeln!(serial, "hello world");

    let controller = pcie::PortConfig::probe()
        .ok_or("PCI configuration space unavailable")
        .and_then(|ports| {
            let ecam = pcie::Ecam::q35(&ports);
            let (config, mechanism): (&dyn pcie::ConfigSpace, _) = match &ecam {
                Some(ecam) => (ecam, "ECAM"),
                None => (&ports, "I/O ports"),
            };
            let _ = writeln!(serial, "PCI configuration: {mechanism}");
            // Only this boot task owns each controller and its DMA pages.
            let nvme = unsafe { nvme::Controller::open(config)? };
            let nic = match unsafe { net::VirtioNet::open(config) } {
                Ok(nic) => nic,
                Err(error) => {
                    let _ = writeln!(serial, "Network: {error}");
                    None
                }
            };
            Ok((nvme, nic))
        });
    match controller {
        Ok((mut nvme, nic)) => {
            let _ = writeln!(
                serial,
                "NVMe namespace 1: {} blocks of {} bytes",
                nvme.block_count(),
                nvme.block_size()
            );
            match check_storage(&mut nvme) {
                Ok(true) => {
                    let _ = writeln!(serial, "NVMe byte read/write/flush OK");
                }
                Ok(false) => {}
                Err(error) => {
                    let _ = writeln!(serial, "NVMe storage check: {error:?}");
                }
            }
            if let Err(error) = shell::run(&mut serial, &mut nvme, nic) {
                let _ = writeln!(serial, "{error}");
            }
        }
        Err(message) => {
            let _ = writeln!(serial, "{message}");
        }
    }
    halt()
}

fn check_storage(device: &mut nvme::Controller) -> Result<bool, block::Error<&'static str>> {
    const MARKER: &[u8; 20] = b"sqlitekernel:scratch";
    let block_size = device.block_size() as u64;
    let mut region = Region::new(device, 0, 2 * block_size)?;
    let mut marker = [0; MARKER.len()];
    region.read_at(0, &mut marker)?;
    if &marker != MARKER {
        return Ok(false);
    }

    let offset = block_size - 3;
    let input = b"storage";
    region.write_at(offset, input)?;
    region.sync()?;
    let mut output = [0; 7];
    region.read_at(offset, &mut output)?;
    if &output != input {
        return Err(block::Error::Device("readback mismatch"));
    }
    Ok(true)
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    halt()
}

fn halt() -> ! {
    loop {
        unsafe { asm!("hlt") }
    }
}
