# MICPE-Shell CI screenshots: run the built components on the Windows runner, capture each surface,
# and verify hard-call link launches (explorer.exe/taskmgr.exe -> MICPE-Shell.exe) start cleanly.
# Single component + dll: every surface is MICPE-Shell.exe --component <name> in its own process.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type @'
using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.ComTypes;
using System.Text;
public static class U32 {
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int w, int ht, uint flags);
  [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint dx, uint dy, uint data, IntPtr extra);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, IntPtr extra);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern bool SystemParametersInfo(int action, int param, string value, int flags);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  public struct RECT { public int Left, Top, Right, Bottom; }
  public static int[] WindowSize(IntPtr h) { RECT r; GetWindowRect(h, out r); return new int[] { Math.Max(1, r.Right - r.Left), Math.Max(1, r.Bottom - r.Top) }; }
  private delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] private static extern bool EnumWindows(EnumProc cb, IntPtr l);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] private static extern int GetClassName(IntPtr h, StringBuilder s, int max);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] private static extern int GetWindowText(IntPtr h, StringBuilder s, int max);
  public static IntPtr FindByClass(string cls) {
    IntPtr found = IntPtr.Zero;
    EnumWindows((h, l) => {
      var sb = new StringBuilder(256);
      GetClassName(h, sb, sb.Capacity);
      if (sb.ToString() == cls) { found = h; return false; }
      return true;
    }, IntPtr.Zero);
    return found;
  }
  public static IntPtr FindByTitle(string title) {
    IntPtr found = IntPtr.Zero;
    EnumWindows((h, l) => {
      var sb = new StringBuilder(256);
      GetWindowText(h, sb, sb.Capacity);
      if (sb.ToString() == title) { found = h; return false; }
      return true;
    }, IntPtr.Zero);
    return found;
  }
  public static void MinimizeOthers(IntPtr keep) {
    EnumWindows((h, l) => {
      if (h == keep) return true;
      if (!IsWindowVisible(h)) return true;
      var sb = new StringBuilder(256);
      GetWindowText(h, sb, sb.Capacity);
      if (sb.Length == 0) return true; // untitled helper windows (taskbar, tooltips): leave alone
      ShowWindow(h, 6); // SW_MINIMIZE: the desktop is bottom-most, so anything up covers it
      return true;
    }, IntPtr.Zero);
  }
  public static void MinimizeByClass(string cls) {
    EnumWindows((h, l) => {
      var sb = new StringBuilder(256);
      GetClassName(h, sb, sb.Capacity);
      if (sb.ToString() == cls) { ShowWindow(h, 6); } // SW_MINIMIZE: keep runner terminals out of desktop/taskbar shots
      return true;
    }, IntPtr.Zero);
  }
  public static void SaveStream(object stream, string path) {
    var s = (IStream)stream;
    using (var fs = File.Create(path)) {
      byte[] buf = new byte[81920];
      while (true) {
        IntPtr read = Marshal.AllocHGlobal(sizeof(int));
        try {
          s.Read(buf, buf.Length, read);
          int n = Marshal.ReadInt32(read);
          if (n <= 0) break;
          fs.Write(buf, 0, n);
        } finally { Marshal.FreeHGlobal(read); }
      }
    }
  }
}
'@
[U32]::SetProcessDPIAware() | Out-Null

$shots = Join-Path (Get-Location) 'screenshots'
New-Item -ItemType Directory -Force $shots | Out-Null
$log = Join-Path $shots 'link-launch.log'
"" | Set-Content $log

$install = Join-Path $env:SystemRoot 'System32\MICPE\MICPE-Shell'
New-Item -ItemType Directory -Force $install | Out-Null
Copy-Item 'target/release/MICPE-Shell.exe' $install -Force
Copy-Item 'target/release/MICPE_ShellHook.dll' (Join-Path $install 'MICPE-ShellHook.dll') -Force
$shell = Join-Path $install 'MICPE-Shell.exe'

# Prove the no-DWM Win11 caption fallback in CI: force the self-painted caption for every shot
$env:MICPE_FORCE_CUSTOM_CAPTION = '1'

# Chinese UI + light theme defaults for the captures
$cfg = Join-Path $env:ProgramData 'MICPE-Shell'
New-Item -ItemType Directory -Force $cfg | Out-Null
Set-Content (Join-Path $cfg 'lang.txt') 'zh'

