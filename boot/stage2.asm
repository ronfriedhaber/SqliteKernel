SMAP equ 0x534d4150

bits 16
stage2:
    call find_kernel_ram
    in al, 0x92                ; Enable A20 before copying above 1 MiB.
    and al, 0xfe
    or al, 2
    out 0x92, al
    mov word [packet_destination], BUFFER
    mov dword [packet_lba], 1 + STAGE2_SECTORS

read_chunk:
    mov eax, [remaining]
    cmp eax, CHUNK_BYTES
    jbe .size_ready
    mov eax, CHUNK_BYTES
.size_ready:
    mov [copy_bytes], eax
    add eax, SECTOR_SIZE - 1  ; Round the disk read up to whole sectors.
    shr eax, 9
    mov [chunk_sectors], ax
    mov [packet_count], ax
    call read_lba

    ; The BIOS fills low RAM in real mode. A flat segment can reach the destination.
    lgdt [gdtr]
    mov eax, cr0
    or al, 1
    mov cr0, eax
    jmp CODE32:copy_chunk

bits 32
copy_chunk:
    mov ax, DATA32
    mov ds, ax
    mov es, ax
    mov esi, BUFFER
    mov edi, [destination]
    mov ecx, [copy_bytes]     ; Copy only the actual bytes on the final read.
    cld
    rep movsb
    mov [destination], edi
    jmp CODE16:leave_protected

bits 16
leave_protected:
    mov ax, DATA16
    mov ds, ax
    mov es, ax
    mov ss, ax
    mov eax, cr0
    and al, 0xfe
    mov cr0, eax
    jmp 0:resume_real

resume_real:
    xor ax, ax
    mov ds, ax
    mov es, ax
    mov ss, ax
    movzx eax, word [chunk_sectors]
    add [packet_lba], eax
    adc dword [packet_lba + 4], 0
    mov eax, [copy_bytes]
    sub [remaining], eax
    jnz read_chunk

    ; Identity-map the first 4 GiB with 2 MiB pages.
    cld
    mov di, 0x1000
    mov cx, 0x6000 / 4
    xor eax, eax
    rep stosd
    mov word [0x1000], 0x2003
    mov word [0x2000], 0x3003
    mov word [0x2008], 0x4003
    mov word [0x2010], 0x5003
    mov word [0x2018], 0x6003
    mov di, 0x3000
    mov eax, 0x83
    mov cx, 2048
.page:
    cmp di, 0x5000
    jne .store
    or al, 0x10               ; Disable caching for the PCI aperture.
.store:
    stosd
    add di, 4
    add eax, 0x200000
    loop .page

    lgdt [gdtr]
    mov eax, cr0
    or al, 1
    mov cr0, eax
    jmp CODE32:enter_long_mode

; Find a usable E820 RAM range containing the complete on-disk payload.
find_kernel_ram:
    xor ebx, ebx
.next:
    mov eax, 0xe820
    mov edx, SMAP
    mov ecx, 24
    mov di, memory_entry
    mov dword [di + 20], 1
    sti
    int 0x15
    cli
    jc .failed
    cmp eax, SMAP
    jne .failed
    cmp ecx, 20
    jb .failed
    cmp dword [di + 16], 1
    jne .skip
    test byte [di + 20], 1
    jz .skip
    cmp dword [di + 4], 0
    jne .skip
    mov eax, [di]
    cmp eax, KERNEL_LOAD
    ja .skip
    xor edx, edx
    add eax, [di + 8]
    adc edx, [di + 12]
    jc .cap
    test edx, edx
    jnz .cap
    cmp eax, RAM_LIMIT
    jbe .check
.cap:
    mov eax, RAM_LIMIT
.check:
    cmp eax, KERNEL_LOAD + KERNEL_BYTES
    jb .skip
    mov [usable_end], eax
    ret
.skip:
    test ebx, ebx
    jnz .next
.failed:
    boot_failure 'M'

bits 32
enter_long_mode:
    mov ax, DATA32
    mov ds, ax
    mov es, ax
    mov ss, ax

    ; The linker header supplies the entry address and zero-fill range.
    cmp dword [KERNEL_LOAD], HEADER_MAGIC
    jne .bad_header
    mov ebx, [KERNEL_LOAD + 4]
    cmp ebx, KERNEL_LOAD + HEADER_SIZE
    jb .bad_header
    cmp ebx, [destination]
    jae .bad_header
    mov edi, [KERNEL_LOAD + 8]
    cmp edi, [destination]
    jb .bad_header
    mov ebp, [KERNEL_LOAD + 12]
    cmp ebp, edi
    jbe .bad_header
    cmp ebp, [usable_end]
    ja .bad_header
    test ebp, 15
    jnz .bad_header
    mov ecx, ebp
    sub ecx, edi
    xor eax, eax
    rep stosb

    mov eax, cr4
    or eax, (1 << 5) | (1 << 9) | (1 << 10) ; PAE and SSE support for C.
    mov cr4, eax
    mov eax, 0x1000
    mov cr3, eax
    mov ecx, 0xc0000080       ; EFER
    rdmsr
    or eax, 1 << 8            ; LME
    wrmsr
    mov eax, cr0
    and eax, ~((1 << 2) | (1 << 3)) ; Enable the hardware FPU.
    or eax, 1 << 1
    or eax, 1 << 31           ; Paging
    mov cr0, eax
    jmp CODE64:long_mode
.bad_header:
    boot_failure 'K'

bits 64
long_mode:
    mov esp, ebp              ; Stack top at the end of the zero-fill range.
    fninit
    ldmxcsr [abs mxcsr_default]
    mov eax, ebx
    call rax
    boot_failure 'K'

align 8
gdt:
    dq 0
    CODE32 equ $ - gdt
    dq 0x00cf9a000000ffff
    DATA32 equ $ - gdt
    dq 0x00cf92000000ffff
    CODE16 equ $ - gdt
    dq 0x00009a000000ffff
    DATA16 equ $ - gdt
    dq 0x000092000000ffff
    CODE64 equ $ - gdt
    dq 0x00af9a000000ffff
gdtr:
    dw gdtr - gdt - 1
    dd gdt

align 4
mxcsr_default: dd 0x1f80
remaining:     dd KERNEL_BYTES
destination:   dd KERNEL_LOAD
copy_bytes:    dd 0
usable_end:    dd 0
memory_entry:  times 24 db 0
chunk_sectors: dw 0
