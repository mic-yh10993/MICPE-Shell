# SPDX-License-Identifier: GPL-3.0-or-later
"""Overlay this run's native binaries onto an isolated, stripped MICPE 536 copy."""
import os
import re
import shutil
import subprocess
from pathlib import Path


def run(*args, **options):
    return subprocess.run(args, check=True, **options)


def listing():
    paths = subprocess.check_output(['wimlib-imagex', 'dir', wim, '1'], text=True)
    return {p.lower(): p for p in paths.splitlines() if p.startswith('/')}


if os.getenv('RUNNER_ENVIRONMENT') != 'github-hosted' or os.getenv('GITHUB_ACTIONS') != 'true':
    raise SystemExit('Use only on a disposable GitHub runner')

work = Path('pe-work').resolve()
media = work / 'iso'
run('7z', 'x', '-bd', '-bso0', work / 'base.iso', f'-o{media}')
wim = next(p for p in media.rglob('*') if p.name.lower() == 'boot.wim')
wim.chmod(0o600)
paths = listing()
root = '/windows/system32'
package = root + '/micpe/micpe-shell'
prep = paths[root + '/prep.cmd']
if package + '/micpe-shell.exe' not in paths or root + '/shell-launch.exe' not in paths:
    raise SystemExit('Unexpected baseline layout')

# Keep the Windows-supplied CRT (ucrtbase, msvcrt, msvcp_win). Remove the
# redistributable and managed/XAML activation paths in BOTH architectures.
forbidden = re.compile(
    r'(?:explorer|logonui|shellexperiencehost|startmenuexperiencehost|applicationframehost)\.exe|'
    r'(?:mscoree|mscoreei|coreclr|clr|hostfxr|hostpolicy|windows\.ui\.xaml|microsoft\.ui\.xaml|'
    r'microsoft\.windowsappruntime[^/]*|vcruntime\d+\w*|msvc[pr]\d+\w*|concrt\d+\w*|vcomp\d+\w*)\.dll')


def excluded(key):
    if key.endswith('/msvcp110_win.dll'):
        return False  # Windows component, not the VC redistributable
    return (key in {'/windows/microsoft.net', '/program files/dotnet', '/program files (x86)/dotnet',
                    '/program files/windowsapps'} or forbidden.fullmatch(key.rsplit('/', 1)[-1]))


remove = [p for p in paths if excluded(p)] + [package]
remove += [p for p in (root + '/taskmgr.exe',) if p in paths]
commands = []
for key in sorted(set(remove)):
    if not any(str(parent) in remove for parent in Path(key).parents):
        if '"' in key or '\n' in key:
            raise ValueError('Bad baseline path')
        print('strip:', paths[key])
        commands.append(f'delete --recursive "{paths[key]}"')

overlay = work / 'overlay'
system = overlay / paths[root].lstrip('/')
shell = overlay / paths[package].lstrip('/')
shell.mkdir(parents=True)
for name in ('Shell', 'TaskMgr', 'Settings', 'Panels', 'Archive', 'Explorer'):
    binary = f'MICPE-{name}.exe'
    src = Path('staging' if name == 'Shell' else 'target/release') / binary
    shutil.copyfile(src, shell / binary)
for src in ('shell-core/MICPEShellthemes.mic', 'packaging/wallpaper.jpg', 'common/src/fluent_data.bin'):
    shutil.copy(src, shell)
# A single overlay tree preserves the two NTFS hard-link groups. Never
# leave the old alias pointing at the release that was in the original WIM.
os.link(shell / 'MICPE-Shell.exe', system / 'explorer.exe')
os.link(shell / 'MICPE-TaskMgr.exe', system / 'Taskmgr.exe')
shutil.copyfile('staging/pe-probe.exe', system / 'pe-probe.exe')
(system / 'micpe-ci.txt').write_text(os.environ['GITHUB_SHA'])
original = subprocess.check_output(['wimlib-imagex', 'extract', wim, '1', prep, '--to-stdout'])
if b'\0' in original[:100] or not original.strip():
    raise SystemExit('Unexpected prep.cmd encoding')
# shell-launch runs prep hidden AFTER it starts MICPE-Shell -winpe. Do not
# replace the real PECMD/startup chain with an artificial desktop launcher.
(system / Path(prep).name).write_bytes(b'@start "" /b X:\\Windows\\System32\\pe-probe.exe\r\n' + original)
commands.append(f'add "{overlay}" /')
run('wimlib-imagex', 'update', wim, '1', input='\n'.join(commands) + '\n', text=True, stdout=subprocess.DEVNULL)
updated = listing()
remaining = [p for p in updated if excluded(p) and p != root + '/explorer.exe']
if remaining:
    raise SystemExit(f'Unexpected components still present: {remaining}')
for f in shell.iterdir():
    embedded = subprocess.check_output(['wimlib-imagex', 'extract', wim, '1', updated[package + '/' + f.name.lower()], '--to-stdout'])
    if f.read_bytes() != embedded:
        raise SystemExit(f'Embedded file mismatch: {f.name}')
for alias in ('explorer.exe', 'Taskmgr.exe'):
    embedded = subprocess.check_output(['wimlib-imagex', 'extract', wim, '1', updated[root + '/' + alias.lower()], '--to-stdout'])
    if (system / alias).read_bytes() != embedded:
        raise SystemExit(f'Alias does not match the current build: {alias}')
print('Verified embedded shell package:', os.environ['GITHUB_SHA'], flush=True)

# MICPE 536 uses oscdimg -u2 -udfver102. Plain ISO9660/Joliet leaves
# etfsboot at "CDBOOT: Couldn't find BOOTMGR". Keep a UDF bridge and the
# original BIOS loader; never guess an arbitrary 4 KiB image. CI only.
files = {p.relative_to(media).as_posix().lower(): p for p in media.rglob('*') if p.is_file()}
for key in ('bootmgr', 'boot/etfsboot.com', 'boot/bcd', 'boot/boot.sdi', 'sources/boot.wim'):
    print('boot file:', files[key].relative_to(media), files[key].stat().st_size)
iso = work / 'test.iso'
boot = files['boot/etfsboot.com'].relative_to(media)
run('genisoimage', '-quiet', '-udf', '-iso-level', '3', '-J', '-joliet-long', '-l', '-D', '-N', '-d',
    '-V', 'MICPE', '-b', str(boot), '-no-emul-boot', '-boot-load-size', '8', '-o', iso, media)
bootmgr = subprocess.check_output(['7z', 'x', '-tUdf', '-so', iso, files['bootmgr'].name])
if not bootmgr or bootmgr != files['bootmgr'].read_bytes():
    raise SystemExit('UDF bootmgr does not match the original')
