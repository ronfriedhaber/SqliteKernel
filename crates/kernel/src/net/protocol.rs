use core::{
    ffi::CStr,
    fmt::{self, Write},
};
use heapless::Vec;
use sqlite_vfs::{Database, Row};

type Request = Vec<u8, 2048>;
type Reply = Vec<u8, 8192>;

/// A line of SQL in, then zero or more ROW lines and one final status out.
pub(super) struct SqlProtocol {
    request: Request,
    reply: Reply,
    overflow: bool,
    sent: usize,
}

impl SqlProtocol {
    pub(super) fn new() -> Self {
        Self {
            request: Vec::new(),
            reply: Vec::new(),
            overflow: false,
            sent: 0,
        }
    }

    pub(super) fn clear(&mut self) {
        self.request.clear();
        self.reply.clear();
        self.overflow = false;
        self.sent = 0;
    }

    pub(super) fn pending(&self) -> &[u8] {
        &self.reply[self.sent..]
    }

    pub(super) fn advance(&mut self, sent: usize) {
        self.sent += sent;
    }

    pub(super) fn receive(&mut self, bytes: &[u8], db: &mut Database<'_>) -> usize {
        let newline = bytes.iter().position(|&byte| byte == b'\n');
        let count = newline.unwrap_or(bytes.len());
        self.overflow = self.overflow || self.request.extend_from_slice(&bytes[..count]).is_err();
        if newline.is_some() {
            self.reply.clear();
            self.sent = 0;
            match parse(&mut self.request, self.overflow) {
                Ok(sql) => execute(&mut self.reply, db, sql),
                Err(message) => error(&mut self.reply, 0, message.as_bytes()),
            }
            self.request.clear();
            self.overflow = false;
        }
        count + usize::from(newline.is_some())
    }
}

fn parse(request: &mut Request, overflow: bool) -> Result<&CStr, &'static str> {
    if overflow || request.push(0).is_err() {
        return Err("SQL line exceeds 2047 bytes");
    }
    let sql = CStr::from_bytes_with_nul(request).map_err(|_| "SQL contains a NUL byte")?;
    sql.to_str().map_err(|_| "SQL must be UTF-8")?;
    Ok(sql)
}

fn execute(reply: &mut Reply, db: &mut Database<'_>, sql: &CStr) {
    if !db.is_autocommit() {
        return error(reply, 0, b"Finish the serial transaction first");
    }
    let mut truncated = false;
    let result = db.execute(sql, |row| {
        truncated = truncated || write_row(reply, row).is_err()
    });
    if !db.is_autocommit() {
        reply.clear();
        return match db.execute(c"ROLLBACK", |_| {}) {
            Ok(()) => error(reply, 0, b"Finish the transaction within one SQL line"),
            Err(code) => error(reply, code, db.error_message().to_bytes()),
        };
    }
    if truncated || reply.capacity() - reply.len() < 256 {
        reply.clear();
        let _ = writeln!(reply, "TRUNCATED");
    }
    match result {
        Ok(()) => {
            let _ = writeln!(reply, "OK");
        }
        Err(code) => error(reply, code, db.error_message().to_bytes()),
    }
}

fn write_row(reply: &mut Reply, row: Row<'_>) -> fmt::Result {
    reply.write_str("ROW")?;
    for column in row.values() {
        reply.write_char('\t')?;
        match column {
            Some(value) => field(reply, value.to_bytes())?,
            None => reply.write_str("\\N")?,
        }
    }
    writeln!(reply)
}

fn error(reply: &mut Reply, code: i32, message: &[u8]) {
    let end = reply.len();
    let status = write!(reply, "ERR\t{code}\t")
        .and_then(|_| field(reply, message))
        .and_then(|_| writeln!(reply));
    if status.is_err() {
        reply.truncate(end);
        let _ = writeln!(reply, "ERR\t{code}");
    }
}

fn field(reply: &mut Reply, bytes: &[u8]) -> fmt::Result {
    for &byte in bytes {
        match byte {
            b'\\' => reply.write_str("\\\\")?,
            b'\t' => reply.write_str("\\t")?,
            b'\r' => reply.write_str("\\r")?,
            b'\n' => reply.write_str("\\n")?,
            0x20..=0x7e => reply.write_char(char::from(byte))?,
            _ => write!(reply, "\\x{byte:02x}")?,
        }
    }
    Ok(())
}