# A high-contrast wallpaper, so the panels' rounded corners and translucency are visible in the shots
$sb = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$wp = New-Object System.Drawing.Bitmap $sb.Width, $sb.Height
$wg = [System.Drawing.Graphics]::FromImage($wp)
$wg.Clear([System.Drawing.Color]::FromArgb(10, 60, 140))
foreach ($band in @(@(0, 240, 120, 30), @(1, 20, 160, 200), @(2, 250, 200, 40))) {
  $brush = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb($band[1], $band[2], $band[3]))
  $off = $band[0] * [int]($sb.Width / 3)
  $wg.FillPolygon($brush, @((New-Object System.Drawing.Point $off, $sb.Height), (New-Object System.Drawing.Point ($off + [int]($sb.Width / 2)), 0), (New-Object System.Drawing.Point ($off + [int]($sb.Width / 2) + 180), 0), (New-Object System.Drawing.Point ($off + 180), $sb.Height)))
  $brush.Dispose()
}
$wg.Dispose()
$wpPath = Join-Path $env:RUNNER_TEMP 'micpe-wallpaper.bmp'
$wp.Save($wpPath, [System.Drawing.Imaging.ImageFormat]::Bmp)
$wp.Dispose()
Set-ItemProperty 'HKCU:\Control Panel\Desktop' WallpaperStyle 10
Set-ItemProperty 'HKCU:\Control Panel\Desktop' TileWallpaper 0
[U32]::SystemParametersInfo(20, 0, $wpPath, 3) | Out-Null
Start-Sleep -Seconds 2

function Capture([string]$name) {
  $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
  $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen($b.X, $b.Y, 0, 0, $b.Size)
  $g.Dispose()
  $path = Join-Path $shots $name
  $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
  $bmp.Dispose()
  Write-Host "shot $name"
}

function Capture-Window([IntPtr]$h, [string]$name) {
  $size = [U32]::WindowSize($h)
  $bmp = New-Object System.Drawing.Bitmap $size[0], $size[1]
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $dc = $g.GetHdc()
  [U32]::PrintWindow($h, $dc, 2) | Out-Null # PW_RENDERFULLCONTENT: the window's own pixels, even under runner terminals
  $g.ReleaseHdc($dc)
  $g.Dispose()
  $bmp.Save((Join-Path $shots $name), [System.Drawing.Imaging.ImageFormat]::Png)
  $bmp.Dispose()
  Write-Host "shot $name"
}

function Wait-Window([string]$class, [int]$timeoutSec = 25) {
  $deadline = (Get-Date).AddSeconds($timeoutSec)
  while ((Get-Date) -lt $deadline) {
    $h = [U32]::FindByClass($class)
    if ($h -ne [IntPtr]::Zero) { return $h }
    Start-Sleep -Milliseconds 300
  }
  return [IntPtr]::Zero
}

function Wait-Title([string]$title, [int]$timeoutSec = 25) {
  $deadline = (Get-Date).AddSeconds($timeoutSec)
  while ((Get-Date) -lt $deadline) {
    $h = [U32]::FindByTitle($title)
    if ($h -ne [IntPtr]::Zero) { return $h }
    Start-Sleep -Milliseconds 300
  }
  return [IntPtr]::Zero
}

$script:missing = @()
function Shot-App([string]$exe, [string[]]$argv, [string]$class, [string]$shot, [bool]$maximize = $false) {
  $errLog = Join-Path $shots ($shot -replace '\.png$', '-stderr.log')
  $p = Start-Process -FilePath $exe -ArgumentList $argv -PassThru -RedirectStandardError $errLog
  try {
    $h = Wait-Window $class
    if ($h -eq [IntPtr]::Zero) {
      $state = if ($p.HasExited) { "process exited with code $($p.ExitCode)" } else { "process running, no window" }
      Add-Content $log "MISSING $shot : window class $class did not appear ($state)"
      $script:missing += $shot
      Capture ($shot -replace '\.png$', '-timeout.png')
      return
    }
    if ($maximize) {
      # framed windows sit centred at a fixed size (not maximised), so their rounded corners show
      $sb2 = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
      $ww = [Math]::Min(1180, $sb2.Width - 120); $wh = [Math]::Min(780, $sb2.Height - 120)
      [U32]::SetWindowPos($h, [IntPtr]::Zero, [int](($sb2.Width - $ww) / 2), [int](($sb2.Height - $wh) / 2), $ww, $wh, 0x0040) | Out-Null
    }
    [U32]::SetForegroundWindow($h) | Out-Null
    Start-Sleep -Seconds 2
    Capture $shot
    Add-Content $log "OK $shot"
  } finally {
    if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    Start-Sleep -Seconds 1
  }
}

