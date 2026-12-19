#include "sqlite3.h"
#include <stddef.h>
#include <stdint.h>
#include <string.h>

typedef int (*UseDb)(void *, sqlite3 *);

typedef enum { DATABASE, JOURNAL } FileId;

typedef struct {
    int64_t (*size)(void *, FileId);
    int64_t (*read)(void *, FileId, uint64_t, unsigned char *, size_t);
    int (*write)(void *, FileId, uint64_t, const unsigned char *, size_t);
    int (*resize)(void *, FileId, int64_t);
    int (*sync)(void *);
    int writable;
} FileOps;

typedef struct {
    sqlite3_vfs base;
    sqlite3_vfs *parent;
    void *context;
    const FileOps *ops;
    int main_open;
} BlockVfs;

typedef struct {
    sqlite3_file base;
    BlockVfs *vfs;
    FileId id;
    int writable;
    int lock;
} BlockFile;

static const char database[] = "/block.db";
static const char journal[] = "/block.db-journal";

static int file_id(const char *name, FileId *id) {
    if (!name) return 0;
    if (!strcmp(name, database)) *id = DATABASE;
    else if (!strcmp(name, journal)) *id = JOURNAL;
    else return 0;
    return 1;
}

static int io_result(int status, int io_error) {
    if (status == 2) return SQLITE_FULL;
    return status ? io_error : SQLITE_OK;
}

static int close_file(sqlite3_file *file) {
    BlockFile *block = (BlockFile *)file;
    if (block->id == DATABASE) block->vfs->main_open = 0;
    file->pMethods = NULL;
    return SQLITE_OK;
}

static int read_file(sqlite3_file *file, void *data, int size, sqlite3_int64 offset) {
    BlockFile *block = (BlockFile *)file;
    BlockVfs *vfs = block->vfs;
    if (offset < 0 || size < 0) return SQLITE_IOERR_READ;
    if (size == 0) return SQLITE_OK;
    memset(data, 0, (size_t)size);
    int64_t count = vfs->ops->read(vfs->context, block->id, (uint64_t)offset, data, (size_t)size);
    if (count < 0) return SQLITE_IOERR_READ;
    return count == size ? SQLITE_OK : SQLITE_IOERR_SHORT_READ;
}

static int file_size(sqlite3_file *file, sqlite3_int64 *size) {
    BlockFile *block = (BlockFile *)file;
    *size = block->vfs->ops->size(block->vfs->context, block->id);
    return *size < 0 ? SQLITE_IOERR_FSTAT : SQLITE_OK;
}

static int lock_file(sqlite3_file *file, int level) {
    BlockFile *block = (BlockFile *)file;
    if (level > block->lock) block->lock = level;
    return SQLITE_OK;
}

static int unlock_file(sqlite3_file *file, int level) {
    ((BlockFile *)file)->lock = level;
    return SQLITE_OK;
}

static int reserved_lock(sqlite3_file *file, int *reserved) {
    *reserved = ((BlockFile *)file)->lock >= SQLITE_LOCK_RESERVED;
    return SQLITE_OK;
}

static int file_control(sqlite3_file *file, int op, void *arg) {
    (void)file;
    (void)op;
    (void)arg;
    return SQLITE_NOTFOUND;
}

static int characteristics(sqlite3_file *file) {
    return ((BlockFile *)file)->vfs->ops->writable ? 0 : SQLITE_IOCAP_IMMUTABLE;
}

static int sector_size(sqlite3_file *file) {
    (void)file;
    return 4096; /* Journal a full 4 KiB sector on both supported disk geometries. */
}

static int write_file(sqlite3_file *file, const void *data, int size, sqlite3_int64 offset) {
    BlockFile *block = (BlockFile *)file;
    BlockVfs *vfs = block->vfs;
    if (!block->writable) return SQLITE_READONLY;
    if (offset < 0 || size < 0) return SQLITE_IOERR_WRITE;
    if (size == 0) return SQLITE_OK;
    return io_result(vfs->ops->write(vfs->context, block->id, (uint64_t)offset, data, (size_t)size), SQLITE_IOERR_WRITE);
}

