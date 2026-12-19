bits 16
org 0x7c00

SECTOR_SIZE equ 512
STAGE2_SECTORS equ 4
CHUNK_SECTORS equ 16
CHUNK_BYTES equ CHUNK_SECTORS * SECTOR_SIZE
BUFFER equ 0xa000
KERNEL_LOAD equ 0x200000
RAM_LIMIT equ 0x80000000        ; Above this, the page tables map PCI MMIO.
HEADER_MAGIC equ 'SK64'
HEADER_SIZE equ 16

%macro boot_failure 1
    cli
    mov dx, 0x3f8
    mov al, %1
    out dx, al
%%halt:
    hlt
    jmp %%halt
%endmacro

    cli
    xor ax, ax
    mov ds, ax
    mov es, ax
    mov ss, ax
    mov sp, 0x7c00
    mov [boot_drive], dl
    call init_serial
    call read_lba
    jmp 0:stage2

; Both stages use this EDD read. BIOS can change the packet's sector count.
read_lba:
    mov si, disk_packet
    mov dl, [boot_drive]
    mov ah, 0x42
    sti
    int 0x13
    cli
    jc disk_error
    ret

disk_error:
    boot_failure 'D'

init_serial:
    mov dx, 0x3fb
    mov al, 0x83
    out dx, al
    mov dx, 0x3f8
    mov al, 1
    out dx, al
    inc dx
    xor al, al
    out dx, al
    add dx, 2
    mov al, 3
    out dx, al
    sub dx, 2
    xor al, al
    out dx, al
    ret

align 4
disk_packet:
    db 16, 0
packet_count:
    dw STAGE2_SECTORS
packet_destination:
    dw stage2, 0
packet_lba:
    dq 1
boot_drive:
    db 0

times 510 - ($ - $$) db 0
dw 0xaa55

%include "boot/stage2.asm"
times STAGE2_SECTORS * SECTOR_SIZE - ($ - stage2) db 0

%ifndef KERNEL_IMAGE
    %define KERNEL_IMAGE "build/x86_64-unknown-none/release/kernel"
%endif
payload:
    incbin KERNEL_IMAGE
payload_end:
KERNEL_BYTES equ payload_end - payload
times (KERNEL_BYTES < HEADER_SIZE || KERNEL_BYTES > RAM_LIMIT - KERNEL_LOAD ? -1 : 0) db 0
align SECTOR_SIZE, db 0
; Give SeaBIOS enough sectors to infer geometry even for a tiny payload.
times ($ - $$ < 1024 * 1024 ? 1024 * 1024 - ($ - $$) : 0) db 0