# File manager: This PC, then the Recycle Bin view in the same window logic
Shot-App $shell @('--component','explorer') 'RustExplorer' 'explorer-thispc.png' $true
Shot-App $shell @('--component','explorer','--bin') 'RustExplorer' 'explorer-recycle.png' $true

# Desktop icons: This PC / Recycle Bin must show icons, not bare text (the PE blank-icon failure).
# Our desktop window is titled rs-desktop; raise it over the runner's own desktop for the shot.
$p = Start-Process -FilePath $shell -ArgumentList @('--component','desktop') -PassThru -RedirectStandardError (Join-Path $shots 'desktop-stderr.log')
try {
  $h = Wait-Title 'rs-desktop'
  if ($h -eq [IntPtr]::Zero) {
    $state = if ($p.HasExited) { "process exited with code $($p.ExitCode)" } else { "process running, no window" }
    Add-Content $log "MISSING desktop.png : rs-desktop window did not appear ($state)"
    $script:missing += 'desktop.png'
    Capture 'desktop-timeout.png'
  } else {
    [U32]::MinimizeByClass('CASCADIA_HOSTING_WINDOW_CLASS')
    [U32]::MinimizeByClass('ConsoleWindowClass')
    [U32]::SetWindowPos($h, [IntPtr](-1), 0, 0, 0, 0, 0x0043) | Out-Null
    Start-Sleep -Seconds 2
    Capture-Window $h 'desktop.png'
    Add-Content $log 'OK desktop.png'
  }
} finally {
  if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
  Start-Sleep -Seconds 1
}

# Settings: personalization page
Shot-App $shell @('--component','settings','personal') 'WinRustSettings' 'settings-personal.png' $true

# Photo viewer with sample pictures (Win11 Photos layout: command bar + filmstrip)
$pics = Join-Path $env:RUNNER_TEMP 'micpe-pics'
New-Item -ItemType Directory -Force $pics | Out-Null
foreach ($spec in @(@('sample1.png', 30, 120, 220), @('sample2.png', 220, 90, 40), @('sample3.png', 60, 180, 90))) {
  $bmp = New-Object System.Drawing.Bitmap 640, 420
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.Clear([System.Drawing.Color]::FromArgb($spec[1], $spec[2], $spec[3]))
  $g.FillEllipse([System.Drawing.Brushes]::White, 240, 120, 160, 160)
  $g.Dispose()
  $bmp.Save((Join-Path $pics $spec[0]), [System.Drawing.Imaging.ImageFormat]::Png)
  $bmp.Dispose()
}
Shot-App $shell @('--component','photoview',(Join-Path $pics 'sample1.png')) 'MicpePhoto' 'photoview.png' $true

# Archive self-test through the same code the menus call (7-Zip present, then forced absent)
$selftestDir = Join-Path $env:RUNNER_TEMP 'micpe-selftest'
New-Item -ItemType Directory -Force $selftestDir | Out-Null
& $shell --component explorer --archive-selftest $selftestDir | Tee-Object (Join-Path $shots 'archive-selftest.log')
if ($LASTEXITCODE -ne 0) { throw 'archive selftest failed' }
$env:MICPE_NO_7Z = '1'
& $shell --component explorer --archive-selftest $selftestDir | Tee-Object -Append (Join-Path $shots 'archive-selftest.log')
Remove-Item Env:MICPE_NO_7Z
if ($LASTEXITCODE -ne 0) { throw 'archive selftest (no 7-Zip) failed' }

