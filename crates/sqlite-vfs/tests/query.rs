#![cfg(not(target_os = "none"))]

use block::{BlockDevice, Region};
use sqlite_vfs::{Database, MappedDisk, with_database, with_writable_database};
use std::{
    ffi::{CStr, c_char, c_int, c_void},
    ptr,
};

unsafe extern "C" {
    fn sqlite3_open(filename: *const c_char, db: *mut *mut c_void) -> c_int;
    fn sqlite3_exec(
        db: *mut c_void,
        sql: *const c_char,
        callback: Option<
            unsafe extern "C" fn(*mut c_void, c_int, *mut *mut c_char, *mut *mut c_char) -> c_int,
        >,
        arg: *mut c_void,
        error: *mut *mut c_char,
    ) -> c_int;
    fn sqlite3_serialize(
        db: *mut c_void,
        schema: *const c_char,
        size: *mut i64,
        flags: u32,
    ) -> *mut u8;
    fn sqlite3_free(data: *mut c_void);
    fn sqlite3_close(db: *mut c_void) -> c_int;
}

#[derive(Default)]
struct Image {
    bytes: Vec<u8>,
    reads: usize,
    flushes: usize,
}

impl BlockDevice for Image {
    type Error = ();

    fn block_size(&self) -> usize {
        512
    }
    fn block_count(&self) -> u64 {
        self.bytes.len() as u64 / 512
    }

    fn read_block(&mut self, lba: u64, data: &mut [u8]) -> Result<(), ()> {
        self.reads += 1;
        let start = lba as usize * 512;
        data.copy_from_slice(self.bytes.get(start..start + 512).ok_or(())?);
        Ok(())
    }

    fn write_block(&mut self, lba: u64, data: &[u8]) -> Result<(), ()> {
        let start = lba as usize * 512;
        self.bytes
            .get_mut(start..start + 512)
            .ok_or(())?
            .copy_from_slice(data);
        Ok(())
    }

    fn flush(&mut self) -> Result<(), ()> {
        self.flushes += 1;
        Ok(())
    }
}

fn fixture() -> Vec<u8> {
    unsafe {
        let mut db = ptr::null_mut();
        assert_eq!(sqlite3_open(c":memory:".as_ptr(), &mut db), 0);
        let sql = c"CREATE TABLE demo(value INTEGER); INSERT INTO demo VALUES (42);";
        assert_eq!(
            sqlite3_exec(db, sql.as_ptr(), None, ptr::null_mut(), ptr::null_mut()),
            0
        );
        let mut size = 0;
        let data = sqlite3_serialize(db, c"main".as_ptr(), &mut size, 0);
        assert!(!data.is_null());
        let bytes = std::slice::from_raw_parts(data, size as usize).to_vec();
        sqlite3_free(data.cast());
        assert_eq!(sqlite3_close(db), 0);
        bytes
    }
}

fn assert_value(db: &mut Database<'_>, sql: &CStr, expected: &CStr) {
    let mut values = Vec::new();
    db.execute(sql, |row| {
        values.push(row.values().next().flatten().map(CStr::to_owned));
    })
    .unwrap();
    assert_eq!(values, [Some(expected.to_owned())]);
}

#[test]
fn query_uses_the_block_region() {
    let bytes = fixture();
    let length = bytes.len() as u64;
    let mut image = Image {
        bytes,
        ..Image::default()
    };
    let mut region = Region::new(&mut image, 0, length).unwrap();
    with_database(&mut region, |db| {
        assert_value(db, c"SELECT value FROM demo", c"42");
        assert_eq!(db.execute(c"DELETE FROM demo", |_| {}), Err(8));
    })
    .unwrap();
    assert!(image.reads > 0);
}

#[test]
fn mapped_database_can_commit_and_reopen() {
    let database = fixture();
    let mut image = Image {
        bytes: vec![0; 8 * 1024 * 1024],
        ..Image::default()
    };
    image.bytes[8192..8200].copy_from_slice(b"SQLDBv1\0");
    image.bytes[8200..8208].copy_from_slice(&(database.len() as u64).to_le_bytes());
    image.bytes[12288..12288 + database.len()].copy_from_slice(&database);

    let mut files = MappedDisk::open(&mut image).unwrap();
    with_writable_database(&mut files, |db| {
        db.execute(
            c"CREATE TABLE saved(n); INSERT INTO saved VALUES(17);",
            |_| {},
        )
        .unwrap();
        db.execute(c"BEGIN; INSERT INTO saved VALUES(99); ROLLBACK;", |_| {})
            .unwrap();
    })
    .unwrap();
    assert!(image.flushes > 0);
    assert_eq!(&image.bytes[4 * 1024 * 1024..][..16], &[0; 16]);

    let mut files = MappedDisk::open(&mut image).unwrap();
    with_writable_database(&mut files, |db| {
        assert_value(db, c"SELECT sum(n) FROM saved;", c"17");
    })
    .unwrap();
}
