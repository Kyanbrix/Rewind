#!/usr/bin/env python3
"""Windows test VMs with Secure Boot on and no TPM. Names are free, for example win10 and win11.

  vm.py create win11 --iso Win11.iso   install Windows unattended on a new virtual disk
  vm.py start win11                    start it again
  vm.py wait win11                     wait until Windows answers
  vm.py run win11 'Get-Date'           run PowerShell inside Windows
  vm.py shot win11 out.png             take a screenshot
  vm.py cut win11                      cut the power, then start again
  vm.py off win11                      cut the power and leave it off
"""
import argparse, base64, json, os, shutil, socket, subprocess, sys, time, uuid
from pathlib import Path

HERE = Path(__file__).resolve().parent
OVMF = Path("/usr/share/OVMF")


class VM:
    def __init__(self, name):
        self.dir = HERE / "data" / name
        self.disk = self.dir / "disk.qcow2"

    def create(self, iso):
        if self.dir.exists():
            sys.exit(f"{self.dir} already exists")
        iso = Path(iso).resolve(strict=True)
        self.dir.mkdir(parents=True)
        (self.dir / "iso").write_text(str(iso))
        shutil.copy(OVMF / "OVMF_VARS_4M.ms.fd", self.dir / "vars.fd")
        subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", self.disk, "200G"], check=True)
        self.start()
        # Answers "Press any key to boot from CD".
        for _ in range(20):
            self.qmp("send-key", keys=[{"type": "qcode", "data": "ret"}])
            time.sleep(0.5)

    def tools_iso(self):
        out = self.dir / "tools.iso"
        files = [HERE / f for f in ("autounattend.xml", "agent.ps1", "agent-setup.ps1")]
        files.append(HERE.parent / "step0" / "step0.ps1")
        subprocess.run(["xorriso", "-as", "mkisofs", "-quiet", "-J", "-r", "-V", "TOOLS", "-o", out, *files], check=True)
        return out

    def start(self):
        if self.running():
            sys.exit("already running")
        for s in ("qmp", "serial"):
            (self.dir / s).unlink(missing_ok=True)
        cd = lambda n, path: ["-drive", f"if=none,id=cd{n},media=cdrom,readonly=on,file={path}",
                              "-device", f"ide-cd,drive=cd{n},bus=ide.{n}"]
        subprocess.run([
            "qemu-system-x86_64", "-daemonize", "-pidfile", self.dir / "pid", "-name", self.dir.name,
            "-machine", "q35,smm=on,accel=kvm", "-cpu", "host,hv_relaxed,hv_vapic,hv_time,hv_spinlocks=0x1fff",
            "-smp", "4", "-m", "5G", "-global", "driver=cfi.pflash01,property=secure,value=on",
            "-drive", f"if=pflash,format=raw,unit=0,readonly=on,file={OVMF}/OVMF_CODE_4M.secboot.fd",
            "-drive", f"if=pflash,format=raw,unit=1,file={self.dir}/vars.fd",
            "-drive", f"if=none,id=disk,file={self.disk},format=qcow2,discard=unmap,detect-zeroes=unmap",
            "-device", "ide-hd,drive=disk,bus=ide.0,rotation_rate=1,bootindex=1",
            *cd(1, (self.dir / "iso").read_text()), *cd(2, self.tools_iso()),
            "-nic", "user,model=e1000e", "-device", "qemu-xhci", "-device", "usb-tablet", "-vga", "std", "-display", "none",
            "-serial", f"unix:{self.dir}/serial,server=on,wait=off", "-qmp", f"unix:{self.dir}/qmp,server=on,wait=off",
        ], check=True)

    def running(self):
        try:
            self.qmp("query-status")
            return True
        except OSError:
            return False

    def qmp(self, command, **args):
        with socket.socket(socket.AF_UNIX) as s:
            s.settimeout(10)
            s.connect(str(self.dir / "qmp"))
            f = s.makefile("rw")
            f.readline()
            for c, a in (("qmp_capabilities", {}), (command, args)):
                f.write(json.dumps({"execute": c, "arguments": a}) + "\n")
                f.flush()
                while "event" in (reply := json.loads(f.readline() or '{"error": "closed"}')):
                    pass
                if "error" in reply:
                    raise RuntimeError(reply["error"])
            return reply["return"]

    def off(self):
        self.qmp("quit")
        while self.running():
            time.sleep(0.2)

    def run(self, script, timeout):
        with socket.socket(socket.AF_UNIX) as s:
            s.connect(str(self.dir / "serial"))
            s.settimeout(timeout)
            tag = uuid.uuid4().hex[:8]
            s.sendall(f"{tag} {base64.b64encode(script.encode()).decode()}\n".encode())
            data = b""
            while True:
                chunk = s.recv(65536)
                if not chunk:
                    raise ConnectionError("VM stopped")
                data += chunk
                *lines, data = data.split(b"\n")
                for line in lines:
                    part = line.decode(errors="replace").split()
                    if len(part) == 3 and part[0] == tag:
                        return part[1] == "OK", base64.b64decode(part[2]).decode().rstrip()

    def wait(self, timeout):
        end = time.time() + timeout
        while time.time() < end:
            try:
                return self.run("(Get-CimInstance Win32_OperatingSystem).Caption", 10)[1]
            except TimeoutError:
                pass
        sys.exit("Windows did not answer in time")


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("action", choices=["create", "start", "wait", "run", "shot", "cut", "off"])
    p.add_argument("name")
    p.add_argument("arg", nargs="?")
    p.add_argument("--iso")
    p.add_argument("--timeout", type=int, default=600)
    a = p.parse_args()
    vm = VM(a.name)
    if a.action == "create":
        if not a.iso:
            p.error("create needs --iso")
        vm.create(a.iso)
    elif a.action == "start":
        vm.start()
    elif a.action == "wait":
        print(vm.wait(a.timeout))
    elif a.action == "run":
        ok, text = vm.run(a.arg, a.timeout)
        print(text)
        sys.exit(not ok)
    elif a.action == "shot":
        vm.qmp("screendump", filename=os.path.abspath(a.arg), format="png")
    elif a.action == "cut":
        vm.off()
        vm.start()
    elif a.action == "off":
        vm.off()


if __name__ == "__main__":
    main()
