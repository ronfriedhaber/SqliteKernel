# SqliteKernel (WIP)

<img src="assets/preview0.png" alt="SqliteKernel shell running a SQL query" width="740">

*Inspired by MirageOS*

SqliteKernel is an independent research project developing a Relational DBMS-as-Kernel. It's an x86_64 system with basic NVMe and Ethernet card drivers.
Subsequently, the library is embedded, run, and exposed through a TCP/IP interface.

## Features
* Durable (looking at you, fsync!) ACID DBMS using widely tested and deployed code (> 1e9 devices).
* Concise image — custom-built microkernel.
* Written in Rust — a couple of steps towards memory safety.

## Booting (Legacy)
SqliteKernel boots through a two-stage legacy BIOS loader. The BIOS loads the boot sector into memory at 0x7C00 and executes it in 16-bit real mode.

The first stage uses BIOS Extended Disk Drive services to load the second stage, which verifies that the kernel fits in usable physical memory using the BIOS E820 memory map.
The second stage reads the kernel image into a memory buffer in chunks of up to 8 KiB, switching to 32-bit protected mode after each read to copy the chunk to its destination.

Once loaded, the loader zeroes the linker-defined .bss region, maps the first 4 GiB of physical address space, enables long mode,
initializes `rsp`, and calls the Rust kernel’s _start entry point.
## PCIe
I use the [OSDev PCI Express page](https://wiki.osdev.org/PCI_Express) as a reference. 

## SQLite dependency on libc
Using Codex, I found that SQLite assumes the following OS-provided functions are available.

| Purpose | Functions |
| --- | --- |
| Memory | `memcpy`, `memmove`, `memset`, `memcmp`, `memchr` |
| Strings | `strlen`, `strcmp`, `strncmp`, `strchr`, `strrchr`, `strspn`, `strcspn` |
| Math | `fabs` |

Those functions are reimplemented in `crates/sqlite-vfs/homebrewlibc.c` using libc's implementation as a reference.

## SQLite VFS implementation
> "the SQLite OS portability layer or "VFS" - the module at the bottom of the SQLite implementation stack that provides portability across operating systems."  - vfs.html.

The kernel implements most of the VFS interface functions.



## Contact
`pub at [github username] dot com`.

## Build & Run Locally
```sh
git submodule update --init
make
```