# ISO open: build a small ISO with IMAPI2, open it through the explorer double-click path
$isoDir = Join-Path $env:RUNNER_TEMP 'micpe-iso-src'
New-Item -ItemType Directory -Force $isoDir | Out-Null
Set-Content (Join-Path $isoDir 'hello.txt') 'MICPE ISO test'
$isoPath = Join-Path $env:RUNNER_TEMP 'micpe-test.iso'
$fsi = New-Object -ComObject IMAPI2FS.MsftFileSystemImage
$fsi.FileSystemsToCreate = 3
$fsi.Root.AddTree($isoDir, $false)
$result = $fsi.CreateResultImage()
[U32]::SaveStream($result.ImageStream, $isoPath)
$p = Start-Process -FilePath $shell -ArgumentList @('--component','explorer','--open-iso', $isoPath) -PassThru
try {
  Start-Sleep -Seconds 6
  Capture 'iso-open.png'
  Add-Content $log 'PASS ISO open path ran (ImDisk absent on runner: 7-Zip open expected in screenshot)'
} finally {
  if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
  Get-Process 7zFM -ErrorAction SilentlyContinue | Stop-Process -Force
  Start-Sleep -Seconds 1
}

# Context menus (WinXShell parity): the menu selftest dumps the shell background/item menus,
# ShellNew types and Send To, so CI can check them without a mouse; then real right-clicks
# capture the menus on screen. The selftest log is the hard gate; the captures are best-effort
# (logged, not fatal) because pointer coordinates depend on the runner's layout.
$menuDir = Join-Path $env:RUNNER_TEMP 'micpe-menutest'
New-Item -ItemType Directory -Force $menuDir | Out-Null
Set-Content (Join-Path $menuDir 'hello.txt') 'MICPE menu test'
New-Item -ItemType Directory -Force (Join-Path $menuDir 'subfolder') | Out-Null
& $shell --component explorer --menu-selftest $menuDir | Tee-Object (Join-Path $shots 'menu-selftest.log')
if ($LASTEXITCODE -ne 0) { throw 'menu selftest failed' }
$menuLog = Get-Content (Join-Path $shots 'menu-selftest.log') -Raw
if ($menuLog -notmatch 'PASS menu selftest') { throw 'menu selftest did not pass' }
if ($menuLog -notmatch 'bg-shell:') { throw 'menu selftest log has no bg-shell section' }
if ($menuLog -notmatch 'item-shell:') { throw 'menu selftest log has no item-shell section' }

function Right-Click([int]$x, [int]$y) {
  [U32]::SetCursorPos($x, $y) | Out-Null
  Start-Sleep -Milliseconds 200
  [U32]::mouse_event(0x0008, 0, 0, 0, [IntPtr]::Zero) # MOUSEEVENTF_RIGHTDOWN
  Start-Sleep -Milliseconds 150
  [U32]::mouse_event(0x0010, 0, 0, 0, [IntPtr]::Zero) # MOUSEEVENTF_RIGHTUP
  Start-Sleep -Seconds 2
}
function Dismiss-Menu() {
  [U32]::keybd_event(0x1B, 0, 0, [IntPtr]::Zero) # VK_ESCAPE down
  [U32]::keybd_event(0x1B, 0, 2, [IntPtr]::Zero) # ... up
  Start-Sleep -Milliseconds 500
}

# Explorer on the seeded folder, centred like the other framed shots: blank-area menu, then a file row's menu (Apps key)
$p = Start-Process -FilePath $shell -ArgumentList @('--component','explorer', $menuDir) -PassThru -RedirectStandardError (Join-Path $shots 'contextmenu-stderr.log')
try {
  $h = Wait-Window 'RustExplorer'
  if ($h -eq [IntPtr]::Zero) {
    Add-Content $log 'MISSING contextmenu-bg.png : explorer window did not appear'
    Capture 'contextmenu-bg-timeout.png'
  } else {
    $sb2 = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $ww = [Math]::Min(1180, $sb2.Width - 120); $wh = [Math]::Min(780, $sb2.Height - 120)
    $wx = [int](($sb2.Width - $ww) / 2); $wy = [int](($sb2.Height - $wh) / 2)
    [U32]::SetWindowPos($h, [IntPtr]::Zero, $wx, $wy, $ww, $wh, 0x0040) | Out-Null
    [U32]::SetForegroundWindow($h) | Out-Null
    Start-Sleep -Seconds 2
    Right-Click ([int]($wx + $ww / 2)) ([int]($wy + $wh - 80))
    Capture 'contextmenu-bg.png'
    Add-Content $log 'OK contextmenu-bg.png (folder blank area)'
    Dismiss-Menu
    # first row, below the toolbar/address/column header: click it, then the Apps key opens the item menu
    [U32]::SetCursorPos([int]($wx + 400), [int]($wy + 190)) | Out-Null
    [U32]::mouse_event(0x0002, 0, 0, 0, [IntPtr]::Zero) # MOUSEEVENTF_LEFTDOWN
    [U32]::mouse_event(0x0004, 0, 0, 0, [IntPtr]::Zero) # MOUSEEVENTF_LEFTUP
    Start-Sleep -Milliseconds 500
    [U32]::keybd_event(0x5D, 0, 0, [IntPtr]::Zero) # VK_APPS down
    [U32]::keybd_event(0x5D, 0, 2, [IntPtr]::Zero)
    Start-Sleep -Seconds 2
    Capture 'contextmenu-item.png'
    Add-Content $log 'OK contextmenu-item.png (file row, Apps key)'
    Dismiss-Menu
  }
} finally {
  if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
  Start-Sleep -Seconds 1
}

