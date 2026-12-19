use core::{arch::asm, hint::spin_loop};
use smoltcp::time::Instant;

pub(super) struct Clock {
    start: u64,
    cycles_per_ms: u64,
}

impl Clock {
    pub(super) fn start() -> Option<Self> {
        // Calibrate the CPU counter against a 10 ms PIT channel 2 one-shot.
        let control = input(0x61);
        out(0x61, control & !3);
        out(0x43, 0xb0);
        const DIVISOR: u16 = 11_932;
        let [low, high] = DIVISOR.to_le_bytes();
        out(0x42, low);
        out(0x42, high);
        let start = counter();
        out(0x61, (control & !2) | 1);
        let elapsed = (0..1_000_000).find_map(|_| {
            if input(0x61) & 0x20 != 0 {
                return Some(counter().wrapping_sub(start));
            }
            spin_loop();
            None
        });
        out(0x61, control);
        let cycles_per_ms = elapsed? / 10;
        (cycles_per_ms != 0).then(|| Self {
            start: counter(),
            cycles_per_ms,
        })
    }

    pub(super) fn now(&self) -> Instant {
        let elapsed = counter().wrapping_sub(self.start);
        Instant::from_millis((elapsed / self.cycles_per_ms) as i64)
    }
}

fn counter() -> u64 {
    let (low, high): (u32, u32);
    unsafe { asm!("lfence", "rdtsc", out("eax") low, out("edx") high) };
    (u64::from(high) << 32) | u64::from(low)
}

fn input(port: u16) -> u8 {
    let byte;
    unsafe { asm!("in al, dx", in("dx") port, out("al") byte) };
    byte
}

fn out(port: u16, byte: u8) {
    unsafe { asm!("out dx, al", in("dx") port, in("al") byte) }
}
