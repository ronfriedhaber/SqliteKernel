#![no_std]

mod files;

use block::{BlockDevice, Region};
use core::{
    ffi::{CStr, c_char, c_int, c_void},
    marker::PhantomData,
};
pub use files::MappedDisk;

type UseDb = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int;
type OnRow = unsafe extern "C" fn(*mut c_void, c_int, *mut *mut c_char, *mut *mut c_char) -> c_int;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum FileId {
    Database,
    Journal,
}

enum Status {
    Io = 1,
    Full = 2,
}

trait Storage {
    const WRITABLE: bool;
    fn size(&self, id: FileId) -> Option<u64>;
    fn read(&mut self, id: FileId, offset: u64, data: &mut [u8]) -> Result<usize, Status>;
    fn write(&mut self, _: FileId, _: u64, _: &[u8]) -> Result<(), Status> {
        Err(Status::Io)
    }
    fn resize(&mut self, _: FileId, _: Option<u64>) -> Result<(), Status> {
        Err(Status::Io)
    }
    fn sync(&mut self) -> Result<(), Status> {
        Err(Status::Io)
    }
}

impl<D: BlockDevice> Storage for Region<'_, D> {
    const WRITABLE: bool = false;

    fn size(&self, id: FileId) -> Option<u64> {
        (id == FileId::Database).then(|| self.byte_len())
    }

    fn read(&mut self, _: FileId, offset: u64, data: &mut [u8]) -> Result<usize, Status> {
        self.read_at(offset, data).map_err(|_| Status::Io)
    }
}

type Size = unsafe extern "C" fn(*mut c_void, FileId) -> i64;
type Read = unsafe extern "C" fn(*mut c_void, FileId, u64, *mut u8, usize) -> i64;
type Write = unsafe extern "C" fn(*mut c_void, FileId, u64, *const u8, usize) -> c_int;
type Resize = unsafe extern "C" fn(*mut c_void, FileId, i64) -> c_int;
type Sync = unsafe extern "C" fn(*mut c_void) -> c_int;

#[repr(C)]
struct FileOps {
    size: Size,
    read: Read,
    write: Write,
    resize: Resize,
    sync: Sync,
    writable: c_int,
}

unsafe extern "C" {
    fn blockvfs_with_db(
        context: *mut c_void,
        ops: *const FileOps,
        user: *mut c_void,
        use_db: UseDb,
    ) -> c_int;
    fn sqlite3_exec(
        db: *mut c_void,
        sql: *const c_char,
        on_row: OnRow,
        user: *mut c_void,
        error: *mut *mut c_char,
    ) -> c_int;
    fn sqlite3_errmsg(db: *mut c_void) -> *const c_char;
    fn sqlite3_get_autocommit(db: *mut c_void) -> c_int;
}

fn operations<S: Storage>() -> FileOps {
    // These callbacks borrow the Rust storage exclusively for one C connection.
    unsafe extern "C" fn size<S: Storage>(context: *mut c_void, id: FileId) -> i64 {
        let storage = unsafe { &*context.cast::<S>() };
        storage
            .size(id)
            .and_then(|len| i64::try_from(len).ok())
            .unwrap_or(-1)
    }
    unsafe extern "C" fn read<S: Storage>(
        context: *mut c_void,
        id: FileId,
        offset: u64,
        data: *mut u8,
        len: usize,
    ) -> i64 {
        let storage = unsafe { &mut *context.cast::<S>() };
        let data = unsafe { core::slice::from_raw_parts_mut(data, len) };
        storage
            .read(id, offset, data)
            .map_or(-1, |count| count as i64)
    }
    unsafe extern "C" fn write<S: Storage>(
        context: *mut c_void,
        id: FileId,
        offset: u64,
        data: *const u8,
        len: usize,
    ) -> c_int {
        let storage = unsafe { &mut *context.cast::<S>() };
        let data = unsafe { core::slice::from_raw_parts(data, len) };
        storage
            .write(id, offset, data)
            .map_or_else(|err| err as c_int, |()| 0)
    }
    unsafe extern "C" fn resize<S: Storage>(context: *mut c_void, id: FileId, len: i64) -> c_int {
        let storage = unsafe { &mut *context.cast::<S>() };
        storage
            .resize(id, u64::try_from(len).ok())
            .map_or_else(|err| err as c_int, |()| 0)
    }
    unsafe extern "C" fn sync<S: Storage>(context: *mut c_void) -> c_int {
        let storage = unsafe { &mut *context.cast::<S>() };
        storage.sync().map_or_else(|err| err as c_int, |()| 0)
    }
    FileOps {
        size: size::<S>,
        read: read::<S>,
        write: write::<S>,
        resize: resize::<S>,
        sync: sync::<S>,
        writable: c_int::from(S::WRITABLE),
    }
}