# Desktop blank-area menu: the desktop component alone, right-click on empty space
$p = Start-Process -FilePath $shell -ArgumentList @('--component','desktop') -PassThru -RedirectStandardError (Join-Path $shots 'contextmenu-desktop-stderr.log')
try {
  $h = Wait-Title 'rs-desktop'
  if ($h -eq [IntPtr]::Zero) {
    Add-Content $log 'MISSING contextmenu-desktop.png : rs-desktop window did not appear'
    Capture 'contextmenu-desktop-timeout.png'
  } else {
    [U32]::SetWindowPos($h, [IntPtr](-1), 0, 0, 0, 0, 0x0043) | Out-Null
    Start-Sleep -Seconds 2
    [U32]::MinimizeOthers($h) # the runner's terminal comes back up otherwise and eats the click
    Start-Sleep -Milliseconds 500
    Right-Click 600 500
    Capture 'contextmenu-desktop.png'
    Add-Content $log 'OK contextmenu-desktop.png (desktop blank area)'
    Dismiss-Menu
  }
} finally {
  if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
  Start-Sleep -Seconds 1
}

# Hard-call links: explorer.exe/taskmgr.exe names pointing at our components must launch cleanly
# hard links must live on the same volume as the install (C:), not RUNNER_TEMP (D:)
$links = Join-Path $env:SystemRoot 'Temp\micpe-links'
New-Item -ItemType Directory -Force $links | Out-Null
Remove-Item "$links\explorer.exe", "$links\taskmgr.exe" -Force -ErrorAction SilentlyContinue
cmd /c mklink /H "$links\explorer.exe" "$install\MICPE-Shell.exe" | Out-Null
if (-not (Test-Path "$links\explorer.exe")) { cmd /c mklink "$links\explorer.exe" "$install\MICPE-Shell.exe" | Out-Null }
cmd /c mklink /H "$links\taskmgr.exe" "$install\MICPE-Shell.exe" | Out-Null
if (-not (Test-Path "$links\taskmgr.exe")) { cmd /c mklink "$links\taskmgr.exe" "$install\MICPE-Shell.exe" | Out-Null }
if (-not (Test-Path "$links\explorer.exe")) { throw 'explorer link missing' }
if (-not (Test-Path "$links\taskmgr.exe")) { throw 'taskmgr link missing' }
Shot-App "$links\explorer.exe" @("/e,/root,$env:SystemRoot") 'RustExplorer' 'link-explorer.png' $true
$p = Start-Process -FilePath "$links\taskmgr.exe" -PassThru -RedirectStandardError (Join-Path $shots 'link-taskmgr-stderr.log')
try {
  Start-Sleep -Seconds 4
  if ($p.HasExited) {
    Add-Content $log "MISSING link-taskmgr.png : taskmgr link process exited early ($($p.ExitCode))"
    $script:missing += 'link-taskmgr.png'
    Capture 'link-taskmgr-timeout.png'
  } else {
    Capture 'link-taskmgr.png'
    Add-Content $log 'PASS taskmgr.exe link launch stayed running'
  }
} finally {
  if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
  Start-Sleep -Seconds 1
}

