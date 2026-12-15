"""Compare APFS unlink and detach through the installed FSKit raw adapter.
Uses a new disposable image, never formats an attached device.
"""
import fcntl
import json
import os
from pathlib import Path
import signal
import subprocess as sp
import tempfile
import time

from demo import REPO, raw

SIZE = 384 << 20
MIB = 1 << 20


def probe():
    root = Path(tempfile.mkdtemp(prefix="delete-probe-", dir=REPO / "target"))
    ipc = Path(tempfile.mkdtemp(prefix="obd-ipc-", dir="/private/tmp"))
    proxy = ipc / "proxy"
    volume = ipc / "guest"
    proxy.mkdir()
    volume.mkdir()
    print(root, ipc, flush=True)
    disk = proxy / "disk.raw"
    seed = root / "empty.dmg"
    store = root / "store"
    marker = os.urandom(4096)
    sp.run(["diskutil", "image", "create", "blank", "--format", "RAW",
            "--size", str(SIZE), "--volumeName", "DeleteProbe", str(seed)], check=True)
    if seed.stat().st_size != SIZE:
        raise RuntimeError("unexpected seed size")
    daemon = sp.Popen([REPO / "target/debug/overlaybd-macosd", store, ipc],
                      stdout=sp.DEVNULL, stderr=sp.DEVNULL)

    def cli(*args):
        return json.loads(raw.run(str(REPO / "target/debug/obd"), "--socket",
                                  str(ipc / "control.sock"), *args))

    def sample(stage):
        count = 0
        with disk.open("rb", buffering=0) as stream:
            while data := stream.read(MIB):
                count += data.count(marker)
        allocated = sum(p.stat().st_blocks * 512 for p in (store / "images").rglob("upper.data"))
        print(stage, "markers", count, "upper_bytes", allocated, flush=True)
        return count

    mounted = False
    device = None
    try:
        for _ in range(150):
            if (ipc / "control.sock").exists():
                break
            time.sleep(.1)
        cli("image", "create", "probe", "--size", "384M")
        resource = cli("image", "resource", "probe")["directory"]
        sp.run(["/sbin/mount", "-w", "-F", "-t", "obdraw", resource, proxy], check=True)
        mounted = True
        if disk.stat().st_size != SIZE or not os.path.ismount(proxy):
            raise RuntimeError("unverified proxy")
        with seed.open("rb") as src, disk.open("r+b", buffering=0) as dst:
            while buf := src.read(MIB):
                if buf.count(0) != len(buf):
                    if dst.write(buf) != len(buf):
                        raise IOError("short image write")
                else:
                    dst.seek(len(buf), 1)
            os.fsync(dst.fileno())
        device = raw.attach(disk, volume)
        raw.verify_ownership(disk, device)
        if not os.path.ismount(volume):
            raise RuntimeError("guest did not mount")
        path = volume / "payload"
        with path.open("xb") as out:
            for _ in range(64):
                out.write(marker + os.urandom(MIB - len(marker)))
            out.flush()
            fcntl.fcntl(out, 51)
        time.sleep(2)
        if sample("written") != 64:
            raise RuntimeError("cannot verify payload")
        path.unlink()
        sp.run(["sync"], check=True)
        time.sleep(3)
        sample("deleted")
        raw.detach(disk, device)
        device = None
        sample("detached")
    finally:
        if device:
            raw.detach(disk, device)
        if mounted:
            sp.run(["/sbin/umount", proxy], check=True)
        try:
            cli("image", "delete", "probe")
        finally:
            daemon.send_signal(signal.SIGTERM)
            daemon.wait(timeout=15)
    seed.unlink()
    for name in ("connection.json", "control.sock", "endpoint.lock"):
        (ipc / name).unlink(missing_ok=True)
    proxy.rmdir()
    volume.rmdir()
    ipc.rmdir()


if __name__ == "__main__":
    probe()
