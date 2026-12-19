import pathlib
import subprocess
import sys
import tarfile
import tempfile

tools = pathlib.Path(__file__).resolve().parent
build = tools.parent / "build"
release = build / "sqlitekernel-qemu.tar.gz"


def release_metadata(member):
    member.uid = member.gid = 0
    member.uname = member.gname = ""
    return member


with tempfile.TemporaryDirectory(dir=build) as work:
    work = pathlib.Path(work)
    demo = work / "sqlite-nvme.img"
    subprocess.run([sys.executable, tools / "demo-disk.py", demo], check=True)
    archive = work / release.name
    with tarfile.open(archive, "w:gz") as bundle:
        bundle.add(build / "boot.img", "sqlitekernel/boot.img", filter=release_metadata)
        bundle.add(demo, "sqlitekernel/sqlite-nvme.img", filter=release_metadata)
        bundle.add(tools / "run-qemu.sh", "sqlitekernel/run.sh", filter=release_metadata)
    archive.replace(release)

print("build/" + release.name)
