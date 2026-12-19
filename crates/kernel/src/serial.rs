use core::{arch::asm, fmt};

const COM1: u16 = 0x3f8;

pub struct Serial;

impl Serial {
    pub fn init() -> Self {
        out(COM1 + 3, 0x03); // 8 data bits, no parity, one stop bit
        out(COM1 + 1, 0x00); // Disable UART interrupts
        out(COM1 + 3, 0x83); // Access baud rate divisor
        out(COM1, 0x01);
        out(COM1 + 1, 0x00);
        out(COM1 + 3, 0x03);
        Self
    }

    pub fn try_read_byte(&mut self) -> Option<u8> {
        (input(COM1 + 5) & 1 != 0).then(|| input(COM1))
    }

    pub fn write_byte(&mut self, byte: u8) {
        send(byte);
    }
}

impl fmt::Write for Serial {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for byte in text.bytes() {
            if byte == b'\n' {
                send(b'\r');
            }
            send(byte);
        }
        Ok(())
    }
}

fn send(byte: u8) {
    while input(COM1 + 5) & 0x20 == 0 {
        core::hint::spin_loop();
    }
    out(COM1, byte);
}

fn input(port: u16) -> u8 {
    let byte;
    unsafe { asm!("in al, dx", in("dx") port, out("al") byte) }
    byte
}

fn out(port: u16, byte: u8) {
    unsafe { asm!("out dx, al", in("dx") port, in("al") byte) }
}
