#!/bin/sh
set -eu

bundle=$(dirname "$0")
boot=${1:-"$bundle/boot.img"}
disk=${2:-"$bundle/sqlite-nvme.img"}

exec qemu-system-x86_64 -machine "${MACHINE:-q35}" -display none -monitor none -serial stdio -no-reboot \
    -drive "if=none,id=boot,format=raw,file=$boot" \
    -device ide-hd,drive=boot,bootindex=0 \
    -drive "if=none,id=nvm,format=raw,file=$disk,cache=writeback" \
    -device nvme,drive=nvm,serial=sqlitekernel \
    -netdev "user,id=net0,restrict=on,hostfwd=tcp:127.0.0.1:${SQL_PORT:-15432}-10.0.2.15:9000" \
    -device virtio-net-pci,netdev=net0,disable-legacy=on