static int truncate_file(sqlite3_file *file, sqlite3_int64 length) {
    BlockFile *block = (BlockFile *)file;
    BlockVfs *vfs = block->vfs;
    if (!block->writable) return SQLITE_READONLY;
    if (length < 0) return SQLITE_IOERR_TRUNCATE;
    return io_result(vfs->ops->resize(vfs->context, block->id, length), SQLITE_IOERR_TRUNCATE);
}

static int sync_file(sqlite3_file *file, int flags) {
    (void)flags;
    BlockVfs *vfs = ((BlockFile *)file)->vfs;
    return vfs->ops->writable ? io_result(vfs->ops->sync(vfs->context), SQLITE_IOERR_FSYNC) : SQLITE_OK;
}

static const sqlite3_io_methods methods = {
    .iVersion = 1,
    .xClose = close_file,
    .xRead = read_file,
    .xWrite = write_file,
    .xTruncate = truncate_file,
    .xSync = sync_file,
    .xFileSize = file_size,
    .xLock = lock_file,
    .xUnlock = unlock_file,
    .xCheckReservedLock = reserved_lock,
    .xFileControl = file_control,
    .xSectorSize = sector_size,
    .xDeviceCharacteristics = characteristics,
};

static int open_file(sqlite3_vfs *vfs, const char *name, sqlite3_file *file,
                     int flags, int *out_flags) {
    BlockVfs *block = (BlockVfs *)vfs;
    BlockFile *opened = (BlockFile *)file;
    FileId id;
    file->pMethods = NULL;
    if (!block->context || !file_id(name, &id)) return SQLITE_CANTOPEN;
    int writable = (flags & SQLITE_OPEN_READWRITE) != 0;
    if (writable && !block->ops->writable) return SQLITE_READONLY;
    int exists = block->ops->size(block->context, id) >= 0;
    if (id == DATABASE) {
        if (!exists || !(flags & SQLITE_OPEN_MAIN_DB) || block->main_open) return SQLITE_CANTOPEN;
        block->main_open = 1;
    } else {
        if (!(flags & SQLITE_OPEN_MAIN_JOURNAL)) return SQLITE_CANTOPEN;
        if (!exists) {
            if (!writable || !(flags & SQLITE_OPEN_CREATE)) return SQLITE_CANTOPEN;
            int rc = io_result(block->ops->resize(block->context, JOURNAL, 0), SQLITE_IOERR_WRITE);
            if (rc != SQLITE_OK) return rc;
        } else if (flags & SQLITE_OPEN_EXCLUSIVE) {
            return SQLITE_CANTOPEN;
        }
    }
    opened->vfs = block;
    opened->id = id;
    opened->writable = writable;
    opened->lock = SQLITE_LOCK_NONE;
    file->pMethods = &methods;
    if (out_flags) *out_flags = flags;
    return SQLITE_OK;
}

static int delete_file(sqlite3_vfs *vfs, const char *name, int sync_dir) {
    (void)sync_dir;
    BlockVfs *block = (BlockVfs *)vfs;
    if (!block->context || !block->ops->writable || strcmp(name, journal)) return SQLITE_READONLY;
    int rc = io_result(block->ops->resize(block->context, JOURNAL, -1), SQLITE_IOERR_DELETE);
    // Flush the journal's directory entry before acknowledging the commit.
    return rc == SQLITE_OK ? io_result(block->ops->sync(block->context), SQLITE_IOERR_DIR_FSYNC) : rc;
}

static int access_file(sqlite3_vfs *vfs, const char *name, int flags, int *exists) {
    BlockVfs *block = (BlockVfs *)vfs;
    FileId id;
    *exists = block->context && (flags != SQLITE_ACCESS_READWRITE || block->ops->writable)
        && file_id(name, &id) && block->ops->size(block->context, id) >= 0;
    return SQLITE_OK;
}

static int full_path(sqlite3_vfs *vfs, const char *name, int size, char *path) {
    (void)vfs;
    if (size <= 0 || strlen(name) >= (size_t)size) return SQLITE_CANTOPEN;
    memcpy(path, name, strlen(name) + 1);
    return SQLITE_OK;
}