# Seed a Start Menu Programs folder so the all-apps list must show a folder row (and its expanded children)
$progDir = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\AAA Tools'
New-Item -ItemType Directory -Force $progDir | Out-Null
$ws = New-Object -ComObject WScript.Shell
# Chinese shortcut names via code points: this script has no BOM, so literal CJK would be mangled by the runner's code page
$zhExplorer = -join ([char[]]@(0x6587,0x4EF6,0x8D44,0x6E90,0x7BA1,0x7406,0x5668))
$zhSettings = -join ([char[]]@(0x8BBE,0x7F6E))
$seedSpecs = @(@('Notepad', "$env:SystemRoot\System32\notepad.exe"), @('Registry Editor', "$env:SystemRoot\regedit.exe"), @($zhExplorer, "$env:SystemRoot\System32\cmd.exe"), @($zhSettings, "$env:SystemRoot\System32\cmd.exe"))
for ($i = 0; $i -lt $seedSpecs.Count; $i++) {
  $spec = $seedSpecs[$i]
  $finalPath = Join-Path $progDir ($spec[0] + '.lnk')
  # WScript.Shell mangles non-ASCII shortcut paths on this runner; save under an ASCII name, then rename via .NET
  $savePath = if ($spec[0] -match '[^\x00-\x7F]') { Join-Path $progDir ("seed-$i.lnk") } else { $finalPath }
  $lnk = $ws.CreateShortcut($savePath)
  $lnk.TargetPath = $spec[1]
  $lnk.Save()
  if ($savePath -ne $finalPath) { Move-Item -LiteralPath $savePath -Destination $finalPath -Force }
}

# Seed a custom Start tab holding the same two shortcuts, so start-tab.png shows a custom tab's tiles
$tabCfg = Join-Path $env:APPDATA 'MICPE-Shell'
New-Item -ItemType Directory -Force $tabCfg | Out-Null
$tabsText = "[Tools]`r`n$progDir\Notepad.lnk`r`n$progDir\Registry Editor.lnk`r`n"
foreach ($n in 2..12) { $tabsText += "[Tab{0:d2}]`r`n$progDir\Notepad.lnk`r`n" -f $n }
Set-Content (Join-Path $tabCfg 'topbar-tabs.txt') $tabsText -Encoding UTF8

# Taskbar, Start menu, quick settings, task manager (Ctrl+Alt+Del opens it directly; no security-options screen)
[U32]::MinimizeByClass('CASCADIA_HOSTING_WINDOW_CLASS')
[U32]::MinimizeByClass('ConsoleWindowClass')
Shot-App $shell @('--component','taskbar') 'topbar' 'taskbar.png'
Remove-Item (Join-Path $tabCfg 'topbar-start.txt') -Force -ErrorAction SilentlyContinue
Shot-App $shell @('--component','taskbar','--preview','start') 'topbar_fly' 'start.png'
Shot-App $shell @('--component','taskbar','--preview','start-folder') 'topbar_fly' 'start-folder.png'
Shot-App $shell @('--component','taskbar','--preview','start-tab') 'topbar_fly' 'start-tab.png'
Shot-App $shell @('--component','taskbar','--preview','start-tabs') 'topbar_fly' 'start-tabs.png'
Shot-App $shell @('--component','taskbar','--preview','quick') 'topbar_fly' 'quick.png'
# Dark Win11 surfaces: same components with the dark style selected, then restore the light default
Set-Content (Join-Path $cfg 'style.txt') 'normal'
Shot-App $shell @('--component','taskbar') 'topbar' 'dark-taskbar.png'
Shot-App $shell @('--component','taskbar','--preview','start') 'topbar_fly' 'dark-start.png'
Shot-App $shell @('--component','taskbar','--preview','quick') 'topbar_fly' 'dark-quick.png'
Shot-App $shell @('--component','explorer') 'RustExplorer' 'dark-explorer.png' $true
Set-Content (Join-Path $cfg 'style.txt') 'road'
Shot-App $shell @('--component','taskmgr') 'NativeWindowsGuiWindow' 'taskmgr.png' $true

Get-ChildItem $shots | ForEach-Object { Write-Host "$($_.Name)`t$($_.Length) bytes" }
if ($script:missing.Count -gt 0) { throw "missing screenshots: $($script:missing -join ', ')" }