/// Open a read-only connection for the duration of the callback.
/// The region must contain a complete database image and stay immutable.
pub fn with_database<D: BlockDevice, F: for<'db> FnMut(&mut Database<'db>)>(
    region: &mut Region<'_, D>,
    use_db: F,
) -> Result<(), c_int> {
    i64::try_from(region.byte_len()).map_err(|_| 18)?;
    with_storage(region, use_db)
}

/// The disk is reserved for this connection for the duration of the callback.
pub fn with_writable_database<D: BlockDevice, F: for<'db> FnMut(&mut Database<'db>)>(
    disk: &mut MappedDisk<'_, D>,
    use_db: F,
) -> Result<(), c_int> {
    with_storage(disk, use_db)
}

fn with_storage<S: Storage, F: for<'db> FnMut(&mut Database<'db>)>(
    storage: &mut S,
    mut use_db: F,
) -> Result<(), c_int> {
    unsafe extern "C" fn call<F: for<'db> FnMut(&mut Database<'db>)>(
        user: *mut c_void,
        db: *mut c_void,
    ) -> c_int {
        let use_db = unsafe { &mut *user.cast::<F>() };
        use_db(&mut Database(db, PhantomData));
        0
    }
    let ops = operations::<S>();
    let rc = unsafe {
        blockvfs_with_db(
            (storage as *mut S).cast(),
            &ops,
            (&mut use_db as *mut F).cast(),
            call::<F>,
        )
    };
    if rc == 0 { Ok(()) } else { Err(rc) }
}

pub struct Database<'db>(*mut c_void, PhantomData<fn(&'db ()) -> &'db ()>);
pub struct Row<'a>(&'a [*mut c_char]);

impl Row<'_> {
    pub fn values(&self) -> impl Iterator<Item = Option<&CStr>> + '_ {
        self.0
            .iter()
            .map(|&value| (!value.is_null()).then(|| unsafe { CStr::from_ptr(value) }))
    }
}

impl Database<'_> {
    pub fn is_autocommit(&self) -> bool {
        unsafe { sqlite3_get_autocommit(self.0) != 0 }
    }

    pub fn execute<F: FnMut(Row<'_>)>(&mut self, sql: &CStr, mut on_row: F) -> Result<(), c_int> {
        unsafe extern "C" fn row<F: FnMut(Row<'_>)>(
            user: *mut c_void,
            count: c_int,
            values: *mut *mut c_char,
            _: *mut *mut c_char,
        ) -> c_int {
            if count > 0 && !values.is_null() {
                let on_row = unsafe { &mut *user.cast::<F>() };
                let values = unsafe { core::slice::from_raw_parts(values, count as usize) };
                on_row(Row(values));
            }
            0
        }
        let rc = unsafe {
            sqlite3_exec(
                self.0,
                sql.as_ptr(),
                row::<F>,
                (&mut on_row as *mut F).cast(),
                core::ptr::null_mut(),
            )
        };
        if rc == 0 { Ok(()) } else { Err(rc) }
    }

    pub fn error_message(&self) -> &CStr {
        unsafe { CStr::from_ptr(sqlite3_errmsg(self.0)) }
    }
}