#if SQLITE_OS_OTHER
static int configure_platform(void) {
    static _Alignas(8) unsigned char heap[1024 * 1024];
    static int configured;
    if (configured) return SQLITE_OK;
    int rc = sqlite3_config(SQLITE_CONFIG_HEAP, heap, (int)sizeof(heap), 64);
    if (rc == SQLITE_OK) configured = 1;
    return rc;
}

static int random_bytes(sqlite3_vfs *vfs, int size, char *output) {
    (void)vfs;
    /* Seed SQLite's demo PRNG from the CPU counter and retain state across calls. */
    static uint64_t state;
    if (state == 0) {
        uint32_t low, high;
        __asm__ volatile ("rdtsc" : "=a"(low), "=d"(high));
        state = ((uint64_t)high << 32) | low | 1;
    }
    for (int i = 0; i < size; ++i) {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        output[i] = (char)state;
    }
    return size;
}

static int sleep_us(sqlite3_vfs *vfs, int microseconds) {
    (void)vfs;
    (void)microseconds;
    return 0;
}

static int current_time(sqlite3_vfs *vfs, double *time) {
    (void)vfs;
    *time = 0;
    return SQLITE_ERROR;
}
#else
static int random_bytes(sqlite3_vfs *vfs, int size, char *output) {
    sqlite3_vfs *parent = ((BlockVfs *)vfs)->parent;
    return parent->xRandomness(parent, size, output);
}

static int sleep_us(sqlite3_vfs *vfs, int microseconds) {
    sqlite3_vfs *parent = ((BlockVfs *)vfs)->parent;
    return parent->xSleep(parent, microseconds);
}

static int current_time(sqlite3_vfs *vfs, double *time) {
    sqlite3_vfs *parent = ((BlockVfs *)vfs)->parent;
    return parent->xCurrentTime(parent, time);
}
#endif

static const sqlite3_vfs vfs_methods = {
    .iVersion = 1, .szOsFile = sizeof(BlockFile), .mxPathname = 64,
    .xOpen = open_file, .xDelete = delete_file, .xAccess = access_file,
    .xFullPathname = full_path, .xRandomness = random_bytes, .xSleep = sleep_us,
    .xCurrentTime = current_time,
};

#if SQLITE_OS_OTHER
int sqlite3_os_init(void) {
    static BlockVfs platform;
    if (!platform.base.zName) {
        platform.base = vfs_methods;
        platform.base.zName = "guest";
    }
    return sqlite3_vfs_register(&platform.base, 1);
}

int sqlite3_os_end(void) { return SQLITE_OK; }
#endif

int blockvfs_with_db(void *context, const FileOps *ops, void *user, UseDb use_db) {
    sqlite3_vfs *parent = NULL;
#if SQLITE_OS_OTHER
    int rc = configure_platform();
    if (rc != SQLITE_OK) return rc;
#else
    parent = sqlite3_vfs_find(NULL);
    if (!parent) return SQLITE_CANTOPEN;
    int rc;
#endif
    char name[64];
    BlockVfs vfs = {
        .base = vfs_methods,
        .parent = parent, .context = context, .ops = ops,
    };
    vfs.base.zName = name;
    sqlite3_snprintf(sizeof(name), name, "block-%p", (void *)&vfs);
    rc = sqlite3_vfs_register(&vfs.base, 0);
    if (rc != SQLITE_OK) return rc;

    sqlite3 *db = NULL;
    int mode = ops->writable ? SQLITE_OPEN_READWRITE : SQLITE_OPEN_READONLY;
    rc = sqlite3_open_v2(database, &db, mode | SQLITE_OPEN_PRIVATECACHE, name);
    if (rc == SQLITE_OK && ops->writable)
        rc = sqlite3_exec(db, "PRAGMA journal_mode=DELETE; PRAGMA synchronous=EXTRA", NULL, NULL, NULL);
    if (rc == SQLITE_OK) rc = use_db(user, db);
    sqlite3_close(db);
    sqlite3_vfs_unregister(&vfs.base);
    return rc;
}

