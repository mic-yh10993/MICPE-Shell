# SPDX-License-Identifier: GPL-3.0-or-later
"""Capture QEMU's actual framebuffer at native probe checkpoints, not a mock UI."""
import json
import os
import re
import socket
import subprocess
import time
from pathlib import Path

from PIL import Image, ImageChops, ImageStat


def command(name, **args):
    qmp.write((json.dumps({'execute': name, 'arguments': args}) + '\n').encode())
    while True:
        msg = json.loads(qmp.readline())
        if 'error' in msg:
            raise RuntimeError(msg['error'])
        if 'return' in msg:
            return msg['return']


def capture(name):
    command('screendump', filename=str(work / 'frame.ppm'))
    with Image.open(work / 'frame.ppm') as image:
        image.save(out / f'{name}.png')
        return image.convert('L')


def read_probe():
    # The serial driver itself is optional in PE. A tiny, disposable FAT
    # data disk gives the guest a second channel without networking.
    fat = subprocess.run(['mtype', '-i', fat_image, '::PROBE.LOG'], capture_output=True)
    records = [serial.read_bytes() if serial.exists() else b'', fat.stdout]
    lines = []
    for data in records:
        lines.extend(re.findall(rb'MICPE_TEST [\x20-\x7e]+(?=[\r\n])', data))
    return [line.decode('ascii') for line in lines]


if os.getenv('RUNNER_ENVIRONMENT') != 'github-hosted' or os.getenv('GITHUB_ACTIONS') != 'true':
    raise SystemExit('Use only on a disposable GitHub runner')
work = Path('pe-work').resolve()
out = Path('pe-evidence').resolve()
out.mkdir(exist_ok=True)
serial = work / 'serial.log'
disk = work / 'evidence.img'
with disk.open('xb') as f:
    f.truncate(64 * 1024 * 1024)
subprocess.run(['sfdisk', disk], input=b'label: dos\nstart=2048,type=6\n', check=True)
fat_image = f'{disk}@@1048576'
subprocess.run(['mformat', '-i', fat_image, '-T', '129024', '-v', 'MICPE_CI', '::'], check=True)
subprocess.run(['mcopy', '-i', fat_image, '-', '::MICPE.CI'], input=b'CI\r\n', check=True)
accel = 'kvm' if os.access('/dev/kvm', os.R_OK | os.W_OK) else 'tcg'
print('QEMU acceleration:', accel, flush=True)
sock = work / 'qmp.sock'
proc = subprocess.Popen(['qemu-system-x86_64', '-accel', accel, '-cpu', 'host' if accel == 'kvm' else 'max',
    '-m', '4096', '-smp', '2', '-vga', 'std', '-display', 'none', '-no-reboot', '-nic', 'none',
    '-drive', f'file={disk},format=raw,if=ide,cache=writethrough', '-cdrom', str(work / 'test.iso'),
    '-boot', 'order=d', '-qmp', f'unix:{sock},server=on,wait=off', '-serial', f'file:{serial}'])
start = time.monotonic()
seen = set()
shots = set()
previous = None
try:
    with socket.socket(socket.AF_UNIX) as conn:
        conn.settimeout(12)
        while not sock.exists() and time.monotonic() - start < 10 and proc.poll() is None:
            time.sleep(0.1)
        conn.connect(str(sock))
        qmp = conn.makefile('rwb', buffering=0)
        json.loads(qmp.readline())
        command('qmp_capabilities')
        checkpoint = 0
        while time.monotonic() - start < 480:
            if proc.poll() is not None:
                raise RuntimeError(f'Guest exited early: {proc.returncode}')
            if checkpoint < 18:
                command('send-key', keys=[{'type': 'qcode', 'data': 'spc'}])
            if checkpoint % 80 == 0:
                capture('last-frame')
                if checkpoint and not seen:
                    # Tell a loader error apart from a guest timeout early.
                    text = subprocess.run(['tesseract', out / 'last-frame.png', 'stdout', '--psm', '11'],
                                          capture_output=True, text=True, timeout=10).stdout
                    if re.search(r'CDBOOT:|No bootable device|BOOTMGR is missing', text, re.I):
                        raise RuntimeError('BIOS boot failed; see last-frame.png')
            checkpoint += 1
            for line in read_probe():
                if line in seen:
                    continue
                seen.add(line)
                entry = f'{time.monotonic() - start:.1f}s {line}'
                print(entry, flush=True)
                with (out / 'probe.log').open('a') as log:
                    print(entry, file=log)
                match = re.fullmatch(r'MICPE_TEST SHOT ([a-z0-9_-]+)', line)
                if match:
                    name = match[1]
                    image = capture(name)
                    spread = ImageStat.Stat(image).stddev[0]
                    if min(image.size) < 480 or spread < 5:
                        raise RuntimeError(f'{name}: blank or undersized frame')
                    if previous is not None:
                        diff = ImageChops.difference(image, previous)
                        pixels = sum(diff.histogram()[24:])
                        print(f'{name}: {image.size}, changed pixels={pixels}', flush=True)
                        if pixels < 1000:
                            raise RuntimeError(f'{name}: no visible interaction')
                    previous = image
                    shots.add(name)
                if line.startswith('MICPE_TEST FAIL'):
                    capture('failure')
                    raise RuntimeError(line)
                if line == 'MICPE_TEST PASS':
                    missing = {'desktop', 'start', 'explorer', 'menu'} - shots
                    if missing:
                        raise RuntimeError(f'No framebuffer evidence for {missing}')
                    print('PE boot and interactions passed:', os.environ['GITHUB_SHA'])
                    raise SystemExit(0)
            time.sleep(0.25)
        capture('timeout')
        raise RuntimeError('Timed out waiting for PE probe')
finally:
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=8)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
