use crate::{
    net::{SqlServer, VirtioNet},
    serial::Serial,
};
use block::BlockDevice;
use core::{ffi::CStr, fmt::Write, hint::spin_loop, str};
use smoltcp::iface::SocketStorage;

pub fn run<D: BlockDevice>(
    serial: &mut Serial,
    disk: &mut D,
    mut nic: Option<VirtioNet>,
) -> Result<(), &'static str> {
    let mut files = sqlite_vfs::MappedDisk::open(disk)?;
    sqlite_vfs::with_writable_database(&mut files, |db| prompt(serial, db, nic.take())).map_err(
        |code| {
            let _ = writeln!(serial, "SQLite open error {code}");
            "SQLite shell unavailable"
        },
    )
}

fn prompt(serial: &mut Serial, db: &mut sqlite_vfs::Database<'_>, nic: Option<VirtioNet>) {
    let mut rx = [0; 2048];
    let mut tx = [0; 2048];
    let mut sockets = [SocketStorage::EMPTY];
    let mut server = nic.and_then(|nic| {
        SqlServer::new(nic, &mut rx, &mut tx, &mut sockets)
            .inspect(|_| {
                let _ = writeln!(serial, "SQL TCP listening on 10.0.2.15:9000");
            })
            .inspect_err(|error| {
                let _ = writeln!(serial, "Network: {error}");
            })
            .ok()
    });
    let _ = writeln!(serial, "NVMe SQLite database. .help for commands.");
    let mut line = [0; 2048];
    loop {
        let _ = write!(serial, "sqlite> ");
        let Some(sql) = read_line(serial, &mut line, |serial| {
            if let Some(network) = &mut server
                && let Err(error) = network.poll(db)
            {
                server = None;
                let _ = writeln!(serial, "Network: {error}");
            }
        }) else {
            let _ = writeln!(serial, "Input too long");
            continue;
        };
        match sql.to_bytes().trim_ascii() {
            b"" => continue,
            b".help" => {
                let _ = writeln!(serial, "Enter SQL on one line. .quit closes the shell.");
                continue;
            }
            b".quit" => return,
            _ => {}
        }
        if let Err(code) = db.execute(sql, |row| {
            for (index, value) in row.values().enumerate() {
                if index != 0 {
                    let _ = write!(serial, " | ");
                }
                let text = value.map_or("NULL", |value| {
                    str::from_utf8(value.to_bytes()).unwrap_or("<non-UTF-8>")
                });
                let _ = write!(serial, "{text}");
            }
            let _ = writeln!(serial);
        }) {
            let message = db.error_message().to_str().unwrap_or("SQLite error");
            let _ = writeln!(serial, "SQLite error {code}: {message}");
        }
    }
}

fn read_line<'a>(
    serial: &mut Serial,
    buffer: &'a mut [u8],
    mut poll: impl FnMut(&mut Serial),
) -> Option<&'a CStr> {
    let mut len = 0;
    let mut overflow = false;
    loop {
        poll(serial);
        let Some(byte) = serial.try_read_byte() else {
            spin_loop();
            continue;
        };
        match byte {
            b'\r' | b'\n' => {
                let _ = writeln!(serial);
                if overflow {
                    return None;
                }
                buffer[len] = 0;
                return CStr::from_bytes_with_nul(&buffer[..=len]).ok();
            }
            8 | 127 if len > 0 && !overflow => {
                len -= 1;
                let _ = write!(serial, "\x08 \x08");
            }
            byte if byte == b'\t' || (byte >= 0x20 && byte != 127) => {
                if len + 1 == buffer.len() {
                    overflow = true;
                } else if !overflow {
                    buffer[len] = byte;
                    len += 1;
                    serial.write_byte(byte);
                }
            }
            _ => {}
        }
    }
}
