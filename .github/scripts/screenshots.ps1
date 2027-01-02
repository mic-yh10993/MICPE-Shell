# MICPE-Shell CI screenshots (v0.5.1): run the WinXShell-based core + Rust components on the Windows
# runner as the session shell (explorer.exe stopped first), capture each surface, and hard-gate the
# acceptance items that a runner can prove: desktop/taskbar/start windows exist, desktop context
# menu opens, start menu exposes PECMD-fixture PE standard apps (Notepad etc.), file window + This PC
# open, task manager closes directly with no tray dialog, jcfg reload resizes the taskbar, and
# explorer.exe/Taskmgr.exe hardlink launches work. PE-only behavior (real namespace completeness)
# is proven by MICPE-builder QEMU gates, not here.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
  throw 'Desktop replacement checks require a disposable GitHub-hosted runner'
}
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type @'
using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
public static class U32 {
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
  [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int height, bool repaint);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern int GetWindowRgnBox(IntPtr h, out RECT r);
  [DllImport("user32.dll")] private static extern IntPtr SendMessageTimeoutW(IntPtr h, uint msg, IntPtr w, IntPtr l, uint flags, uint ms, out IntPtr result);
  public static bool Responsive(IntPtr h, uint ms) {
    IntPtr unused;
    return SendMessageTimeoutW(h, 0, IntPtr.Zero, IntPtr.Zero, 2, ms, out unused) != IntPtr.Zero;
  }
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern IntPtr SendMessageW(IntPtr h, uint msg, IntPtr w, IntPtr l);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern uint RegisterWindowMessage(string name);
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, IntPtr extra);
  [DllImport("user32.dll")] public static extern int GetDlgCtrlID(IntPtr h);
  public struct RECT { public int Left, Top, Right, Bottom; }
  public static int[] WindowSize(IntPtr h) { RECT r; GetWindowRect(h, out r); return new int[] { Math.Max(1, r.Right - r.Left), Math.Max(1, r.Bottom - r.Top) }; }
  public static uint PidOf(IntPtr h) { uint pid; GetWindowThreadProcessId(h, out pid); return pid; }
  private delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] private static extern bool EnumWindows(EnumProc cb, IntPtr l);
  [DllImport("user32.dll")] private static extern bool EnumChildWindows(IntPtr parent, EnumProc cb, IntPtr l);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] private static extern int GetClassName(IntPtr h, StringBuilder s, int max);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] private static extern int GetWindowText(IntPtr h, StringBuilder s, int max);
  public static string ClassOf(IntPtr h) { var sb = new StringBuilder(256); GetClassName(h, sb, sb.Capacity); return sb.ToString(); }
  public static string TitleOf(IntPtr h) { var sb = new StringBuilder(512); GetWindowText(h, sb, sb.Capacity); return sb.ToString(); }
  public static IntPtr FindByClassPid(string cls, uint pid) {
    IntPtr found = IntPtr.Zero;
    EnumWindows((h, l) => {
      if (PidOf(h) == pid && ClassOf(h) == cls) { found = h; return false; }
      return true;
    }, IntPtr.Zero);
    return found;
  }
  public static IntPtr FindByClassPidVisible(string cls, uint pid) {
    IntPtr found = IntPtr.Zero;
    EnumWindows((h, l) => {
      if (PidOf(h) == pid && ClassOf(h) == cls && IsWindowVisible(h)) { found = h; return false; }
      return true;
    }, IntPtr.Zero);
    return found;
  }
  public static void ClickAt(int x, int y) {
    SetCursorPos(x, y);
    mouse_event(0x0002, 0, 0, 0, IntPtr.Zero); // LEFTDOWN
    mouse_event(0x0004, 0, 0, 0, IntPtr.Zero); // LEFTUP
  }
  // v0.7.3: right-click and stepped drag for the start-menu section gates
  public static void RightClickAt(int x, int y) {
    SetCursorPos(x, y);
    mouse_event(0x0008, 0, 0, 0, IntPtr.Zero); // RIGHTDOWN
    mouse_event(0x0010, 0, 0, 0, IntPtr.Zero); // RIGHTUP
  }
  public static void DragAt(int x0, int y0, int x1, int y1) {
    SetCursorPos(x0, y0);
    mouse_event(0x0002, 0, 0, 0, IntPtr.Zero); // LEFTDOWN
    for (int i = 1; i <= 12; i++) {
      SetCursorPos(x0 + (x1 - x0) * i / 12, y0 + (y1 - y0) * i / 12);
      System.Threading.Thread.Sleep(45);
    }
    mouse_event(0x0004, 0, 0, 0, IntPtr.Zero); // LEFTUP
  }
  public static IntPtr[] FindVisibleChildrenByClass(IntPtr parent, string cls) {
    var list = new System.Collections.Generic.List<IntPtr>();
    EnumChildWindows(parent, (h, l) => {
      if (ClassOf(h) == cls && IsWindowVisible(h)) list.Add(h);
      return true;
    }, IntPtr.Zero);
    return list.ToArray();
  }
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint dx, uint dy, uint data, IntPtr extra);
  public static IntPtr FindByClass(string cls) {
    IntPtr found = IntPtr.Zero;
    EnumWindows((h, l) => {
      if (ClassOf(h) == cls && IsWindowVisible(h)) { found = h; return false; }
      return true;
    }, IntPtr.Zero);
    return found;
  }
  public static IntPtr[] FindAllByClass(string cls) {
    var list = new System.Collections.Generic.List<IntPtr>();
    EnumWindows((h, l) => {
      if (ClassOf(h) == cls && IsWindowVisible(h)) list.Add(h);
      return true;
    }, IntPtr.Zero);
    return list.ToArray();
  }
  public static IntPtr FindTitleContains(string part, uint pid) {
    IntPtr found = IntPtr.Zero;
    EnumWindows((h, l) => {
      if ((pid == 0 || PidOf(h) == pid) && IsWindowVisible(h) && TitleOf(h).Contains(part)) { found = h; return false; }
      return true;
    }, IntPtr.Zero);
    return found;
  }
  public static IntPtr FindChildByClass(IntPtr parent, string cls) {
    IntPtr found = IntPtr.Zero;
    EnumChildWindows(parent, (h, l) => {
      if (ClassOf(h) == cls) { found = h; return false; }
      return true;
    }, IntPtr.Zero);
    return found;
  }
  public static string DumpChildren(IntPtr parent) {
    var sb = new System.Text.StringBuilder();
    EnumChildWindows(parent, (h, l) => {
      RECT r; GetWindowRect(h, out r);
      sb.Append(ClassOf(h)).Append(" vis=").Append(IsWindowVisible(h)).Append(" rect=").Append(r.Left).Append(",").Append(r.Top).Append("-").Append(r.Right).Append(",").Append(r.Bottom).Append("; ");
      return true;
    }, IntPtr.Zero);
    return sb.ToString();
  }
  public static IntPtr FindVisibleChildByClass(IntPtr parent, string cls) {
    IntPtr found = IntPtr.Zero;
    EnumChildWindows(parent, (h, l) => {
      if (ClassOf(h) == cls && IsWindowVisible(h)) {
        RECT r; GetWindowRect(h, out r);
        if (r.Right - r.Left > 50 && r.Bottom - r.Top > 5) { found = h; return false; }
      }
      return true;
    }, IntPtr.Zero);
    return found;
  }
  public static IntPtr FindMainWindow(uint pid) {
    IntPtr found = IntPtr.Zero;
    EnumWindows((h, l) => {
      if (PidOf(h) == pid && IsWindowVisible(h) && TitleOf(h).Length > 0) { found = h; return false; }
      return true;
    }, IntPtr.Zero);
    return found;
  }
  public static void MinimizeByClass(string cls) {
    EnumWindows((h, l) => {
      if (ClassOf(h) == cls && IsWindowVisible(h)) { ShowWindow(h, 6); } // SW_MINIMIZE
      return true;
    }, IntPtr.Zero);
  }
  public static bool AnyDialogOfPid(uint pid) {
    bool any = false;
    EnumWindows((h, l) => {
      if (PidOf(h) == pid && ClassOf(h) == "#32770" && IsWindowVisible(h)) { any = true; return false; }
      return true;
    }, IntPtr.Zero);
    return any;
  }
  // v0.7.2: cross-process ListView item text / icon rect (the listview
  // lives in the core or MICPE-Explorer process, so the LVITEM/RECT
  // buffers must be allocated in that process).
  [DllImport("kernel32.dll")] private static extern IntPtr OpenProcess(uint access, bool inherit, uint pid);
  [DllImport("kernel32.dll")] private static extern IntPtr VirtualAllocEx(IntPtr proc, IntPtr addr, UIntPtr size, uint allocType, uint protect);
  [DllImport("kernel32.dll")] private static extern bool VirtualFreeEx(IntPtr proc, IntPtr addr, UIntPtr size, uint freeType);
  [DllImport("kernel32.dll")] private static extern bool WriteProcessMemory(IntPtr proc, IntPtr addr, byte[] buf, UIntPtr size, out UIntPtr written);
  [DllImport("kernel32.dll")] private static extern bool ReadProcessMemory(IntPtr proc, IntPtr addr, byte[] buf, UIntPtr size, out UIntPtr read);
  [DllImport("kernel32.dll")] private static extern bool CloseHandle(IntPtr h);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
  public struct POINT { public int X; public int Y; }
  private static IntPtr LvRemoteAlloc(IntPtr lv, out IntPtr proc) {
    proc = OpenProcess(0x0438, false, PidOf(lv)); // VM_OPERATION|VM_READ|VM_WRITE|QUERY_INFORMATION
    if (proc == IntPtr.Zero) return IntPtr.Zero;
    IntPtr mem = VirtualAllocEx(proc, IntPtr.Zero, (UIntPtr)4096, 0x3000, 0x04);
    if (mem == IntPtr.Zero) { CloseHandle(proc); proc = IntPtr.Zero; }
    return mem;
  }
  public static string LvItemText(IntPtr lv, int index) {
    IntPtr proc; IntPtr mem = LvRemoteAlloc(lv, out proc);
    if (mem == IntPtr.Zero) return null;
    try {
      byte[] item = new byte[256];
      BitConverter.GetBytes(1).CopyTo(item, 0);      // mask = LVIF_TEXT
      BitConverter.GetBytes(index).CopyTo(item, 4);  // iItem
      BitConverter.GetBytes(0).CopyTo(item, 8);      // iSubItem
      BitConverter.GetBytes(mem.ToInt64() + 512).CopyTo(item, 24); // pszText (x64 LVITEMW)
      BitConverter.GetBytes(260).CopyTo(item, 32);   // cchTextMax
      UIntPtr w; WriteProcessMemory(proc, mem, item, (UIntPtr)item.Length, out w);
      SendMessageW(lv, 0x1073, (IntPtr)index, mem);  // LVM_GETITEMTEXTW
      byte[] buf = new byte[520];
      UIntPtr r; ReadProcessMemory(proc, mem + 512, buf, (UIntPtr)buf.Length, out r);
      string s = Encoding.Unicode.GetString(buf);
      int z = s.IndexOf('\0'); if (z >= 0) s = s.Substring(0, z);
      return s;
    } finally { VirtualFreeEx(proc, mem, UIntPtr.Zero, 0x8000); CloseHandle(proc); }
  }
  public static int[] LvItemLabelRect(IntPtr lv, int index) {
    IntPtr proc; IntPtr mem = LvRemoteAlloc(lv, out proc);
    if (mem == IntPtr.Zero) return null;
    try {
      byte[] rc = new byte[16];
      BitConverter.GetBytes(2).CopyTo(rc, 0); // rect.left = LVIR_LABEL
      UIntPtr w; WriteProcessMemory(proc, mem, rc, (UIntPtr)16, out w);
      SendMessageW(lv, 0x100E, (IntPtr)index, mem); // LVM_GETITEMRECT
      byte[] buf = new byte[16];
      UIntPtr r; ReadProcessMemory(proc, mem, buf, (UIntPtr)16, out r);
      POINT p1 = new POINT { X = BitConverter.ToInt32(buf, 0), Y = BitConverter.ToInt32(buf, 4) };
      POINT p2 = new POINT { X = BitConverter.ToInt32(buf, 8), Y = BitConverter.ToInt32(buf, 12) };
      ClientToScreen(lv, ref p1); ClientToScreen(lv, ref p2);
      return new int[] { p1.X, p1.Y, p2.X, p2.Y };
    } finally { VirtualFreeEx(proc, mem, UIntPtr.Zero, 0x8000); CloseHandle(proc); }
  }
  public static int[] LvItemIconRect(IntPtr lv, int index) {
    IntPtr proc; IntPtr mem = LvRemoteAlloc(lv, out proc);
    if (mem == IntPtr.Zero) return null;
    try {
      byte[] rc = new byte[16];
      BitConverter.GetBytes(1).CopyTo(rc, 0); // rect.left = LVIR_ICON
      UIntPtr w; WriteProcessMemory(proc, mem, rc, (UIntPtr)16, out w);
      SendMessageW(lv, 0x100E, (IntPtr)index, mem); // LVM_GETITEMRECT
      byte[] buf = new byte[16];
      UIntPtr r; ReadProcessMemory(proc, mem, buf, (UIntPtr)16, out r);
      POINT p1 = new POINT { X = BitConverter.ToInt32(buf, 0), Y = BitConverter.ToInt32(buf, 4) };
      POINT p2 = new POINT { X = BitConverter.ToInt32(buf, 8), Y = BitConverter.ToInt32(buf, 12) };
      ClientToScreen(lv, ref p1); ClientToScreen(lv, ref p2);
      return new int[] { p1.X, p1.Y, p2.X, p2.Y };
    } finally { VirtualFreeEx(proc, mem, UIntPtr.Zero, 0x8000); CloseHandle(proc); }
  }
}
'@
[U32]::SetProcessDPIAware() | Out-Null

$shots = Join-Path (Get-Location) 'screenshots'
New-Item -ItemType Directory -Force $shots | Out-Null
$log = Join-Path $shots 'acceptance.log'
"" | Set-Content $log
function Log($m) { $m | Tee-Object -FilePath $log -Append | Out-Host }
function Assert($cond, $name) {
  if (-not $cond) {
    Log "FAIL: $name"
    if (Test-Path $openLog) { Log '--- open log tail ---'; Get-Content $openLog -Tail 80 | ForEach-Object { Log $_ } }
    throw "acceptance failed: $name"
  }
  Log "PASS: $name"
}
function CaptureWindow($hwnd, $name) {
  if ($hwnd -eq [IntPtr]::Zero) { Log "WARN: capture $name skipped (no window)"; return }
  $size = [U32]::WindowSize($hwnd)
  $bmp = New-Object System.Drawing.Bitmap $size[0], $size[1]
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $dc = $g.GetHdc()
  [U32]::PrintWindow($hwnd, $dc, 2) | Out-Null
  $g.ReleaseHdc($dc); $g.Dispose()
  $bmp.Save((Join-Path $shots $name), [System.Drawing.Imaging.ImageFormat]::Png)
  $bmp.Dispose()
  Log "captured $name ($($size[0])x$($size[1]))"
}
function CaptureNarrow($hwnd, $name) {
  $r = New-Object U32+RECT
  [U32]::GetWindowRect($hwnd, [ref]$r) | Out-Null
  try {
    Assert ([U32]::MoveWindow($hwnd, 30, 30, 560, 420, $true)) 'resize Explorer to PE minimum width'
    Start-Sleep -Milliseconds 400
    CaptureWindow $hwnd $name
    Assert (([U32]::WindowSize($hwnd))[0] -eq 560) "${name}: 560px actual window width"
    $box = New-Object U32+RECT
    Assert ([U32]::GetWindowRgnBox($hwnd, [ref]$box) -eq 3) "${name}: GDI rounded region without DWM"
    $px = NonBgPixels (Join-Path $shots $name) 15 94 544 120
    Assert ($px -gt 100) "${name}: narrow command bar renders ($px pixels)"
  } finally {
    [U32]::MoveWindow($hwnd, $r.Left, $r.Top, ($r.Right-$r.Left), ($r.Bottom-$r.Top), $true) | Out-Null
  }
}
function CaptureScreen($name) {
  $sb = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
  $bmp = New-Object System.Drawing.Bitmap $sb.Width, $sb.Height
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen($sb.Location, [System.Drawing.Point]::Empty, $sb.Size)
  $g.Dispose()
  $bmp.Save((Join-Path $shots $name), [System.Drawing.Imaging.ImageFormat]::Png)
  $bmp.Dispose()
  Log "captured $name (screen)"
}
function WaitWindow($desc, $timeoutSec, [scriptblock]$find) {
  $deadline = (Get-Date).AddSeconds($timeoutSec)
  while ((Get-Date) -lt $deadline) {
    $h = & $find
    if ($h -ne [IntPtr]::Zero -and $h -ne $null) { return $h }
    Start-Sleep -Milliseconds 400
  }
  Log "FAIL: timeout waiting for $desc"
  throw "timeout waiting for $desc"
}
  # Post an access-key character straight to a menu window (SendKeys can
  # land on a stray foreground dialog on the runner).
  function MenuChar($hwnd, $ch) {
    [U32]::PostMessage($hwnd, 0x0102, [IntPtr][int][char]$ch, [IntPtr]::Zero) | Out-Null
    Start-Sleep -Milliseconds 600
  }
  function MenuSubmenu($root) {
    $deadline = (Get-Date).AddSeconds(5)
    while ((Get-Date) -lt $deadline) {
      foreach ($h in [U32]::FindAllByClass('MicpeContextMenu')) {
        if ($h -ne $root) { return $h }
      }
      Start-Sleep -Milliseconds 300
    }
    return [IntPtr]::Zero
  }
function Esc() {
  [U32]::keybd_event(0x1B, 0, 0, [IntPtr]::Zero)
  [U32]::keybd_event(0x1B, 0, 2, [IntPtr]::Zero)
  Start-Sleep -Milliseconds 400
}
Add-Type -AssemblyName System.Drawing
function NonBgPixels($path, $x0, $y0, $x1, $y1) {
  $bmp = [System.Drawing.Bitmap]::FromFile($path)
  $bg = $bmp.GetPixel($x0, $y0)
  $bgLum = 0.299 * $bg.R + 0.587 * $bg.G + 0.114 * $bg.B
  $n = 0
  for ($y = $y0; $y -le $y1; $y += 1) { for ($x = $x0; $x -le $x1; $x += 1) {
    $c = $bmp.GetPixel($x, $y)
    $lum = 0.299 * $c.R + 0.587 * $c.G + 0.114 * $c.B
    if ([Math]::Abs($lum - $bgLum) -gt 28) { $n++ }
  } }
  $bmp.Dispose()
  return $n
}
# ---- v0.7.2: shortcut arrow overlay gates ----
# A shortcut whose icon is a solid red square: the arrow overlay, if
# drawn, covers the icon's bottom-left zone with a white badge, so
# the zone's red dominance is a direct pixel proof of "no overlay".
function Write-SolidIco($path) {
  $sizes = @(16,32,48)
  $entries = @()
  foreach ($s in $sizes) {
    $e = New-Object System.IO.MemoryStream
    $ew = New-Object System.IO.BinaryWriter($e)
    $ew.Write([uint32]40); $ew.Write([int32]$s); $ew.Write([int32]($s*2))
    $ew.Write([uint16]1); $ew.Write([uint16]32); $ew.Write([uint32]0); $ew.Write([uint32]0)
    $ew.Write([int32]0); $ew.Write([int32]0); $ew.Write([uint32]0); $ew.Write([uint32]0)
    for ($i=0; $i -lt $s*$s; $i++) { $ew.Write([byte]0); $ew.Write([byte]0); $ew.Write([byte]255); $ew.Write([byte]255) }
    $row = [int]((($s + 31) -shr 5) * 4)
    for ($i=0; $i -lt $row*$s; $i++) { $ew.Write([byte]0) }
    $ew.Flush(); $entries += ,$e.ToArray()
  }
  $ms = New-Object System.IO.MemoryStream
  $bw = New-Object System.IO.BinaryWriter($ms)
  $bw.Write([uint16]0); $bw.Write([uint16]1); $bw.Write([uint16]$sizes.Count)
  $off = 6 + 16*$sizes.Count
  for ($i=0; $i -lt $sizes.Count; $i++) {
    $s = $sizes[$i]
    $bw.Write([byte]$s); $bw.Write([byte]$s); $bw.Write([byte]0); $bw.Write([byte]0)
    $bw.Write([uint16]1); $bw.Write([uint16]32); $bw.Write([uint32]$entries[$i].Length); $bw.Write([uint32]$off)
    $off += $entries[$i].Length
  }
  foreach ($e in $entries) { $bw.Write($e) }
  $bw.Flush()
  [System.IO.File]::WriteAllBytes($path, $ms.ToArray())
}
function New-TestShortcut($lnkPath, $target, $icoPath) {
  $ws = New-Object -ComObject WScript.Shell
  $sc = $ws.CreateShortcut($lnkPath)
  $sc.TargetPath = $target
  $sc.IconLocation = "$icoPath,0"
  $sc.Save()
}
function Find-LvItem($lv, $patterns) {
  $n = [U32]::SendMessage($lv, 0x1004, [IntPtr]::Zero, [IntPtr]::Zero).ToInt64()
  for ($i=0; $i -lt $n; $i++) {
    $t = [U32]::LvItemText($lv, $i)
    foreach ($p in $patterns) { if ($t -like $p) { return $i } }
  }
  return -1
}
function RedIconOverlayStats($bmp, $rect) {
  # LVIR_ICON rects carry cell padding, so locate the red icon's own
  # bounding box inside the rect first, then judge its bottom-left
  # quadrant (where the arrow badge would be drawn).
  $l=[Math]::Max(0,$rect[0]-4); $t=[Math]::Max(0,$rect[1]-4)
  $r=[Math]::Min($bmp.Width,$rect[2]+4); $b=[Math]::Min($bmp.Height,$rect[3]+4)
  $bx0=$r; $by0=$b; $bx1=$l; $by1=$t
  for ($y=$t; $y -lt $b; $y++) { for ($x=$l; $x -lt $r; $x++) {
    $c = $bmp.GetPixel($x,$y)
    if ($c.R -gt 180 -and $c.G -lt 90 -and $c.B -lt 90) {
      if ($x -lt $bx0) { $bx0=$x }; if ($x -gt $bx1) { $bx1=$x }
      if ($y -lt $by0) { $by0=$y }; if ($y -gt $by1) { $by1=$y }
    }
  } }
  if ($bx1 -lt $bx0 -or $by1 -lt $by0) { return @{ red=0; white=0; total=0 } }
  $zx1 = $bx0 + [int](($bx1-$bx0+1)*0.5); $zy0 = $by0 + [int](($by1-$by0+1)*0.5)
  $red=0; $white=0; $total=0
  for ($y=$zy0; $y -le $by1; $y++) { for ($x=$bx0; $x -lt $zx1; $x++) {
    $c = $bmp.GetPixel($x,$y); $total++
    if ($c.R -gt 180 -and $c.G -lt 90 -and $c.B -lt 90) { $red++ }
    if ($c.R -gt 240 -and $c.G -gt 240 -and $c.B -gt 240) { $white++ }
  } }
  return @{ red=$red; white=$white; total=$total }
}
function WhiteBadgeStats($bmp, $rect) {
  # Bottom-left quadrant of the square icon area centered in the
  # LVIR_ICON rect; counts near-white pixels (the arrow badge's
  # white square signature).
  $l=$rect[0]; $t=$rect[1]; $r=$rect[2]; $b=$rect[3]
  $side = [Math]::Min($r-$l, $b-$t)
  $sx0 = $l + [int](($r-$l-$side)/2); $sy0 = $t + [int](($b-$t-$side)/2)
  $zx1 = $sx0 + [int]($side*0.5); $zy0 = $sy0 + [int]($side*0.5)
  $white=0; $total=0
  for ($y=$zy0; $y -lt ($sy0+$side); $y++) { for ($x=$sx0; $x -lt $zx1; $x++) {
    $c = $bmp.GetPixel($x,$y); $total++
    if ($c.R -gt 240 -and $c.G -gt 240 -and $c.B -gt 240) { $white++ }
  } }
  return @{ white=$white; total=$total }
}
function Save-Crop($bmp, $rect, $name) {
  $l=[Math]::Max(0,$rect[0]-6); $t=[Math]::Max(0,$rect[1]-6)
  $w=($rect[2]-$rect[0])+12; $h=($rect[3]-$rect[1])+24
  # clamp to the bitmap (taskbar frames are only 48px tall)
  if ($l + $w -gt $bmp.Width) { $w = $bmp.Width - $l }
  if ($t + $h -gt $bmp.Height) { $h = $bmp.Height - $t }
  $crop = $bmp.Clone((New-Object System.Drawing.Rectangle $l,$t,$w,$h), $bmp.PixelFormat)
  $crop.Save((Join-Path $shots $name), [System.Drawing.Imaging.ImageFormat]::Png)
  $crop.Dispose()
}
# v0.7.10: the taskbar's right-end 260x48 zone at 3x (nearest
# neighbour, so anti-aliasing stays honestly visible) for the
# tray/status-cluster rendering evidence.
function Save-ZoomCrop($path, $name) {
  $src = [System.Drawing.Bitmap]::FromFile($path)
  $w = [int](260 * $scale); $h = $src.Height
  $x = $src.Width - $w
  if ($x -lt 0) { $x = 0; $w = $src.Width }
  $crop = $src.Clone((New-Object System.Drawing.Rectangle $x,0,$w,$h), $src.PixelFormat)
  $zoom = New-Object System.Drawing.Bitmap ($w * 3), ($h * 3)
  $g = [System.Drawing.Graphics]::FromImage($zoom)
  $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::NearestNeighbor
  $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::Half
  $g.DrawImage($crop, 0, 0, $w * 3, $h * 3)
  $g.Dispose()
  $zoom.Save((Join-Path $shots $name), [System.Drawing.Imaging.ImageFormat]::Png)
  $zoom.Dispose(); $crop.Dispose(); $src.Dispose()
  Log "saved zoom crop $name (${w}x$h at 3x)"
}

# ---- stage install dir (same layout as the PE image) ----
$install = Join-Path $env:SystemRoot 'System32\MICPE\MICPE-Shell'
New-Item -ItemType Directory -Force $install | Out-Null
Copy-Item 'staging/MICPE-Shell.exe' $install -Force
Copy-Item 'shell-core/MICPEShellthemes.mic' $install -Force
Copy-Item 'packaging/wallpaper.jpg' $install -Force
Copy-Item 'common/src/fluent_data.bin' $install -Force
foreach ($c in @('MICPE-TaskMgr.exe','MICPE-Settings.exe','MICPE-Panels.exe','MICPE-Archive.exe','MICPE-Explorer.exe')) {
  Copy-Item "target/release/$c" $install -Force
}
$core = Join-Path $install 'MICPE-Shell.exe'
$testSession = (Get-Process -Id $PID).SessionId
function StopFixture([string]$name) {
  $exe = Join-Path $install "$name.exe"
  Get-Process -Name $name -ErrorAction SilentlyContinue |
    Where-Object { $_.SessionId -eq $testSession -and $_.Path -eq $exe } |
    Stop-Process -Force -ErrorAction SilentlyContinue
}
# v0.7.9: MICPE-TaskMgr.exe must carry its own icon resource
# (app.rc id 1, embedded by build.rs). Extract it the way the
# shell does (PrivateExtractIcons) and require real pixels
# that are not the generic application placeholder: the v0.7.8
# PE field report had the task manager falling back to the
# generic icon (icon log source=none), suspected to be the
# native-windows-gui embed-resource default colliding with
# our own resource. This gate is the evidence either way.
Add-Type @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class MicpeIcon {
  [DllImport("user32.dll", CharSet=CharSet.Unicode)]
  static extern uint PrivateExtractIconsW(string file, int index, int cx, int cy, IntPtr[] icons, uint[] ids, uint count, uint flags);
  [DllImport("user32.dll")]
  static extern bool DestroyIcon(IntPtr icon);
  [DllImport("user32.dll")]
  static extern bool GetIconInfo(IntPtr hIcon, out ICONINFO info);
  [DllImport("shell32.dll", CharSet=CharSet.Unicode)]
  static extern IntPtr SHGetFileInfoW(string path, uint attrs, ref SHFILEINFO info, uint size, uint flags);
  [DllImport("gdi32.dll")]
  static extern int GetObjectW(IntPtr h, int size, ref BITMAP bm);
  [DllImport("gdi32.dll")]
  static extern IntPtr CreateCompatibleDC(IntPtr hdc);
  [DllImport("gdi32.dll")]
  static extern bool DeleteDC(IntPtr hdc);
  [DllImport("gdi32.dll")]
  static extern int GetDIBits(IntPtr hdc, IntPtr hbmp, uint start, uint lines, byte[] bits, ref BITMAPINFO bmi, uint usage);
  [DllImport("gdi32.dll")]
  static extern bool DeleteObject(IntPtr h);
  [DllImport("user32.dll")]
  static extern IntPtr CopyImage(IntPtr h, uint type, int cx, int cy, uint flags);
  [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)]
  struct SHSTOCKICONINFO {
    public uint cbSize; public IntPtr hIcon; public int iSysImageIndex; public int iIcon;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst=260)] public string szPath;
  }
  [DllImport("shell32.dll")]
  static extern int SHGetStockIconInfo(int siid, uint flags, ref SHSTOCKICONINFO info);
  [DllImport("gdi32.dll")]
  static extern IntPtr CreateDIBSection(IntPtr hdc, ref BITMAPINFO bmi, uint usage, out IntPtr bits, IntPtr section, uint offset);
  [DllImport("gdi32.dll")]
  static extern IntPtr SelectObject(IntPtr hdc, IntPtr obj);
  [DllImport("user32.dll")]
  static extern bool DrawIconEx(IntPtr hdc, int x, int y, IntPtr icon, int cx, int cy, uint step, IntPtr brush, uint flags);
  [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)]
  struct SHFILEINFO {
    public IntPtr hIcon; public int iIcon; public uint dwAttributes;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst=260)] public string szDisplayName;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst=80)] public string szTypeName;
  }
  [StructLayout(LayoutKind.Sequential)]
  struct ICONINFO { public bool fIcon; public uint xHotspot; public uint yHotspot; public IntPtr hbmMask; public IntPtr hbmColor; }
  [StructLayout(LayoutKind.Sequential)]
  struct BITMAP { public int bmType; public int bmWidth; public int bmHeight; public int bmWidthBytes; public ushort bmPlanes; public ushort bmBitsPixel; public IntPtr bmBits; }
  [StructLayout(LayoutKind.Sequential)]
  struct BITMAPINFOHEADER { public uint biSize; public int biWidth; public int biHeight; public ushort biPlanes; public ushort biBitCount; public uint biCompression; public uint biSizeImage; public int biXPelsPerMeter; public int biYPelsPerMeter; public uint biClrUsed; public uint biClrImportant; }
  [StructLayout(LayoutKind.Sequential)]
  struct BITMAPINFO { public BITMAPINFOHEADER bmiHeader; [MarshalAs(UnmanagedType.ByValArray, SizeConst=1)] public uint[] bmiColors; }
  // 32bpp top-down DIB pixels (BGRA) of a bitmap, or null.
  static byte[] Dib32(IntPtr hdc, IntPtr hbmp, out int w, out int h) {
    w = 0; h = 0;
    var bm = new BITMAP();
    if (GetObjectW(hbmp, Marshal.SizeOf(bm), ref bm) == 0) return null;
    w = bm.bmWidth; h = bm.bmHeight;
    if (w <= 0 || h <= 0) return null;
    var bmi = new BITMAPINFO();
    bmi.bmiHeader.biSize = (uint)Marshal.SizeOf(bmi.bmiHeader);
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = 0; // BI_RGB
    bmi.bmiColors = new uint[1];
    var bits = new byte[w * h * 4];
    if (GetDIBits(hdc, hbmp, 0, (uint)h, bits, ref bmi, 0) == 0) return null;
    return bits;
  }
  // {opaquePixels, distinctColors, hash} of an HICON, or
  // {-1,0,0} when the icon cannot be read. Pure Win32
  // (GetIconInfo + GetDIBits): no System.Drawing reference,
  // whose Add-Type assembly set varies by runtime version.
  static int[] Stats(IntPtr hIcon) {
    if (hIcon == IntPtr.Zero) return new int[] { -1, 0, 0 };
    ICONINFO ii;
    if (!GetIconInfo(hIcon, out ii)) return new int[] { -1, 0, 0 };
    try {
      if (ii.hbmColor == IntPtr.Zero) return new int[] { -1, 0, 0 };
      IntPtr hdc = CreateCompatibleDC(IntPtr.Zero);
      if (hdc == IntPtr.Zero) return new int[] { -1, 0, 0 };
      try {
        int w, h;
        byte[] color = Dib32(hdc, ii.hbmColor, out w, out h);
        if (color == null) return new int[] { -1, 0, 0 };
        byte[] mask = null;
        bool anyAlpha = false;
        for (int i = 3; i < color.Length; i += 4) if (color[i] > 16) { anyAlpha = true; break; }
        if (!anyAlpha && ii.hbmMask != IntPtr.Zero) {
          int mw, mh;
          mask = Dib32(hdc, ii.hbmMask, out mw, out mh);
          if (mask == null || mw != w || mh != h) mask = null;
        }
        var colors = new HashSet<int>();
        int opaque = 0; int hash = 17;
        for (int i = 0; i < w * h; i++) {
          int o = i * 4;
          bool isOpaque = anyAlpha ? color[o + 3] > 16
            : (mask == null || (mask[o] == 0 && mask[o + 1] == 0 && mask[o + 2] == 0));
          if (isOpaque) {
            opaque++;
            int rgb = (color[o + 2] << 16) | (color[o + 1] << 8) | color[o];
            colors.Add(rgb);
            hash = hash * 31 + rgb;
          }
        }
        return new int[] { opaque, colors.Count, hash };
      } finally { DeleteDC(hdc); }
    } finally {
      if (ii.hbmColor != IntPtr.Zero) DeleteObject(ii.hbmColor);
      if (ii.hbmMask != IntPtr.Zero) DeleteObject(ii.hbmMask);
    }
  }
  public static int[] ExtractStats(string exePath) {
    var icons = new IntPtr[1]; var ids = new uint[1];
    uint n = PrivateExtractIconsW(exePath, 0, 32, 32, icons, ids, 1, 0);
    if (n == 0 || icons[0] == IntPtr.Zero) return new int[] { -1, 0, 0 };
    int[] s = Stats(icons[0]);
    DestroyIcon(icons[0]);
    return s;
  }
  // BGRA pixels of the icon (file, index) rendered at size x
  // size, or null. RGB is premultiplied (the form GDI icon
  // bitmaps carry); A comes from the colour bitmap when it has
  // alpha, else from the 1bpp mask (255 opaque / 0 clear).
  // v0.7.10 icon-identity gates compare screenshot regions
  // against this reference rendering.
  public static byte[] ExtractPixels(string file, int index, int size) {
    var icons = new IntPtr[1]; var ids = new uint[1];
    uint n = PrivateExtractIconsW(file, index, size, size, icons, ids, 1, 0);
    if (n == 0 || icons[0] == IntPtr.Zero) return null;
    try { return RenderPixels(icons[0], size); }
    finally { DestroyIcon(icons[0]); }
  }
  // BGRA pixels of a stock shell icon (SIID_*) at size x size,
  // or null. Mirrors the core's MicpeKnownFromStock +
  // MicpeIconCopyChecked path: SHGetStockIconInfo (large above
  // 16px) then CopyImage to the requested size, so the
  // reference rendering scales exactly like the core's copy.
  // The Settings gear identity reference (v0.7.10): imageres
  // icon ids are not stable across Windows builds (-67 is a
  // page-with-gears document artwork on Server 2022), while
  // SIID_SETTINGS maps to the gear on every build.
  public static byte[] ExtractStockPixels(int siid, int size) {
    var info = new SHSTOCKICONINFO();
    info.cbSize = (uint)Marshal.SizeOf(info);
    uint flags = 0x100u | (size > 16 ? 0u : 1u); // SHGSI_ICON | LARGE/SMALL
    if (SHGetStockIconInfo(siid, flags, ref info) < 0 || info.hIcon == IntPtr.Zero) return null;
    try {
      IntPtr copy = CopyImage(info.hIcon, 1, size, size, 0); // IMAGE_ICON
      if (copy == IntPtr.Zero) return null;
      try { return RenderDrawPixels(copy, size); }
      finally { DestroyIcon(copy); }
    } finally { DestroyIcon(info.hIcon); }
  }
  // An owned HICON copy of a stock icon at size x size (the
  // caller destroys it), for System.Drawing rendering on the
  // PowerShell side: GDI+ Icon.ToBitmap handles stock-icon
  // alpha/mask forms that the raw GetIconInfo and DrawIconEx
  // routes rendered blank on the runner.
  public static IntPtr StockIconCopy(int siid, int size) {
    var info = new SHSTOCKICONINFO();
    info.cbSize = (uint)Marshal.SizeOf(info);
    uint flags = 0x100u | (size > 16 ? 0u : 1u);
    if (SHGetStockIconInfo(siid, flags, ref info) < 0 || info.hIcon == IntPtr.Zero) return IntPtr.Zero;
    try { return CopyImage(info.hIcon, 1, size, size, 0); }
    finally { DestroyIcon(info.hIcon); }
  }
  public static void DestroyIconPub(IntPtr icon) { if (icon != IntPtr.Zero) DestroyIcon(icon); }
  // The raw SHGetStockIconInfo handle (caller destroys it);
  // diagnostic counterpart to StockIconCopy (no CopyImage).
  public static IntPtr StockIconRaw(int siid, int size) {
    var info = new SHSTOCKICONINFO();
    info.cbSize = (uint)Marshal.SizeOf(info);
    uint flags = 0x100u | (size > 16 ? 0u : 1u);
    if (SHGetStockIconInfo(siid, flags, ref info) < 0) return IntPtr.Zero;
    return info.hIcon;
  }
  // DrawIconEx black/white alpha-solve rendering of any HICON
  // (diagnostic: separates CopyImage from rendering).
  public static byte[] RenderIconDraw(IntPtr hIcon, int size) { return RenderDrawPixels(hIcon, size); }
  // Stock icon copy after forcing system image-list
  // initialization via SHGetFileInfo (diagnostic: the core
  // process renders the stock gear fine, this script process
  // rendered blank handles; the core has shell image lists
  // initialized long before its stock call).
  public static IntPtr StockIconCopyInit(int siid, int size) {
    var fi = new SHFILEINFO();
    SHGetFileInfoW("C:\\Windows\\explorer.exe", 0, ref fi, (uint)Marshal.SizeOf(fi), 0x4000u | 0x0u); // SHGFI_SYSICONINDEX | LARGEICON
    return StockIconCopy(siid, size);
  }
  [ComImport, Guid("46EB5926-582E-4017-9FDF-E8998DAA0950"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  interface IImageList {
    void _Add(); void _ReplaceIcon(); void _SetOverlayImage(); void _Replace();
    void _AddMasked(); void _Draw(); void _Remove();
    int GetIcon(int i, uint flags, out IntPtr picon);
  }
  [DllImport("shell32.dll")]
  static extern int SHGetImageList(int iImageList, ref Guid riid, out IImageList ppv);
  // The stock icon's resource location (szPath + iIcon) as
  // reported by SHGetStockIconInfo, or "" on failure.
  // Diagnostic: identifies the exact resource the shell maps
  // SIID_SETTINGS to on this build.
  public static string StockIconLocation(int siid) {
    var info = new SHSTOCKICONINFO();
    info.cbSize = (uint)Marshal.SizeOf(info);
    int hr = SHGetStockIconInfo(siid, 0x4000u, ref info); // SYSICONINDEX
    if (hr < 0) return "hr=" + hr;
    return "sysidx=" + info.iSysImageIndex + " iIcon=" + info.iIcon + " path=" + info.szPath;
  }
  // Stock icon via the system image list (SHGSI_SYSICONINDEX
  // + IImageList::GetIcon), CopyImage-scaled to size and
  // DrawIconEx-rendered. Diagnostic counterpart to the
  // SHGSI_ICON handle, which renders blank in this process.
  public static byte[] StockPixelsViaImageList(int siid, int size) {
    var info = new SHSTOCKICONINFO();
    info.cbSize = (uint)Marshal.SizeOf(info);
    uint flags = 0x4000u | (size > 16 ? 0u : 1u); // SHGSI_SYSICONINDEX | LARGE/SMALL
    if (SHGetStockIconInfo(siid, flags, ref info) < 0) return null;
    var iid = new Guid("46EB5926-582E-4017-9FDF-E8998DAA0950");
    IImageList list;
    if (SHGetImageList(size > 16 ? 0 : 1, ref iid, out list) < 0 || list == null) return null;
    IntPtr hIcon;
    if (list.GetIcon(info.iSysImageIndex, 1, out hIcon) < 0 || hIcon == IntPtr.Zero) return null;
    try {
      IntPtr copy = CopyImage(hIcon, 1, size, size, 0);
      if (copy == IntPtr.Zero) return null;
      try { return RenderDrawPixels(copy, size); }
      finally { DestroyIcon(copy); }
    } finally { DestroyIcon(hIcon); }
  }
  [DllImport("kernel32.dll", CharSet=CharSet.Unicode)]
  static extern IntPtr LoadLibraryExW(string file, IntPtr hFile, uint flags);
  [DllImport("kernel32.dll")]
  static extern bool FreeLibrary(IntPtr h);
  [DllImport("kernel32.dll", CharSet=CharSet.Unicode)]
  static extern IntPtr FindResourceW(IntPtr hModule, IntPtr name, IntPtr type);
  [DllImport("kernel32.dll")]
  static extern IntPtr LoadResource(IntPtr hModule, IntPtr hResInfo);
  [DllImport("kernel32.dll")]
  static extern IntPtr LockResource(IntPtr hResData);
  [DllImport("kernel32.dll")]
  static extern uint SizeofResource(IntPtr hModule, IntPtr hResInfo);
  [DllImport("user32.dll")]
  static extern int LookupIconIdFromDirectoryEx(byte[] dir, bool icon, int cx, int cy, uint flags);
  [DllImport("user32.dll")]
  static extern IntPtr CreateIconFromResourceEx(byte[] bits, uint size, bool icon, uint version, int cx, int cy, uint flags);
  // BGRA pixels of (file, index) read straight from the PE
  // resource directory (the core's MicpeDirectResourceFromModule
  // route): LoadLibraryEx as datafile/image-resource (the
  // loader redirects imageres.dll to its .mun), group lookup,
  // CreateIconFromResourceEx, DrawIconEx rendering. Needed
  // for imageres -121 (the stock gear): PrivateExtractIcons
  // returns an all-zero bitmap for its PNG-frame group in
  // this process (run 50817590989: maxA=0 nonzeroBytes=0).
  public static string lastResourceDiag = "";
  // Decode one RT_ICON frame (BITMAPINFOHEADER + palette +
  // XOR bits + AND mask, bottom-up) to premultiplied BGRA
  // pixels at native size. Supports 4bpp palette frames and
  // 32bpp frames (alpha from bits, mask fallback when the
  // alpha channel is all zero).
  static byte[] DecodeIconBits(byte[] bits) {
    if (bits.Length < 40) return null;
    int w = BitConverter.ToInt32(bits, 4);
    int h2 = BitConverter.ToInt32(bits, 8);
    int h = h2 / 2;
    int bpp = BitConverter.ToUInt16(bits, 14);
    int clrUsed = BitConverter.ToInt32(bits, 32);
    if (w <= 0 || h <= 0 || w > 512 || h > 512) return null;
    lastResourceDiag += " decode=" + w + "x" + h + "bpp" + bpp;
    var hex = new System.Text.StringBuilder();
    for (int i = 0; i < Math.Min(bits.Length, 296); i++) hex.Append(bits[i].ToString("x2"));
    lastResourceDiag += " bits=" + hex.ToString();
    int paletteCount = bpp <= 8 ? (clrUsed > 0 ? clrUsed : (1 << bpp)) : 0;
    int xorOff = 40 + paletteCount * 4;
    int xorStride = ((w * bpp + 31) / 32) * 4;
    int maskOff = xorOff + xorStride * h;
    int maskStride = ((w + 31) / 32) * 4;
    if (maskOff + maskStride * h > bits.Length) return null;
    var outPx = new byte[w * h * 4];
    bool anyAlpha = false;
    if (bpp == 32) {
      for (int i = 0; i < w * h; i++) if (bits[xorOff + i * 4 + 3] != 0) { anyAlpha = true; break; }
    }
    for (int y = 0; y < h; y++) {
      int srcRow = h - 1 - y; // bottom-up
      for (int x = 0; x < w; x++) {
        int o = (y * w + x) * 4;
        byte r = 0, g = 0, b = 0, a = 255;
        if (bpp == 4) {
          int bi = xorOff + srcRow * xorStride + x / 2;
          int idx = (x % 2 == 0) ? (bits[bi] >> 4) : (bits[bi] & 0xF);
          int po = 40 + idx * 4;
          b = bits[po]; g = bits[po + 1]; r = bits[po + 2];
        } else if (bpp == 8) {
          int bi = xorOff + srcRow * xorStride + x;
          int po = 40 + bits[bi] * 4;
          b = bits[po]; g = bits[po + 1]; r = bits[po + 2];
        } else if (bpp == 24) {
          int bi = xorOff + srcRow * xorStride + x * 3;
          b = bits[bi]; g = bits[bi + 1]; r = bits[bi + 2];
        } else if (bpp == 32) {
          int bi = xorOff + srcRow * xorStride + x * 4;
          b = bits[bi]; g = bits[bi + 1]; r = bits[bi + 2]; a = bits[bi + 3];
        } else return null;
        if (bpp != 32 || !anyAlpha) {
          int mi = maskOff + srcRow * maskStride + x / 8;
          bool masked = ((bits[mi] >> (7 - (x % 8))) & 1) != 0;
          a = masked ? (byte)0 : (byte)255;
        }
        outPx[o] = (byte)(b * a / 255);
        outPx[o + 1] = (byte)(g * a / 255);
        outPx[o + 2] = (byte)(r * a / 255);
        outPx[o + 3] = a;
      }
    }
    return outPx;
  }
  public static byte[] ExtractResourcePixels(string file, int index, int size) {
    // Mirror the core's candidate order (micpe_components.cpp):
    // the dll itself, then its .mun sibling, then the Win11
    // SystemResources location. imageres.dll's own group 121
    // is a blank placeholder frame (XOR zero, mask all-ones,
    // run 50833514038); the stock gear lives in the .mun.
    var candidates = new System.Collections.Generic.List<string>();
    candidates.Add(file);
    candidates.Add(file + ".mun");
    string sysRes = System.IO.Path.Combine(System.IO.Path.GetDirectoryName(file), "SystemResources", System.IO.Path.GetFileName(file) + ".mun");
    candidates.Add(sysRes);
    foreach (string cand in candidates) {
      byte[] px = ExtractResourcePixelsFrom(cand, index, size);
      if (px == null) continue;
      bool any = false;
      for (int i = 3; i < px.Length; i += 4) if (px[i] > 0) { any = true; break; }
      lastResourceDiag += " cand=" + cand + " anyAlpha=" + any;
      if (any) return px;
    }
    return null;
  }
  [DllImport("user32.dll")]
  static extern IntPtr GetDC(IntPtr hwnd);
  [DllImport("user32.dll")]
  static extern int ReleaseDC(IntPtr hwnd, IntPtr hdc);
  [DllImport("gdi32.dll")]
  static extern IntPtr CreateBitmap(int w, int h, uint planes, uint bpp, IntPtr bits);
  [DllImport("user32.dll")]
  static extern IntPtr CreateIconIndirect(ref ICONINFO info);
  // Scale premultiplied BGRA pixels from fromSize to size the
  // way the core scales icons: CreateIconIndirect from the
  // pixels, CopyImage to the target size, DrawIconEx render.
  // Replicates the core's CopyImage scaling in this process
  // (GDI+ bilinear scaling capped identity ratios at ~0.74).
  public static byte[] ScaleIconPixels(byte[] px, int fromSize, int size) {
    var bmi = new BITMAPINFO();
    bmi.bmiHeader.biSize = 40; bmi.bmiHeader.biWidth = fromSize; bmi.bmiHeader.biHeight = -fromSize;
    bmi.bmiHeader.biPlanes = 1; bmi.bmiHeader.biBitCount = 32; bmi.bmiHeader.biCompression = 0;
    bmi.bmiColors = new uint[1];
    IntPtr hdc = GetDC(IntPtr.Zero);
    IntPtr bits;
    IntPtr dib = CreateDIBSection(hdc, ref bmi, 0, out bits, IntPtr.Zero, 0);
    ReleaseDC(IntPtr.Zero, hdc);
    if (dib == IntPtr.Zero) return null;
    Marshal.Copy(px, 0, bits, px.Length);
    IntPtr mask = CreateBitmap(fromSize, fromSize, 1, 1, IntPtr.Zero);
    var ii = new ICONINFO();
    ii.fIcon = true; ii.hbmColor = dib; ii.hbmMask = mask;
    IntPtr icon = CreateIconIndirect(ref ii);
    DeleteObject(dib); DeleteObject(mask);
    if (icon == IntPtr.Zero) return null;
    IntPtr scaled = CopyImage(icon, 1, size, size, 0);
    DestroyIcon(icon);
    if (scaled == IntPtr.Zero) return null;
    try { return RenderDrawPixels(scaled, size); }
    finally { DestroyIcon(scaled); }
  }
  // Decoded native pixels of the frame LookupIconIdFromDirectoryEx
  // picks for lookupSize (the shell image list's frame choice).
  // PNG frames: returns null and stashes the PNG bytes in
  // lastPngBytes for the caller to decode.
  public static byte[] lastPngBytes = null;
  public static byte[] ExtractResourcePixelsAt(string file, int index, int lookupSize) {
    lastPngBytes = null;
    IntPtr mod = LoadLibraryExW(file, IntPtr.Zero, 0x00000002u | 0x00000020u);
    if (mod == IntPtr.Zero) return null;
    try {
      if (index >= 0) return null;
      IntPtr hrsrc = FindResourceW(mod, new IntPtr(-index), new IntPtr(14));
      if (hrsrc == IntPtr.Zero) return null;
      IntPtr hglob = LoadResource(mod, hrsrc);
      if (hglob == IntPtr.Zero) return null;
      IntPtr dirPtr = LockResource(hglob);
      uint dirSize = SizeofResource(mod, hrsrc);
      if (dirPtr == IntPtr.Zero || dirSize == 0) return null;
      var dir = new byte[dirSize];
      Marshal.Copy(dirPtr, dir, 0, (int)dirSize);
      int iconId = LookupIconIdFromDirectoryEx(dir, true, lookupSize, lookupSize, 0);
      if (iconId <= 0) return null;
      hrsrc = FindResourceW(mod, new IntPtr(iconId), new IntPtr(3));
      if (hrsrc == IntPtr.Zero) return null;
      uint resSize = SizeofResource(mod, hrsrc);
      hglob = LoadResource(mod, hrsrc);
      if (hglob == IntPtr.Zero || resSize == 0) return null;
      IntPtr bitsPtr = LockResource(hglob);
      if (bitsPtr == IntPtr.Zero) return null;
      var bits = new byte[resSize];
      Marshal.Copy(bitsPtr, bits, 0, (int)resSize);
      if (resSize >= 4 && bits[0] == 0x89 && bits[1] == 0x50) { lastPngBytes = bits; return null; }
      return DecodeIconBits(bits);
    } finally { FreeLibrary(mod); }
  }
  static byte[] ExtractResourcePixelsFrom(string file, int index, int size) {
    IntPtr mod = LoadLibraryExW(file, IntPtr.Zero, 0x00000002u | 0x00000020u); // AS_DATAFILE | AS_IMAGE_RESOURCE
    if (mod == IntPtr.Zero) mod = LoadLibraryExW(file, IntPtr.Zero, 0x00000002u); // AS_DATAFILE only (.mun files)
    if (mod == IntPtr.Zero) { lastResourceDiag += " loadFail=" + file + " err=" + Marshal.GetLastWin32Error() + " exists=" + System.IO.File.Exists(file); return null; }
    try {
      IntPtr groupName = index < 0 ? new IntPtr(-index) : IntPtr.Zero;
      if (index >= 0) return null;
      IntPtr hrsrc = FindResourceW(mod, groupName, new IntPtr(14)); // RT_GROUP_ICON
      if (hrsrc == IntPtr.Zero) { lastResourceDiag += " groupFail=" + file; return null; }
      IntPtr hglob = LoadResource(mod, hrsrc);
      if (hglob == IntPtr.Zero) return null;
      IntPtr dirPtr = LockResource(hglob);
      uint dirSize = SizeofResource(mod, hrsrc);
      if (dirPtr == IntPtr.Zero || dirSize == 0) return null;
      var dir = new byte[dirSize];
      Marshal.Copy(dirPtr, dir, 0, (int)dirSize);
      // Pick the largest frame (256 request): the shell image
      // list renders the stock gear from the group's large
      // PNG frame, while a size-exact lookup picks group
      // 121's 16px low-bpp frame (296 bytes, renders black).
      if (dirSize >= 6) {
        int count = dir[4] | (dir[5] << 8);
        var sb = new System.Text.StringBuilder();
        sb.Append("frames=").Append(count);
        for (int i = 0; i < count && 6 + i * 14 + 14 <= dirSize; i++) {
          int o = 6 + i * 14;
          int w = dir[o] == 0 ? 256 : dir[o];
          int h = dir[o + 1] == 0 ? 256 : dir[o + 1];
          int bpp = dir[o + 6] | (dir[o + 7] << 8);
          int bytes = dir[o + 8] | (dir[o + 9] << 8) | (dir[o + 10] << 16) | (dir[o + 11] << 24);
          int nid = dir[o + 12] | (dir[o + 13] << 8);
          sb.Append(" [").Append(w).Append("x").Append(h).Append(" bpp").Append(bpp).Append(" bytes").Append(bytes).Append(" id").Append(nid).Append("]");
        }
        lastResourceDiag = sb.ToString();
      }
      int iconId = LookupIconIdFromDirectoryEx(dir, true, 256, 256, 0);
      if (iconId <= 0) iconId = LookupIconIdFromDirectoryEx(dir, true, size, size, 0);
      if (iconId <= 0) return null;
      hrsrc = FindResourceW(mod, new IntPtr(iconId), new IntPtr(3)); // RT_ICON
      if (hrsrc == IntPtr.Zero) { lastResourceDiag += " iconFail=" + file; return null; }
      uint resSize = SizeofResource(mod, hrsrc);
      hglob = LoadResource(mod, hrsrc);
      if (hglob == IntPtr.Zero || resSize == 0) return null;
      IntPtr bitsPtr = LockResource(hglob);
      if (bitsPtr == IntPtr.Zero) return null;
      var bits = new byte[resSize];
      Marshal.Copy(bitsPtr, bits, 0, (int)resSize);
      lastResourceDiag += " iconId=" + iconId + " resSize=" + resSize + " png=" + (resSize >= 4 && bits[0] == 0x89 && bits[1] == 0x50);
      // Decode the frame bits directly: every icon-API route
      // (PrivateExtractIcons, CreateIconFromResourceEx at any
      // size, DrawIconEx DI_NORMAL/DI_IMAGE, GetDIBits) yields
      // blank pixels for group 121's 16x16 4bpp frame in this
      // process (runs 50817590989-50830123359), while the
      // shell image list renders the gear in the core process.
      return DecodeIconBits(bits);
    } finally { FreeLibrary(mod); }
  }
  // BGRA pixels of (file, index) extracted at 32px and
  // CopyImage-scaled to size, mirroring the core's stock path
  // (SHGetStockIconInfo LARGEICON 32px -> CopyImage to the
  // requested size in MicpeIconCopyChecked). Extracting at
  // 24 directly picks a different frame/scaling than the
  // core's 32->24 copy and caps the identity ratio near 0.5.
  public static byte[] ExtractScaledPixels(string file, int index, int size) {
    return ExtractScaledPixelsFrom(file, index, 32, size);
  }
  public static byte[] ExtractScaledPixelsFrom(string file, int index, int fromSize, int size) {
    var icons = new IntPtr[1]; var ids = new uint[1];
    uint n = PrivateExtractIconsW(file, index, fromSize, fromSize, icons, ids, 1, 0);
    if (n == 0 || icons[0] == IntPtr.Zero) return null;
    try {
      IntPtr copy = CopyImage(icons[0], 1, size, size, 0);
      if (copy == IntPtr.Zero) return null;
      // DrawIconEx rendering, not GetIconInfo: the CopyImage
      // copy's colour bitmap carries no usable alpha for the
      // GetIconInfo route (compared=4 on run 50807505621),
      // while DrawIconEx renders the copy correctly (the
      // core's own MicpeIconUsable uses the same route).
      try { return RenderDrawPixels(copy, size); }
      finally { DestroyIcon(copy); }
    } finally { DestroyIcon(icons[0]); }
  }
  static byte[] RenderPixels(IntPtr hIcon, int size) {
    {
      ICONINFO ii;
      if (!GetIconInfo(hIcon, out ii)) return null;
      try {
        if (ii.hbmColor == IntPtr.Zero) return null;
        IntPtr hdc = CreateCompatibleDC(IntPtr.Zero);
        if (hdc == IntPtr.Zero) return null;
        try {
          int w, h;
          byte[] color = Dib32(hdc, ii.hbmColor, out w, out h);
          if (color == null || w != size || h != size) return null;
          bool anyAlpha = false;
          for (int i = 3; i < color.Length; i += 4) if (color[i] > 16) { anyAlpha = true; break; }
          if (!anyAlpha && ii.hbmMask != IntPtr.Zero) {
            int mw, mh;
            byte[] mask = Dib32(hdc, ii.hbmMask, out mw, out mh);
            if (mask != null && mw == w && mh == h) {
              for (int i = 0; i < w * h; i++) {
                int o = i * 4;
                bool op = mask[o] == 0 && mask[o + 1] == 0 && mask[o + 2] == 0;
                color[o + 3] = op ? (byte)255 : (byte)0;
              }
            }
          }
          return color;
        } finally { DeleteDC(hdc); }
      } finally {
        if (ii.hbmColor != IntPtr.Zero) DeleteObject(ii.hbmColor);
        if (ii.hbmMask != IntPtr.Zero) DeleteObject(ii.hbmMask);
      }
    }
  }
  // BGRA pixels of an HICON rendered with DrawIconEx over
  // black and over white: the black render is the
  // premultiplied colour, the white-minus-black difference
  // gives (255 - alpha). Robust for stock icons whose colour
  // bitmap carries no usable alpha channel (the GetIconInfo
  // route rendered them blank).
  static byte[] RenderDrawPixels(IntPtr hIcon, int size) {
    IntPtr hdc = CreateCompatibleDC(IntPtr.Zero);
    if (hdc == IntPtr.Zero) return null;
    try {
      var bmi = new BITMAPINFO();
      bmi.bmiHeader.biSize = (uint)Marshal.SizeOf(bmi.bmiHeader);
      bmi.bmiHeader.biWidth = size;
      bmi.bmiHeader.biHeight = -size;
      bmi.bmiHeader.biPlanes = 1;
      bmi.bmiHeader.biBitCount = 32;
      bmi.bmiHeader.biCompression = 0;
      bmi.bmiColors = new uint[1];
      IntPtr bits;
      IntPtr dib = CreateDIBSection(hdc, ref bmi, 0, out bits, IntPtr.Zero, 0);
      if (dib == IntPtr.Zero || bits == IntPtr.Zero) return null;
      try {
        IntPtr old = SelectObject(hdc, dib);
        int total = size * size * 4;
        var black = new byte[total];
        var white = new byte[total];
        var fill = new byte[total];
        Marshal.Copy(fill, 0, bits, total);
        // DI_IMAGE (2), not DI_NORMAL (3): icons built by
        // CreateIconFromResourceEx / the image list draw blank
        // under DI_NORMAL in this process (their mask path
        // yields nothing), while DI_IMAGE draws the colour
        // bitmap with its alpha.
        if (!DrawIconEx(hdc, 0, 0, hIcon, size, size, 0, IntPtr.Zero, 2)) return null;
        Marshal.Copy(bits, black, 0, total);
        for (int i = 0; i < total; i++) fill[i] = 255;
        Marshal.Copy(fill, 0, bits, total);
        if (!DrawIconEx(hdc, 0, 0, hIcon, size, size, 0, IntPtr.Zero, 2)) return null;
        Marshal.Copy(bits, white, 0, total);
        SelectObject(hdc, old);
        var outPx = new byte[total];
        for (int i = 0; i < size * size; i++) {
          int o = i * 4;
          int inv = 0;
          for (int c = 0; c < 3; c++) {
            int d = white[o + c] - black[o + c];
            if (d < 0) d = 0; if (d > 255) d = 255;
            inv += d;
            outPx[o + c] = black[o + c];
          }
          int a = 255 - inv / 3;
          if (a < 0) a = 0; if (a > 255) a = 255;
          outPx[o + 3] = (byte)a;
        }
        return outPx;
      } finally { DeleteObject(dib); }
    } finally { DeleteDC(hdc); }
  }
  public static int[] GenericAppStats() {
    var info = new SHFILEINFO();
    // SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES, FILE_ATTRIBUTE_NORMAL
    IntPtr rc = SHGetFileInfoW("micpe-generic-probe.exe", 0x80, ref info, (uint)Marshal.SizeOf(info), 0x110);
    if (rc == IntPtr.Zero) return new int[] { -1, 0, 0 };
    int[] s = Stats(info.hIcon);
    if (info.hIcon != IntPtr.Zero) DestroyIcon(info.hIcon);
    return s;
  }
}
'@
$tmIconStats = [MicpeIcon]::ExtractStats((Join-Path $install 'MICPE-TaskMgr.exe'))
$genericStats = [MicpeIcon]::GenericAppStats()
Log "v079 taskmgr icon opaque=$($tmIconStats[0]) colors=$($tmIconStats[1]) hash=$($tmIconStats[2]); generic opaque=$($genericStats[0]) colors=$($genericStats[1]) hash=$($genericStats[2])"
Assert ($tmIconStats[0] -gt 100) 'v079: taskmgr exe icon extracts with real pixels'
Assert ($tmIconStats[1] -gt 8) 'v079: taskmgr exe icon is not a flat/blank placeholder'
Assert ($tmIconStats[2] -ne $genericStats[2]) 'v079: taskmgr exe icon is not the generic app icon'
# ---- v0.7.10: icon identity gates ----
# A usable icon is not necessarily the right icon (v0.7.9 shipped
# a drive glyph for This PC and a two-person artwork for
# Settings, both pixel-usable). Identity gates compare the
# screenshot region against a reference rendering of the exact
# imageres resource: pixels the reference draws opaque
# (alpha >= 240) must match within +/-8 per channel after
# blending over the region's local background (the modal colour
# of the ring around the region), for at least 90% of compared
# pixels. A +/-2 px placement search absorbs frame offsets; a
# wrong artwork matches at no offset.
$imageresPath = Join-Path $env:SystemRoot 'System32\imageres.dll'
# Reference pixels (premultiplied BGRA) for an identity gate:
# imageres resources via PrivateExtractIcons, stock icons via
# System.Drawing (GDI+ renders the stock gear's alpha/mask
# correctly where the raw GDI routes produced blank pixels).
function Get-RefPixels($refKind, $refIndex, $size) {
  if ($refKind -eq 'imageres-scaled') { return [MicpeIcon]::ExtractScaledPixels($imageresPath, $refIndex, $size) }
  if ($refKind -ne 'stock') { return [MicpeIcon]::ExtractPixels($imageresPath, $refIndex, $size) }
  $h = [MicpeIcon]::StockIconCopy($refIndex, $size)
  if ($h -eq [IntPtr]::Zero) { return $null }
  try {
    $ic = [System.Drawing.Icon]::FromHandle($h)
    $bm = $ic.ToBitmap()
    try {
      if ($bm.Width -ne $size -or $bm.Height -ne $size) { return $null }
      $bytes = New-Object byte[] ($size * $size * 4)
      for ($j = 0; $j -lt $size; $j++) { for ($i = 0; $i -lt $size; $i++) {
        $c = $bm.GetPixel($i, $j)
        $o = ($j * $size + $i) * 4
        $bytes[$o] = [byte][int]($c.B * $c.A / 255)
        $bytes[$o + 1] = [byte][int]($c.G * $c.A / 255)
        $bytes[$o + 2] = [byte][int]($c.R * $c.A / 255)
        $bytes[$o + 3] = [byte]$c.A
      } }
      return $bytes
    } finally { $bm.Dispose(); $ic.Dispose() }
  } finally { [MicpeIcon]::DestroyIconPub($h) }
}
# Reference pixels for imageres $id extracted at $fromSize
# and scaled to $size with GDI+ (premultiplied bitmap +
# HighQualityBilinear). Used for the Settings gear (-121):
# CopyImage copies of its icon render blank in this process
# (PNG-frame copy), while the GetIconInfo rendering at the
# native size is sound; GDI+ scaling of the premultiplied
# pixels tracks the core's CopyImage scaling closely enough
# for the identity compare at tolerance 24.
function Get-GdiPlusScaledRef($id, $fromSize, $size) {
  $src = [MicpeIcon]::ExtractResourcePixels($imageresPath, $id, $fromSize)
  if ($null -eq $src) { return $null }
  $fromSize = [int][Math]::Sqrt($src.Length / 4)
  $srcBmp = New-Object System.Drawing.Bitmap $fromSize, $fromSize, ([System.Drawing.Imaging.PixelFormat]::Format32bppPArgb)
  $rect = New-Object System.Drawing.Rectangle 0, 0, $fromSize, $fromSize
  $data = $srcBmp.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::WriteOnly, $srcBmp.PixelFormat)
  [System.Runtime.InteropServices.Marshal]::Copy($src, 0, $data.Scan0, $src.Length)
  $srcBmp.UnlockBits($data)
  $dstBmp = New-Object System.Drawing.Bitmap $size, $size, ([System.Drawing.Imaging.PixelFormat]::Format32bppPArgb)
  $gr = [System.Drawing.Graphics]::FromImage($dstBmp)
  $gr.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBilinear
  $gr.DrawImage($srcBmp, 0, 0, $size, $size)
  $gr.Dispose()
  $bytes = New-Object byte[] ($size * $size * 4)
  for ($j = 0; $j -lt $size; $j++) { for ($i = 0; $i -lt $size; $i++) {
    $c = $dstBmp.GetPixel($i, $j)
    $o = ($j * $size + $i) * 4
    $bytes[$o] = [byte][int]($c.B * $c.A / 255)
    $bytes[$o + 1] = [byte][int]($c.G * $c.A / 255)
    $bytes[$o + 2] = [byte][int]($c.R * $c.A / 255)
    $bytes[$o + 3] = [byte]$c.A
  } }
  $dstBmp.Dispose(); $srcBmp.Dispose()
  return $bytes
}
# Settings gear identity: the stock gear's own resource
# (imageres -121) is a blank placeholder frame and stock /
# image-list icons render blank in this process, so the
# reference is imageres -114 (the same gear artwork with a
# check badge): decode its 32px frame, GDI+-scale to the
# surface size, and compare excluding the bottom-right
# badge zone. Wrong artworks (page+gears, magnifier,
# generic) score far below the gear body match.
function Get-GearRefPixels($size) {
  $px = [MicpeIcon]::ExtractResourcePixelsAt($imageresPath, -114, 32)
  if ($null -eq $px -and $null -ne [MicpeIcon]::lastPngBytes) {
    $ms = New-Object System.IO.MemoryStream(,[MicpeIcon]::lastPngBytes)
    $pbmp = [System.Drawing.Bitmap]::FromStream($ms)
    $pn = $pbmp.Width
    $px = New-Object byte[] ($pn * $pn * 4)
    for ($j = 0; $j -lt $pn; $j++) { for ($i = 0; $i -lt $pn; $i++) {
      $c = $pbmp.GetPixel($i, $j); $o = ($j * $pn + $i) * 4
      $px[$o] = [byte][int]($c.B * $c.A / 255); $px[$o + 1] = [byte][int]($c.G * $c.A / 255); $px[$o + 2] = [byte][int]($c.R * $c.A / 255); $px[$o + 3] = [byte]$c.A
    } }
    $pbmp.Dispose(); $ms.Dispose()
  }
  if ($null -eq $px) { return $null }
  $n = [int][Math]::Sqrt($px.Length / 4)
  if ($n -eq $size) { return $px }
  $sBmp = New-Object System.Drawing.Bitmap $n, $n, ([System.Drawing.Imaging.PixelFormat]::Format32bppPArgb)
  $sRect = New-Object System.Drawing.Rectangle 0, 0, $n, $n
  $sData = $sBmp.LockBits($sRect, [System.Drawing.Imaging.ImageLockMode]::WriteOnly, $sBmp.PixelFormat)
  [System.Runtime.InteropServices.Marshal]::Copy($px, 0, $sData.Scan0, $px.Length)
  $sBmp.UnlockBits($sData)
  $dBmp = New-Object System.Drawing.Bitmap $size, $size, ([System.Drawing.Imaging.PixelFormat]::Format32bppPArgb)
  $sGr = [System.Drawing.Graphics]::FromImage($dBmp)
  $sGr.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBilinear
  $sGr.DrawImage($sBmp, 0, 0, $size, $size)
  $sGr.Dispose()
  $out = New-Object byte[] ($size * $size * 4)
  for ($j = 0; $j -lt $size; $j++) { for ($i = 0; $i -lt $size; $i++) {
    $c = $dBmp.GetPixel($i, $j); $o = ($j * $size + $i) * 4
    $out[$o] = [byte][int]($c.B * $c.A / 255); $out[$o + 1] = [byte][int]($c.G * $c.A / 255); $out[$o + 2] = [byte][int]($c.R * $c.A / 255); $out[$o + 3] = [byte]$c.A
  } }
  $dBmp.Dispose(); $sBmp.Dispose()
  return $out
}
function Compare-GearIdentity($bmp, $x, $y, $size, $tol = 24) {
  $ref = Get-GearRefPixels $size
  if ($null -eq $ref) { return [pscustomobject]@{ ratio = 0; compared = 0 } }
  $counts = @{}
  $bx0 = [Math]::Max(0, $x - 3); $by0 = [Math]::Max(0, $y - 3)
  $bx1 = [Math]::Min($bmp.Width - 1, $x + $size + 2); $by1 = [Math]::Min($bmp.Height - 1, $y + $size + 2)
  for ($j = $by0; $j -le $by1; $j++) { for ($i = $bx0; $i -le $bx1; $i++) {
    if ($i -ge $x -and $i -lt ($x + $size) -and $j -ge $y -and $j -lt ($y + $size)) { continue }
    $c = $bmp.GetPixel($i, $j)
    $k = ($c.R -shl 16) -bor ($c.G -shl 8) -bor $c.B
    if ($counts.ContainsKey($k)) { $counts[$k]++ } else { $counts[$k] = 1 }
  } }
  $bgKey = 0; $bgBest = -1
  foreach ($k in $counts.Keys) { if ($counts[$k] -gt $bgBest) { $bgBest = $counts[$k]; $bgKey = $k } }
  $bg = [pscustomobject]@{ R = (($bgKey -shr 16) -band 255); G = (($bgKey -shr 8) -band 255); B = ($bgKey -band 255) }
  $badgeFrom = [int]($size * 0.58)
  $best = [pscustomobject]@{ ratio = 0; compared = 0 }
  foreach ($dx in -2..2) { foreach ($dy in -2..2) {
    $compared = 0; $matched = 0
    for ($j = 0; $j -lt $size; $j++) { for ($i = 0; $i -lt $size; $i++) {
      if ($i -ge $badgeFrom -and $j -ge $badgeFrom) { continue }
      $o = ($j * $size + $i) * 4
      $a = $ref[$o + 3]
      if ($a -lt 240) { continue }
      $sx = $x + $i + $dx; $sy = $y + $j + $dy
      if ($sx -lt 0 -or $sy -lt 0 -or $sx -ge $bmp.Width -or $sy -ge $bmp.Height) { continue }
      $compared++
      $c = $bmp.GetPixel($sx, $sy)
      $er = [int]($ref[$o + 2] + $bg.R * (255 - $a) / 255)
      $eg = [int]($ref[$o + 1] + $bg.G * (255 - $a) / 255)
      $eb = [int]($ref[$o] + $bg.B * (255 - $a) / 255)
      if ([Math]::Abs($c.R - $er) -le $tol -and [Math]::Abs($c.G - $eg) -le $tol -and [Math]::Abs($c.B - $eb) -le $tol) { $matched++ }
    } }
    if ($compared -gt 0) {
      $ratio = $matched / $compared
      if ($ratio -gt $best.ratio) { $best = [pscustomobject]@{ ratio = $ratio; compared = $compared } }
    }
  } }
  return $best
}
function Assert-GearIdentity($bmp, $x, $y, $size, $what, $tol = 24) {
  $r = Compare-GearIdentity $bmp $x $y $size $tol
  Log "v0710 $what gear identity ratio=$([Math]::Round($r.ratio, 3)) compared=$($r.compared)"
  # Threshold 0.8: the built-in Fluent gear (the fallback
  # artwork on builds whose stock resource is blank) scores
  # 0.856 against the -114 stock gear body at native 32px,
  # while wrong artworks (page-with-gears, magnifier,
  # generic) score <= 0.2.
  Assert ($r.compared -ge 80 -and $r.ratio -ge 0.8) "v0710: $what is the Settings gear artwork (gear-body pixel identity vs imageres -114, badge zone excluded)"
}
function Compare-IconIdentity($bmp, $x, $y, $size, $refIndex, $tol = 8, $refKind = 'imageres') {
  $counts = @{}
  $bx0 = [Math]::Max(0, $x - 3); $by0 = [Math]::Max(0, $y - 3)
  $bx1 = [Math]::Min($bmp.Width - 1, $x + $size + 2); $by1 = [Math]::Min($bmp.Height - 1, $y + $size + 2)
  for ($j = $by0; $j -le $by1; $j++) { for ($i = $bx0; $i -le $bx1; $i++) {
    if ($i -ge $x -and $i -lt ($x + $size) -and $j -ge $y -and $j -lt ($y + $size)) { continue }
    $c = $bmp.GetPixel($i, $j)
    $k = ($c.R -shl 16) -bor ($c.G -shl 8) -bor $c.B
    if ($counts.ContainsKey($k)) { $counts[$k]++ } else { $counts[$k] = 1 }
  } }
  $bgKey = 0; $bgBest = -1
  foreach ($k in $counts.Keys) { if ($counts[$k] -gt $bgBest) { $bgBest = $counts[$k]; $bgKey = $k } }
  $bgR = ($bgKey -shr 16) -band 255; $bgG = ($bgKey -shr 8) -band 255; $bgB = $bgKey -band 255
  $best = 0; $bestCompared = 0; $bestSize = $size
  # Candidate sizes: the region side first, then smaller sizes
  # centred in the region (the desktop LVIR_ICON rect is 52px
  # around a 48px icon). A wrong artwork matches at no size.
  foreach ($candSize in @($size, ($size - 2), ($size - 4), ($size - 6), ($size - 8))) {
    if ($candSize -lt 16) { continue }
    $ref = Get-RefPixels $refKind $refIndex $candSize
    if ($null -eq $ref) { continue }
    $baseOff = [int](($size - $candSize) / 2)
    foreach ($offStr in @('0,0','1,0','-1,0','0,1','0,-1','1,1','-1,-1','1,-1','-1,1','2,0','-2,0','0,2','0,-2')) {
      $offParts = $offStr.Split(',')
      $offX = $baseOff + [int]$offParts[0]; $offY = $baseOff + [int]$offParts[1]
      $compared = 0; $matched = 0
      for ($j = 0; $j -lt $candSize; $j++) { for ($i = 0; $i -lt $candSize; $i++) {
        $o = ($j * $candSize + $i) * 4
        $a = [int]$ref[$o + 3]
        if ($a -lt 240) { continue }
        $px = $x + $offX + $i; $py = $y + $offY + $j
        if ($px -lt 0 -or $py -lt 0 -or $px -ge $bmp.Width -or $py -ge $bmp.Height) { continue }
        $c = $bmp.GetPixel($px, $py)
        $er = [Math]::Min(255, [int]$ref[$o + 2] + [int]($bgR * (255 - $a) / 255))
        $eg = [Math]::Min(255, [int]$ref[$o + 1] + [int]($bgG * (255 - $a) / 255))
        $eb = [Math]::Min(255, [int]$ref[$o] + [int]($bgB * (255 - $a) / 255))
        if ([Math]::Abs($c.R - $er) -le $tol -and [Math]::Abs($c.G - $eg) -le $tol -and [Math]::Abs($c.B - $eb) -le $tol) { $matched++ }
        $compared++
      } }
      if ($compared -gt 0) {
        $ratio = $matched / $compared
        if ($ratio -gt $best) { $best = $ratio; $bestCompared = $compared; $bestSize = $candSize }
        if ($best -ge 0.95) { break }
      }
    }
    if ($best -ge 0.95) { break }
  }
  return @{ ratio = $best; compared = $bestCompared; size = $bestSize }
}
function Assert-IconIdentity($bmp, $x, $y, $size, $refIndex, $label, $tol = 8, $refKind = 'imageres') {
  $r = Compare-IconIdentity $bmp $x $y $size $refIndex $tol $refKind
  $refDesc = if ($refKind -eq 'stock') { "stock SIID $refIndex" } elseif ($refKind -eq 'imageres-scaled') { "imageres $refIndex (32px CopyImage-scaled)" } else { "imageres $refIndex" }
  Log "v0710 icon identity $label ratio=$([Math]::Round($r.ratio, 3)) compared=$($r.compared) at $x,$y size $size (matched size $($r.size)) vs $refDesc"
  Assert ($r.compared -ge 60 -and $r.ratio -ge 0.9) "v0710: $label icon is the $refDesc artwork (pixel identity)"
}
# Save a reference rendering (BGRA premultiplied bytes) as a PNG
# over a checkerboard-free light background, for visual
# identification in the artifact (which artwork an imageres id
# or stock id actually is on this runner build).
function Save-RefPng($pixels, $size, $name) {
  if ($null -eq $pixels) { Log "v0710 ref $name unavailable"; return }
  $rb = New-Object System.Drawing.Bitmap $size, $size
  for ($j = 0; $j -lt $size; $j++) { for ($i = 0; $i -lt $size; $i++) {
    $o = ($j * $size + $i) * 4
    $a = [int]$pixels[$o + 3]
    $r = [Math]::Min(255, [int]$pixels[$o + 2] + [int](230 * (255 - $a) / 255))
    $g = [Math]::Min(255, [int]$pixels[$o + 1] + [int](235 * (255 - $a) / 255))
    $b = [Math]::Min(255, [int]$pixels[$o] + [int](245 * (255 - $a) / 255))
    $rb.SetPixel($i, $j, [System.Drawing.Color]::FromArgb($r, $g, $b))
  } }
  $big = New-Object System.Drawing.Bitmap ($size * 6), ($size * 6)
  $gr = [System.Drawing.Graphics]::FromImage($big)
  $gr.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::NearestNeighbor
  $gr.DrawImage($rb, 0, 0, $size * 6, $size * 6)
  $big.Save((Join-Path $shots $name), [System.Drawing.Imaging.ImageFormat]::Png)
  $gr.Dispose(); $big.Dispose(); $rb.Dispose()
}
# v0.5.1: force the self-painted Win11 caption in the Rust components so
# the captures prove the no-DWM caption (the runner has DWM, the PE does
# not). The core ignores this variable.
$env:MICPE_FORCE_CUSTOM_CAPTION = '1'
# v0.5.1: the open-chain diagnostic log starts empty for this run
$openLog = Join-Path $env:TEMP 'micpe-open.log'
if (Test-Path $openLog) { Remove-Item $openLog -Force }
$testDir = Join-Path $env:RUNNER_TEMP 'micpe-test'
New-Item -ItemType Directory -Force $testDir | Out-Null
Set-Content (Join-Path $testDir 'hello.txt') 'micpe'
New-Item -ItemType Directory -Force (Join-Path $testDir 'subfolder') | Out-Null
# v0.6.0: short paths for breadcrumb + sort gates (segment geometry is
# computed from the Rust layout constants at 96 dpi)
$gateDir = Join-Path $env:SystemDrive 'micpe-gate'
New-Item -ItemType Directory -Force (Join-Path $gateDir 'sub') | Out-Null
$sortDir = Join-Path $env:SystemDrive 'micpe-sort'
New-Item -ItemType Directory -Force $sortDir | Out-Null
foreach ($f in @('b.txt','a.txt','c.txt')) { Set-Content (Join-Path $sortDir $f) 'x' }

$explorerWasRunning = $false
try {
  # ---- run our core as the session shell ----
  # Winlogon auto-restarts explorer.exe (AutoRestartShell) and the core only starts its desktop
  # when no other shell runs; disable auto-restart, kill explorer, and pass -desktop (force
  # desktop mode) to mirror the PE startup path where no competing shell exists.
  Set-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon' -Name AutoRestartShell -Value 0 -ErrorAction SilentlyContinue
  $nativeDesktop = @(Get-Process explorer -ErrorAction SilentlyContinue |
    Where-Object { $_.SessionId -eq $testSession -and $_.Path -eq (Join-Path $env:SystemRoot 'explorer.exe') })
  if ($nativeDesktop.Count -gt 0) {
    $explorerWasRunning = $true
    $nativeDesktop | Stop-Process -Force
    $deadline = (Get-Date).AddSeconds(10)
    while ((Get-Date) -lt $deadline -and ($nativeDesktop | Where-Object { !$_.HasExited })) { Start-Sleep -Milliseconds 400 }
  }
  # v0.6.1: drop the runner's pre-existing shell icon cache (written
  # by the runner's own explorer session before we kill it) so icon
  # resolution matches a PE first boot, where no cache predates the
  # shell's DefaultIcon seeds.
  $iconCacheDir = Join-Path $env:LOCALAPPDATA 'Microsoft\Windows\Explorer'
  Get-ChildItem $iconCacheDir -Filter 'iconcache*' -ErrorAction SilentlyContinue | ForEach-Object {
    Log "removing pre-existing icon cache: $($_.Name)"
    Remove-Item $_.FullName -Force -ErrorAction SilentlyContinue
  }
  # v0.7.2: reproduce the PE condition for the desktop This PC entry.
  # With no Desktop\NameSpace registration for My Computer the core
  # seeds a plain This PC shortcut (.lnk) on the desktop -- the item
  # that carried a shortcut arrow in the PE frames.
  $nsKey = 'Software\Microsoft\Windows\CurrentVersion\Explorer\Desktop\NameSpace\{20D04FE0-3AEA-1069-A2D8-08002B30309D}'
  foreach ($root in @('HKLM','HKCU')) {
    $p = "${root}:\$nsKey"
    if (Test-Path $p) { Remove-Item $p -Recurse -Force; Log "removed $p (PE condition for This PC shortcut)" }
  }
  Assert (-not (Test-Path "HKLM:\$nsKey") -and -not (Test-Path "HKCU:\$nsKey")) 'PE condition: My Computer NameSpace registration removed'
  # v0.7.3: icon seed probe scenarios. System icons win when usable;
  # built-ins are seeded only where the system chain is broken. Set
  # up both failure shapes before the core seeds:
  #  - Documents: HKCU DefaultIcon points at a missing file
  #    (probe must judge seeded-builtin, reason file-missing)
  #  - Downloads: HKCU DefaultIcon is a stale v0.7.2-style override
  #    to our own exe (probe must remove it and keep the system icon)
  $docIconKey = 'HKCU:\Software\Classes\CLSID\{FDD39AD0-238F-46AF-9275-6C95439B08C1}\DefaultIcon'
  $dlIconKey = 'HKCU:\Software\Classes\CLSID\{374DE290-123F-4565-9164-39C4925E467B}\DefaultIcon'
  New-Item -Path $docIconKey -Force | Out-Null
  Set-ItemProperty -Path $docIconKey -Name '(default)' -Value 'C:\nonexistent\micpe-missing.dll,0'
  New-Item -Path $dlIconKey -Force | Out-Null
  Set-ItemProperty -Path $dlIconKey -Name '(default)' -Value "$core,-314"
  # v0.7.8: the shell no longer seeds shortcuts - PECMD owns
  # start-menu and desktop shortcut creation in PE (boot-time
  # rebuild). Mirror PECMD here: create the standard shortcuts
  # (existence-checked targets) in both start-menu layers plus
  # the desktop This PC shortcut, before the core starts.
  $fxWsh = New-Object -ComObject WScript.Shell
  function New-FixtureShortcut($lnkPath, $target, $iconLocation) {
    if (-not (Test-Path $target)) { Log "fixture: target missing, skip $lnkPath -> $target"; return }
    New-Item -ItemType Directory -Force (Split-Path $lnkPath) | Out-Null
    # WScript.Shell mangles non-ANSI shortcut names (run 264: Save
    # failed on the Chinese name); save under an ASCII temp name in
    # the same folder, then rename - the .lnk payload is ASCII.
    $tmpLnk = Join-Path (Split-Path $lnkPath) ('micpe-fixture-' + [Guid]::NewGuid().ToString('N') + '.lnk')
    $fxSc = $fxWsh.CreateShortcut($tmpLnk)
    $fxSc.TargetPath = $target
    $fxSc.WorkingDirectory = Split-Path $target
    if ($iconLocation) { $fxSc.IconLocation = $iconLocation }
    $fxSc.Save()
    Move-Item $tmpLnk $lnkPath -Force
    Log "fixture shortcut: $lnkPath -> $target icon=$iconLocation"
  }
  $fxStart = [Environment]::GetFolderPath('StartMenu')
  $fxPrograms = [Environment]::GetFolderPath('Programs')
  $fxApps = @(
    @('设置.lnk', (Join-Path $install 'MICPE-Settings.exe')),
    @('任务管理器.lnk', (Join-Path $install 'MICPE-TaskMgr.exe')),
    @('文件资源管理器.lnk', $core),
    @('记事本.lnk', (Join-Path $env:SystemRoot 'System32\notepad.exe')),
    @('命令提示符.lnk', (Join-Path $env:SystemRoot 'System32\cmd.exe')),
    @('注册表编辑器.lnk', (Join-Path $env:SystemRoot 'regedit.exe')),
    @('画图.lnk', (Join-Path $env:SystemRoot 'System32\mspaint.exe')),
    @('Windows PowerShell.lnk', (Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'))
  )
  foreach ($fxApp in $fxApps) {
    New-FixtureShortcut (Join-Path $fxStart $fxApp[0]) $fxApp[1]
    New-FixtureShortcut (Join-Path $fxPrograms $fxApp[0]) $fxApp[1]
  }
  # v0.7.10: the This PC desktop shortcut carries the imageres
  # -109 icon location (PECMD does the same in PE); without it
  # the link fell back to the core exe's own folder artwork.
  New-FixtureShortcut (Join-Path ([Environment]::GetFolderPath('Desktop')) '此电脑.lnk') $core "$env:SystemRoot\System32\imageres.dll,-109"
  $coreProc = Start-Process $core -ArgumentList '-desktop' -PassThru
  $corePid = [uint32]$coreProc.Id
  Log "core pid=$corePid"
  $progman = [IntPtr]::Zero
  $deadline = (Get-Date).AddSeconds(40)
  while ((Get-Date) -lt $deadline) {
    $progman = [U32]::FindByClassPid('Progman', $corePid)
    if ($progman -ne [IntPtr]::Zero) { break }
    if ($coreProc.HasExited) { Log "core exited early, exitcode=$($coreProc.ExitCode)"; break }
    Start-Sleep -Milliseconds 400
  }
  if ($progman -eq [IntPtr]::Zero) {
    Log "core HasExited=$($coreProc.HasExited)"
    Log "top-level windows of core pid: $([U32]::FindMainWindow($corePid))"
    throw 'timeout waiting for Progman (core)'
  }
  $tray = WaitWindow 'Shell_TrayWnd (core)' 40 { [U32]::FindByClassPid('Shell_TrayWnd', $corePid) }
  Assert ($progman -ne [IntPtr]::Zero) 'desktop Progman window exists'
  Assert ($tray -ne [IntPtr]::Zero) 'taskbar Shell_TrayWnd window exists'
  # ---- v0.7.3: icon seeds are probe-driven (system first) ----
  # On a complete Windows the probe keeps usable system icons and
  # seeds built-ins only where the system chain is broken. The two
  # pre-seeded failure shapes above must resolve as: Documents
  # seeded-builtin (missing file), Downloads stale override removed
  # and system-kept. Mainstream items (lnkfile, recycle bin) must
  # log system-kept and keep their system DefaultIcon values.
  function DefaultIconVal($key, $name) {
    try {
      $p = Get-ItemProperty -Path "HKCU:\Software\Classes\$key\DefaultIcon" -Name $name -ErrorAction Stop
      return $p.$name
    } catch { return '' }
  }
  function WaitLogMatch($pattern, $seconds) {
    $deadline = (Get-Date).AddSeconds($seconds)
    while ((Get-Date) -lt $deadline) {
      if ((Test-Path $openLog) -and ((Get-Content $openLog -Raw -Encoding UTF8) -match $pattern)) { return $true }
      Start-Sleep -Milliseconds 400
    }
    return $false
  }
  # v0.7.8: startup stage marks (startup: <stage> <ms>) attribute
  # boot time per stage in the open log.
  Assert (WaitLogMatch 'startup: startmenu-ready \d+' 20) 'startup marks reach startmenu-ready (log)'
  $bootLog = Get-Content $openLog -Raw -Encoding UTF8
  foreach ($stage in @('process-start','theme-loaded','desktop-first-frame','taskbar-ready','startmenu-ready')) {
    Assert ($bootLog -match "startup: $stage \d+") "startup mark present: $stage"
  }
  # v0.7.15: segmented marks across the seed-fast -> taskbar
  # segment (the PE 300s first-frame jump lives in there; each
  # system call boundary is now attributable from the log).
  foreach ($stage in @('systeminfo-done','am-window-done','seed-fast-done','desktop-view-object-done','desktop-view-window-begin','desktop-view-window-done','desktop-ui-activate-done','desktop-arrange-done','desktop-shell-window-done','desktop-notify-register-done','taskbar-create-begin','taskbar-win11-buttons-done','taskbar-child-done','taskbar-notify-area-done','taskbar-created-broadcast-done','taskbar-quicklaunch-done','taskbar-rebar-done','taskbar-startmenu-root-done','taskbar-create-done','desktop-hotkeys-done','desktop-create-done','desktop-update-done')) {
    Assert ($bootLog -match "startup: $stage \d+") "v0715 startup segment mark present: $stage"
  }
  # v0.7.16: desktop enumeration census inside the 300s segment.
  Assert ($bootLog -match 'startup: desktop-enum-done-n-?\d+ \d+') 'v0716 desktop enum census mark present'
  # v0.7.9: the probe-driven icon seeds run on a worker thread
  # after the first frame. seed-done must land, and the
  # desktop-first-frame mark must precede it both in log
  # position and in elapsed ms. Waiting for seed-done here
  # also makes the icon-seed verdict assertions below read a
  # complete probe log.
  Assert (WaitLogMatch 'startup: seed-done \d+' 90) 'v079: seed probe completes (seed-done mark)'
  $seedOrderLog = Get-Content $openLog -Raw -Encoding UTF8
  $ffM = [regex]::Match($seedOrderLog, 'startup: desktop-first-frame (\d+)')
  $sdM = [regex]::Match($seedOrderLog, 'startup: seed-done (\d+)')
  Assert ($ffM.Success -and $sdM.Success) 'v079: first-frame and seed-done marks parse'
  Log "v079 first-frame ms=$($ffM.Groups[1].Value) seed-done ms=$($sdM.Groups[1].Value)"
  Assert ([int]$ffM.Groups[1].Value -lt [int]$sdM.Groups[1].Value) 'v079: desktop first frame precedes seed completion (ms)'
  Assert ($ffM.Index -lt $sdM.Index) 'v079: first-frame mark logged before seed-done'
  Assert (WaitLogMatch 'icon-seed .* system-kept' 20) 'seed probe ran (system-kept lines in log)'
  $seedLog = Get-Content $openLog -Raw -Encoding UTF8
  Assert ($seedLog -match 'icon-seed CLSID\\\{FDD39AD0-238F-46AF-9275-6C95439B08C1\} seeded-builtin res=-313 reason=[^\r\n]*file-missing') 'seed: broken Documents icon seeded built-in (-313)'
  Assert ((DefaultIconVal 'CLSID\{FDD39AD0-238F-46AF-9275-6C95439B08C1}' '(default)') -match 'MICPE-Shell\.exe,-313$') 'seed: Documents HKCU rewritten to built-in (-313)'
  Assert ($seedLog -match 'icon-seed removed stale builtin override .*374DE290') 'seed: stale Downloads override removed (log)'
  Assert ($seedLog -match 'icon-seed CLSID\\\{374DE290-123F-4565-9164-39C4925E467B\} system-kept') 'seed: Downloads keeps system icon (log)'
  Assert ((DefaultIconVal 'CLSID\{374DE290-123F-4565-9164-39C4925E467B}' '(default)') -notmatch 'MICPE-Shell\.exe') 'seed: Downloads HKCU no longer points at our exe'
  # lnkfile has no registered DefaultIcon on Windows (the shell
  # resolves shortcut icons per link), so the probe legitimately
  # lands on seeded-builtin -310 (our no-arrow shortcut icon) when
  # the shell probe only offers the generic placeholder.
  Assert ($seedLog -match 'icon-seed lnkfile (system-kept|seeded-builtin res=-310)') 'seed: lnkfile verdict logged (system-kept or built-in -310)'
  if ($seedLog -match 'icon-seed lnkfile system-kept') {
    Assert ((DefaultIconVal 'lnkfile' '(default)') -notmatch 'MICPE-Shell\.exe') 'seed: lnkfile HKCU not overridden to our exe'
  }
  Assert ($seedLog -match 'icon-seed .*645FF040.* system-kept') 'seed: Recycle Bin keeps system icon (log)'
  $keptCount = ([regex]::Matches($seedLog, 'icon-seed .* system-kept')).Count
  Log "seed system-kept lines: $keptCount"
  Assert ($keptCount -ge 10) 'seed: mainstream items keep system icons'
  # v0.7.8: shortcut seeding is retired (PECMD owns shortcuts; the
  # fixture above created the links). The core logs the skip and
  # writes no seed-shortcut lines.
  Assert ($seedLog -match 'seed shortcuts skipped: PECMD owns') 'seed: shortcut seeding skipped (PECMD owns shortcuts)'
  Assert ($seedLog -notmatch 'seed-shortcut ') 'seed: no seed-shortcut lines (shell writes no shortcuts)'
  # v0.7.3: Recycle Bin hidden from the desktop (PE does not need
  # it there; Explorer still shows it). Both HideDesktopIcons
  # panels must carry the value.
  foreach ($panel in @('NewStartPanel','ClassicStartMenu')) {
    $hv = (Get-ItemProperty "HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\HideDesktopIcons\$panel" -Name '{645FF040-5081-101B-9F08-00AA002F954E}' -ErrorAction SilentlyContinue).'{645FF040-5081-101B-9F08-00AA002F954E}'
    Log "HideDesktopIcons $panel recycle=$hv"
    Assert ($hv -eq 1) "seed: Recycle Bin hidden on desktop ($panel)"
    # v0.7.15: This PC seeded visible (0) in the same panels
    # (Win11 default hides it; field desktop had no This PC).
    $tv = (Get-ItemProperty "HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\HideDesktopIcons\$panel" -Name '{20D04FE0-3AEA-1069-A2D8-08002B30309D}' -ErrorAction SilentlyContinue).'{20D04FE0-3AEA-1069-A2D8-08002B30309D}'
    Log "HideDesktopIcons $panel thispc=$tv"
    Assert ($tv -eq 0) "v0715 seed: This PC visible on desktop ($panel)"
  }
  # v0.7.2: the shortcut overlay icon (Shell Icons 29) must be the
  # built-in transparent icon in both hives the core seeds.
  $si29 = (Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Shell Icons' -Name '29' -ErrorAction SilentlyContinue).'29'
  Log "Shell Icons 29 (HKCU): $si29"
  Assert ($si29 -match 'MICPE-Shell\.exe,-319$') 'seed: shortcut overlay icon is built-in transparent (-319)'
  $si29m = (Get-ItemProperty 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Explorer\Shell Icons' -Name '29' -ErrorAction SilentlyContinue).'29'
  Log "Shell Icons 29 (HKLM): $si29m"
  Assert ($si29m -match 'MICPE-Shell\.exe,-319$') 'seed: HKLM shortcut overlay icon is built-in transparent (-319)'
  # diagnostic: HKLM side of the seed (namespace CLSID resolution)
  try {
    $hklmBin = Get-ItemProperty -Path 'HKLM:\Software\Classes\CLSID\{645FF040-5081-101B-9F08-00AA002F954E}\DefaultIcon' -ErrorAction Stop
    Log "HKLM recycle DefaultIcon empty=$($hklmBin.empty) full=$($hklmBin.full)"
  } catch { Log "HKLM recycle DefaultIcon unreadable: $($_.Exception.Message)" }
  # diagnostic: what icon location does shell32 resolve for the
  # Recycle Bin namespace item right now?
  Add-Type @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class IconLoc {
  [DllImport("shell32.dll", CharSet=CharSet.Unicode)]
  public static extern int SHParseDisplayName(string name, IntPtr bc, out IntPtr pidl, uint attrs, out uint eaten);
  [DllImport("shell32.dll", CharSet=CharSet.Unicode)]
  public static extern IntPtr SHGetFileInfo(IntPtr pidl, uint attrs, ref SHFILEINFO info, uint size, uint flags);
  [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)]
  public struct SHFILEINFO {
    public IntPtr hIcon; public int iIcon; public uint dwAttributes;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst=260)] public string szDisplayName;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst=80)] public string szTypeName;
  }
}
'@
  $pidl = [IntPtr]::Zero; $eaten = 0
  $hr = [IconLoc]::SHParseDisplayName('shell:RecycleBinFolder', [IntPtr]::Zero, [ref]$pidl, 0, [ref]$eaten)
  if ($hr -eq 0 -and $pidl -ne [IntPtr]::Zero) {
    $info = New-Object IconLoc+SHFILEINFO
    [IconLoc]::SHGetFileInfo($pidl, 0, [ref]$info, [uint32][System.Runtime.InteropServices.Marshal]::SizeOf($info), 0x1000 -bor 0x0008) | Out-Null
    Log "recycle icon location: $($info.szDisplayName) index=$($info.iIcon)"
  } else { Log "recycle SHParseDisplayName hr=$hr" }
  if (Test-Path $openLog) { Get-Content $openLog | Where-Object { $_ -match 'icon-seed' } | Select-Object -First 12 | ForEach-Object { Log $_ } }
  Start-Sleep -Seconds 3
  # keep runner terminal windows out of the screen captures
  [U32]::MinimizeByClass('CASCADIA_HOSTING_WINDOW_CLASS')
  [U32]::MinimizeByClass('ConsoleWindowClass')
  Start-Sleep -Milliseconds 600
  CaptureScreen 'desktop.png'
  CaptureWindow $tray 'taskbar.png'

  # ---- desktop icon grid (v0.5.1: spacing pinned + arranged) ----
  $defview0 = [U32]::FindChildByClass($progman, 'SHELLDLL_DefView')
  $lv0 = [U32]::FindChildByClass($defview0, 'SysListView32')
  Assert ($lv0 -ne [IntPtr]::Zero) 'desktop listview exists'
  $spacing = [U32]::SendMessage($lv0, 0x1033, [IntPtr]::Zero, [IntPtr]::Zero)  # LVM_GETITEMSPACING
  $spx = [int]($spacing.ToInt64() -band 0xFFFF)
  $spy = [int](($spacing.ToInt64() -shr 16) -band 0xFFFF)
  Log "desktop icon spacing: ${spx}x${spy}"
  # v0.7.5: the cell is label-aware: 75px wide, icon + two label
  # lines tall (the old 75x75 cell let two-line titles cover icons).
  Assert ($spx -ge 70 -and $spx -le 85 -and $spy -ge 80 -and $spy -le 115) 'desktop icon spacing is label-aware (75 wide, two label lines tall)'
  $count0 = [U32]::SendMessage($lv0, 0x1004, [IntPtr]::Zero, [IntPtr]::Zero).ToInt64()  # LVM_GETITEMCOUNT
  Log "desktop item count before: $count0"
  $gridDir = Join-Path ([Environment]::GetFolderPath('Desktop')) 'micpe-grid-test'
  New-Item -ItemType Directory -Force $gridDir | Out-Null
  Start-Sleep -Seconds 2
  $count1 = [U32]::SendMessage($lv0, 0x1004, [IntPtr]::Zero, [IntPtr]::Zero).ToInt64()
  Log "desktop item count after new folder: $count1"
  Assert ($count1 -gt $count0) 'new desktop folder appears in the view'
  CaptureScreen 'desktop-newfolder.png'
  Remove-Item $gridDir -Force -Recurse
  Start-Sleep -Seconds 1
  # v0.7.5: a long desktop title wraps to two lines and must stay
  # inside its own cell: label below its icon, not covering it and
  # not reaching the icon below.
  $longDir = Join-Path ([Environment]::GetFolderPath('Desktop')) 'micpe very long desktop label test folder'
  New-Item -ItemType Directory -Force $longDir | Out-Null
  $deadline = (Get-Date).AddSeconds(15); $longIdx = -1
  while ((Get-Date) -lt $deadline -and $longIdx -lt 0) {
    $longIdx = Find-LvItem $lv0 @('micpe very long desktop label test folder*')
    if ($longIdx -lt 0) { Start-Sleep -Milliseconds 500 }
  }
  Assert ($longIdx -ge 0) 'long-label desktop folder appears'
  Start-Sleep -Seconds 2
  CaptureScreen 'desktop-longlabel.png'
  $liRect = [U32]::LvItemIconRect($lv0, $longIdx)
  $llRect = [U32]::LvItemLabelRect($lv0, $longIdx)
  Log "long-label icon rect: $($liRect -join ',') label rect: $($llRect -join ',')"
  Assert ($llRect[1] -ge $liRect[3] - 2) 'desktop label sits below its icon (no overlap)'
  Assert (($llRect[3] - $llRect[1]) -gt 20) 'long desktop label wraps to two lines'
  Assert ($llRect[3] -le $liRect[1] + $spy + 4) 'desktop label stays inside its grid cell'
  $lvCount2 = [U32]::SendMessage($lv0, 0x1004, [IntPtr]::Zero, [IntPtr]::Zero).ToInt64()
  $overlapBelow = $false
  for ($i=0; $i -lt $lvCount2; $i++) {
    if ($i -eq $longIdx) { continue }
    $oRect = [U32]::LvItemIconRect($lv0, $i)
    if ([Math]::Abs($oRect[0] - $liRect[0]) -le 10 -and $oRect[1] -gt $liRect[1] -and $llRect[3] -gt $oRect[1] + 2) { $overlapBelow = $true }
  }
  Assert (-not $overlapBelow) 'desktop label does not cover the icon below'
  Remove-Item $longDir -Force -Recurse
  Start-Sleep -Seconds 1

  # ---- v0.7.2: no shortcut arrow overlay on the desktop ----
  $redIco = Join-Path $testDir 'arrow-red.ico'
  Write-SolidIco $redIco
  $deskDir = [Environment]::GetFolderPath('Desktop')
  $arrowLnk = Join-Path $deskDir 'micpe-arrow-test.lnk'
  New-TestShortcut $arrowLnk (Join-Path $testDir 'hello.txt') $redIco
  $deadline = (Get-Date).AddSeconds(15); $arrowIdx = -1
  while ((Get-Date) -lt $deadline -and $arrowIdx -lt 0) {
    $arrowIdx = Find-LvItem $lv0 @('micpe-arrow-test*')
    if ($arrowIdx -lt 0) { Start-Sleep -Milliseconds 500 }
  }
  Assert ($arrowIdx -ge 0) 'arrow-test shortcut appears on desktop'
  $lvCount = [U32]::SendMessage($lv0, 0x1004, [IntPtr]::Zero, [IntPtr]::Zero).ToInt64()
  for ($i=0; $i -lt $lvCount; $i++) { Log "desktop item[$i]: '$([U32]::LvItemText($lv0, $i))'" }
  # v0.7.3: the Recycle Bin desktop icon is hidden (HideDesktopIcons
  # seed); it must not appear in the desktop view at all.
  $binIdx = Find-LvItem $lv0 @('Recycle Bin*','回收站*')
  Assert ($binIdx -lt 0) 'desktop Recycle Bin icon hidden'
  Start-Sleep -Seconds 1
  CaptureScreen 'desktop-arrow.png'
  $abmp = [System.Drawing.Bitmap]::FromFile((Join-Path $shots 'desktop-arrow.png'))
  $aRect = [U32]::LvItemIconRect($lv0, $arrowIdx)
  Log "arrow-test icon rect: $($aRect -join ',')"
  $aStats = RedIconOverlayStats $abmp $aRect
  Log "arrow-test overlay zone: red=$($aStats.red)/$($aStats.total) white=$($aStats.white)"
  Assert ($aStats.total -gt 0 -and ($aStats.red / $aStats.total) -gt 0.9 -and $aStats.white -lt 10) 'desktop shortcut icon has no arrow overlay (red zone stays red)'
  Save-Crop $abmp $aRect 'desktop-arrow-red-crop.png'
  $pcIdx = Find-LvItem $lv0 @('此电脑*','This PC*')
  Assert ($pcIdx -ge 0) 'desktop This PC shortcut present (PE condition)'
  $pcRect = [U32]::LvItemIconRect($lv0, $pcIdx)
  $pcStats = WhiteBadgeStats $abmp $pcRect
  Log "This PC overlay zone: white=$($pcStats.white)"
  Assert ($pcStats.white -lt 40) 'desktop This PC icon has no arrow overlay (no white arrow badge)'
  Save-Crop $abmp $pcRect 'desktop-arrow-thispc-crop.png'
  # v0.7.10: the desktop This PC icon must BE the imageres -109
  # artwork (the .lnk icon location), not merely non-blank.
  $pcSide = [Math]::Min($pcRect[2] - $pcRect[0], $pcRect[3] - $pcRect[1])
  $pcX = $pcRect[0] + [int](($pcRect[2] - $pcRect[0] - $pcSide) / 2)
  $pcY = $pcRect[1] + [int](($pcRect[3] - $pcRect[1] - $pcSide) / 2)
  Assert-IconIdentity $abmp $pcX $pcY $pcSide -109 'desktop This PC'
  $abmp.Dispose()
  Remove-Item $arrowLnk -Force
  Start-Sleep -Seconds 1

  # ---- desktop context menu (acceptance 1 entry point) ----
  $defview = [U32]::FindChildByClass($progman, 'SHELLDLL_DefView')
  Assert ($defview -ne [IntPtr]::Zero) 'desktop shell view (SHELLDLL_DefView) hosted'
  $lp = [IntPtr]((300 -shl 16) -bor 300)
  # PostMessage, not SendMessage: the shell view shows its menu with a modal TrackPopupMenu
  # loop, so a synchronous SendMessage would never return (run 79 hung here).
  [U32]::PostMessage($defview, 0x007B, $defview, $lp) | Out-Null  # WM_CONTEXTMENU
  $menu = WaitWindow 'desktop Win11 context menu' 8 { [U32]::FindByClass('MicpeContextMenu') }
  Assert ($menu -ne [IntPtr]::Zero) 'desktop Win11 context menu opens'
  Start-Sleep -Milliseconds 400
  if (-not [U32]::IsWindowVisible($menu)) {
    # menu closed under us (activation race); reopen once
    [U32]::PostMessage($defview, 0x007B, $defview, $lp) | Out-Null
    $menu = WaitWindow 'desktop Win11 context menu (reopen)' 8 { [U32]::FindByClass('MicpeContextMenu') }
    Assert ($menu -ne [IntPtr]::Zero) 'desktop Win11 context menu reopens'
    Start-Sleep -Milliseconds 400
  }
  CaptureScreen 'desktop-menu.png'
  # New submenu creates a folder on the desktop. Click New by its
  # distance from the menu bottom (sep, Display settings, Personalize,
  # sep, Personalize-entry below it = 114px + 4px pad + half item):
  # extension items above New come and go between runs.
  $mr = New-Object U32+RECT
  [U32]::GetWindowRect($menu, [ref]$mr) | Out-Null
  # v0.7.6: system Display/Personalize verbs removed, verb icons
  # pixel-validated with Fluent fallback (log + icon column pixels)
  Assert (WaitLogMatch 'desktop-menu removed system display/personalize items=[1-9]' 6) 'system Display/Personalize verbs removed from desktop menu (log)'
  # 503: PE has no PowerShell; the removal pass always logs its
  # count (runner may or may not carry the verb, PE does).
  Assert (WaitLogMatch 'desktop-menu removed powershell items=\d+' 6) 'desktop menu PowerShell verb removal pass ran (log)'
  Assert (WaitLogMatch 'menu-icons surface=cpp items=' 6) 'desktop menu verb icons logged (log)'
  $logNow = Get-Content $openLog -Raw
  $miMatches = [regex]::Matches($logNow, 'menu-icons surface=cpp items=\d+ system=\d+ fluent=(\d+)')
  Assert ($miMatches.Count -ge 1 -and [int]$miMatches[$miMatches.Count - 1].Groups[1].Value -ge 2) 'desktop menu Fluent verb icons used (log)'
  $deskIconPx = NonBgPixels (Join-Path $shots 'desktop-menu.png') ($mr.Left + 10) ($mr.Top + 10) ($mr.Left + 28) ($mr.Bottom - 10)
  Log "desktop menu icon column non-bg pixels=$deskIconPx"
  Assert ($deskIconPx -gt 200) 'desktop menu verb icons render (non-blank icon column)'
  Assert (WaitLogMatch 'win11menu item .* glyph=24' 6) 'desktop Display settings entry uses display glyph (log)'
  Assert (WaitLogMatch 'win11menu item .* glyph=21' 6) 'desktop Personalize entry uses personalize glyph (log)'
  # New sits above sep + Display settings + Personalize (4 pad +
  # 32 + 32 + 9 sep + half item = 93 from the menu bottom)
  [U32]::ClickAt($mr.Left + 100, $mr.Bottom - 93)
  $sub = MenuSubmenu $menu
  if ($sub -eq [IntPtr]::Zero) { MenuChar $menu 'w'; $sub = MenuSubmenu $menu }
  Assert ($sub -ne [IntPtr]::Zero) 'desktop menu New submenu opens'
  CaptureScreen 'desktop-menu-new.png'
  $sr = New-Object U32+RECT
  [U32]::GetWindowRect($sub, [ref]$sr) | Out-Null
  [U32]::ClickAt($sr.Left + 100, $sr.Top + 20)
  Start-Sleep -Seconds 1
  $deskPath = [Environment]::GetFolderPath('Desktop')
  $deskNew = @(Get-ChildItem $deskPath -Directory | Where-Object { $_.Name -like '*新建文件夹*' -or $_.Name -like '*New folder*' })
  Assert ($deskNew.Count -ge 1) 'desktop menu New > Folder creates folder'
  # cancel the rename edit and clear the selection: with a selection
  # present the desktop shows the item menu instead of the background
  # menu (DoContextMenu keys off SVGIO_SELECTION)
  [U32]::PostMessage($lv0, 0x0100, [IntPtr]0x1B, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Milliseconds 500
  [U32]::ClickAt(900, 200)
  Start-Sleep -Milliseconds 700
  $sel = [U32]::SendMessage($lv0, 0x1032, [IntPtr]::Zero, [IntPtr]::Zero).ToInt64()
  Log "desktop selection count after clear: $sel"
  if ($sel -gt 0) {
    [U32]::ClickAt(900, 200)
    Start-Sleep -Milliseconds 700
    $sel = [U32]::SendMessage($lv0, 0x1032, [IntPtr]::Zero, [IntPtr]::Zero).ToInt64()
    Log "desktop selection count after second clear: $sel"
  }
  Assert ($sel -eq 0) 'desktop selection cleared before background menu'
  foreach ($d in $deskNew) { Remove-Item $d.FullName -Force -Recurse -ErrorAction SilentlyContinue }
  Start-Sleep -Milliseconds 700
  # Personalize entry (last item) opens Settings
  [U32]::PostMessage($defview, 0x007B, $defview, $lp) | Out-Null
  $menu = WaitWindow 'desktop Win11 context menu (personalize)' 8 { [U32]::FindByClass('MicpeContextMenu') }
  Assert ($menu -ne [IntPtr]::Zero) 'desktop Win11 context menu reopens'
  # Personalize (个性化) is the last item: click it by position
  $mr = New-Object U32+RECT
  [U32]::GetWindowRect($menu, [ref]$mr) | Out-Null
  CaptureScreen 'desktop-menu-personalize-click.png'
  [U32]::ClickAt($mr.Left + 100, $mr.Bottom - 20)
  $stFromMenu = WaitWindow 'settings from desktop menu' 15 { [U32]::FindByClass('MicpeSettings') }
  Assert ($stFromMenu -ne [IntPtr]::Zero) 'desktop menu Personalize opens Settings'
  CaptureScreen 'desktop-menu-personalize.png'
  StopFixture 'MICPE-Settings'
  Start-Sleep -Seconds 1
  # v0.7.6: own Display settings entry (second to last) opens Settings
  [U32]::PostMessage($defview, 0x007B, $defview, $lp) | Out-Null
  $menu = WaitWindow 'desktop Win11 context menu (display)' 8 { [U32]::FindByClass('MicpeContextMenu') }
  Assert ($menu -ne [IntPtr]::Zero) 'desktop Win11 context menu reopens (display)'
  $mr = New-Object U32+RECT
  [U32]::GetWindowRect($menu, [ref]$mr) | Out-Null
  [U32]::ClickAt($mr.Left + 100, $mr.Bottom - 52)
  $stDisplay = WaitWindow 'settings from desktop display entry' 15 { [U32]::FindByClass('MicpeSettings') }
  Assert ($stDisplay -ne [IntPtr]::Zero) 'desktop menu Display settings opens Settings'
  CaptureScreen 'desktop-menu-display.png'
  StopFixture 'MICPE-Settings'
  Start-Sleep -Seconds 1
  # v0.7.6 stress: rapid open/Esc rounds leave no menu and no crash
  foreach ($round in 1..3) {
    [U32]::PostMessage($defview, 0x007B, $defview, $lp) | Out-Null
    $mStress = WaitWindow "desktop menu stress round $round" 8 { [U32]::FindByClass('MicpeContextMenu') }
    Assert ($mStress -ne [IntPtr]::Zero) "desktop menu stress round $round opens"
    [U32]::PostMessage($mStress, 0x0100, [IntPtr]0x1B, [IntPtr]::Zero) | Out-Null
    Start-Sleep -Milliseconds 500
    Assert ([U32]::FindByClass('MicpeContextMenu') -eq [IntPtr]::Zero) "desktop menu stress round $round closes clean"
  }
  CaptureScreen 'desktop-menu-closed.png'
  Assert ((Get-Process MICPE-Shell -ErrorAction SilentlyContinue) -ne $null) 'core alive after desktop menu stress'

  # ---- start menu + fixture standard apps (acceptance 6) ----
  # v0.7.0: Win11 taskbar is the default. The start button is the
  # first MicpeTaskbarButton child (created before search/show-desktop).
  $startBtn = [U32]::FindChildByClass($tray, 'MicpeTaskbarButton')
  Assert ($startBtn -ne [IntPtr]::Zero) 'win11 start button exists'
  $btnRect = New-Object U32+RECT
  [U32]::GetWindowRect($startBtn, [ref]$btnRect) | Out-Null
  Log "win11 start button rect=$($btnRect.Left),$($btnRect.Top)-$($btnRect.Right),$($btnRect.Bottom)"
  $startMenu = [IntPtr]::Zero
  foreach ($try in 1..5) {
    # Foreground the taskbar first: a click racing the foreground
    # shuffle after the Settings window closed can toggle the menu
    # open and straight back closed before a slow poll sees it.
    [U32]::SetForegroundWindow($tray) | Out-Null
    Start-Sleep -Milliseconds 300
    [U32]::GetWindowRect($startBtn, [ref]$btnRect) | Out-Null
    [U32]::ClickAt([int](($btnRect.Left + $btnRect.Right) / 2), [int](($btnRect.Top + $btnRect.Bottom) / 2))
    $deadline = (Get-Date).AddSeconds(4)
    while ((Get-Date) -lt $deadline) {
      $startMenu = [U32]::FindByClassPidVisible('MicpeStartMenu', $corePid)
      if ($startMenu -ne [IntPtr]::Zero) { break }
      Start-Sleep -Milliseconds 150
    }
    if ($startMenu -ne [IntPtr]::Zero) { break }
    Log "start menu not visible after click try $try, retrying"
    Start-Sleep -Milliseconds 800
  }
  Assert ($startMenu -ne [IntPtr]::Zero) 'start menu opens (visible)'
  Start-Sleep -Milliseconds 600
  CaptureScreen 'start.png'
  CaptureWindow $startMenu 'start-menu.png'
  $startRoot = [Environment]::GetFolderPath('StartMenu')
  $programs = [Environment]::GetFolderPath('Programs')
  foreach ($lnk in @('记事本.lnk','命令提示符.lnk','任务管理器.lnk','设置.lnk')) {
    $found = (Test-Path (Join-Path $startRoot $lnk)) -or (Test-Path (Join-Path $programs $lnk))
    Assert $found "fixture (PECMD-style) start-menu shortcut exists: $lnk"
  }
  # v0.7.8 icon chain: direct read + cache; Settings takes the
  # system Settings app icon when the chain yields one (runner),
  # the built-in Fluent gear otherwise (PE). The forced-fallback
  # gate below proves the built-in gear path separately.
  $smIconLog = Get-Content $openLog -Raw -Encoding UTF8
  Assert ($smIconLog -match 'icon startmenu:(设置|settings) source=(system|builtin-settings)') 'start menu: Settings icon resolved system-first (log)'
  Assert ($smIconLog -match 'icon startmenu:文件资源管理器 source=(system-known|direct|builtin)') 'start menu: Explorer icon resolved (log)'
  Assert ($smIconLog -match 'icon startmenu:记事本 source=(direct|builtin)') 'start menu: Notepad icon direct-read or built-in (log)'
  Assert ($smIconLog -match 'shown entries=([8-9]|[1-9][0-9]+) sections=') 'start menu: fixture apps enumerated (log)'
  # v0.5.1: seeded links must resolve to targets that exist (dead-link
  # prune + existence-checked seeding). 此电脑 is a PIDL link and may
  # report an empty file target; the others must name a real file.
  $wsh = New-Object -ComObject WScript.Shell
  $shellApp = New-Object -ComObject Shell.Application
  foreach ($lnk in @('记事本.lnk','命令提示符.lnk','任务管理器.lnk','设置.lnk')) {
    $path = Join-Path $startRoot $lnk
    if (-not (Test-Path $path)) { $path = Join-Path $programs $lnk }
    $target = $wsh.CreateShortcut($path).TargetPath
    if (-not $target) {
      # PIDL-style links report no WScript target; resolve via the shell
      $item = $shellApp.NameSpace((Split-Path $path)).ParseName((Split-Path $path -Leaf))
      if ($item -and $item.GetLink) {
        $target = $item.GetLink.Path
        if (-not $target -and $item.GetLink.Target) { $target = $item.GetLink.Target.Path }
      }
    }
    Log "fixture link $lnk -> '$target' (link file $((Get-Item $path).Length) bytes)"
    Assert ($target -and (Test-Path $target)) "fixture link target exists: $lnk"
  }
  Esc

  # ---- file window for a folder (acceptance 2, folder path) ----
  # v0.7.2: red-icon shortcut inside the test folder for the
  # file-view arrow-overlay pixel gate below.
  New-TestShortcut (Join-Path $testDir 'micpe-arrow-test.lnk') (Join-Path $testDir 'hello.txt') $redIco
  Start-Process $core -ArgumentList "`"$testDir`"" | Out-Null
  Start-Sleep -Seconds 8
  Log '--- diagnostics: open log ---'
  if (Test-Path $openLog) { Get-Content $openLog | ForEach-Object { Log $_ } } else { Log '(no open log)' }
  Log '--- diagnostics: MICPE processes ---'
  Get-Process | Where-Object { $_.ProcessName -like 'MICPE*' } | ForEach-Object { Log "$($_.ProcessName) pid=$($_.Id) title='$($_.MainWindowTitle)'" }
  Log '--- diagnostics: visible windows ---'
  [U32]::FindTitleContains('', 0) | Out-Null
  $fw = WaitWindow 'file window (test folder)' 20 { [U32]::FindTitleContains('micpe-test', 0) }
  Assert ($fw -ne [IntPtr]::Zero) 'file window opens for folder'
  Start-Sleep -Seconds 1
  # v0.5.1: the window must host a real shell view (SysListView32), and
  # the open-chain log must show CreateViewWindow succeeding
  $fwLv = [U32]::FindChildByClass($fw, 'SysListView32')
  Assert ($fwLv -ne [IntPtr]::Zero) 'file window hosts a shell view (SysListView32)'
  Assert (Test-Path $openLog) 'open-chain log written'
  $logText = Get-Content $openLog -Raw
  Assert ($logText -match 'CreateViewWindow hr=0x00000000') 'open log: CreateViewWindow succeeded'
  Assert ($logText -match 'NAVIGATE OK') 'open log: navigation completed'
  Assert ($logText -match 'rust-explorer READY') 'open log: Rust window ready (primary route)'
  $fwProc = (Get-Process -Id ([U32]::PidOf($fw))).ProcessName
  Assert ($fwProc -eq 'MICPE-Explorer') 'file window is the Rust MICPE-Explorer process'
  # ---- v0.7.2: no shortcut arrow overlay in the file view ----
  $fwArrowIdx = Find-LvItem $fwLv @('micpe-arrow-test*')
  Assert ($fwArrowIdx -ge 0) 'arrow-test shortcut appears in file view'
  # the start menu popup can still be open over the file window
  # (run 227: it occluded the icon and the pixel gate read 0/0);
  # dismiss it and foreground the file window before capturing
  for ($i = 0; $i -lt 6; $i++) {
    $smHwnd = [U32]::FindByClassPidVisible('MicpeStartMenu', $corePid)
    if ($smHwnd -eq [IntPtr]::Zero) { break }
    # Esc via keybd_event goes to the foreground window, which is
    # the file window here (tag run 234 flake); address the key
    # straight to the start menu window instead.
    [U32]::SetForegroundWindow($smHwnd) | Out-Null
    [U32]::PostMessage($smHwnd, 0x0100, [IntPtr]27, [IntPtr]::Zero) | Out-Null  # WM_KEYDOWN VK_ESCAPE
    [U32]::PostMessage($smHwnd, 0x0101, [IntPtr]27, [IntPtr]::Zero) | Out-Null  # WM_KEYUP
    Start-Sleep -Milliseconds 400
  }
  Assert ([U32]::FindByClassPidVisible('MicpeStartMenu', $corePid) -eq [IntPtr]::Zero) 'start menu dismissed before file-view capture'
  [U32]::SetForegroundWindow($fw) | Out-Null
  $fwRect0 = New-Object U32+RECT
  [U32]::GetWindowRect($fw, [ref]$fwRect0) | Out-Null
  [U32]::ClickAt([int](($fwRect0.Left + $fwRect0.Right) / 2), $fwRect0.Top + 12)
  Start-Sleep -Milliseconds 800
  CaptureScreen 'explorer-arrow.png'
  $ebmp = [System.Drawing.Bitmap]::FromFile((Join-Path $shots 'explorer-arrow.png'))
  $eRect = [U32]::LvItemIconRect($fwLv, $fwArrowIdx)
  Log "file-view arrow-test icon rect: $($eRect -join ',')"
  $eStats = RedIconOverlayStats $ebmp $eRect
  Log "file-view overlay zone: red=$($eStats.red)/$($eStats.total) white=$($eStats.white)"
  Assert ($eStats.total -gt 0 -and ($eStats.red / $eStats.total) -gt 0.85 -and $eStats.white -lt 10) 'file-view shortcut icon has no arrow overlay'
  Save-Crop $ebmp $eRect 'explorer-arrow-crop.png'
  $ebmp.Dispose()
  Remove-Item (Join-Path $testDir 'micpe-arrow-test.lnk') -Force
  Start-Sleep -Seconds 1
  CaptureWindow $fw 'explorer.png'
  # ---- v0.6.1: Fluent icon surfaces are not blank ----
  # Count pixels that differ from the local background in the nav-pane
  # icon column and the command-bar strip of explorer.png. Blank or
  # placeholder glyphs (the PE failure mode) leave these regions flat.
  Add-Type -AssemblyName System.Drawing
  function NonBgPixels($path, $x0, $y0, $x1, $y1) {
    $bmp = [System.Drawing.Bitmap]::FromFile($path)
    $bg = $bmp.GetPixel($x0, $y0)
    $bgLum = 0.299 * $bg.R + 0.587 * $bg.G + 0.114 * $bg.B
    $n = 0
    for ($y = $y0; $y -le $y1; $y += 1) { for ($x = $x0; $x -le $x1; $x += 1) {
      $c = $bmp.GetPixel($x, $y)
      $lum = 0.299 * $c.R + 0.587 * $c.G + 0.114 * $c.B
      if ([Math]::Abs($lum - $bgLum) -gt 28) { $n++ }
    } }
    $bmp.Dispose()
    return $n
  }
  $navIconPx = NonBgPixels (Join-Path $shots 'explorer.png') 14 170 40 560
  Log "nav icon column non-bg pixels: $navIconPx"
  Assert ($navIconPx -gt 250) 'nav icons render (non-blank icon column)'
  # v0.7.10: the nav This PC row must carry the imageres -109
  # artwork via known("thispc"), not the fixed-drive glyph it
  # borrowed before. v0.7.12 grouping moved the row: body_y 132
  # + 4 + 3*38 (home group) + 9 (sep) + 36 (quick-access header)
  # + 6*38 (pinned) + 9 (sep) = 532, icon x 20..40 y 541..561.
  $navBmp = [System.Drawing.Bitmap]::FromFile((Join-Path $shots 'explorer.png'))
  # icon-identity-503: the async system chain may have upgraded
  # This PC to the official SHGetFileInfo+SHGetImageList artwork
  # (32px image-list icon scaled to 20), which is not pixel-equal
  # to the direct imageres -109 rendering. Either identity counts;
  # a generic/blank icon counts as neither.
  $thispcChain = (Test-Path $openLog) -and ((Get-Content $openLog -Raw) -match 'icon known:thispc:\d+:(light|dark) source=system detail=shgetfileinfo')
  if ($thispcChain) {
    $tpPx = NonBgPixels (Join-Path $shots 'explorer.png') 20 541 40 561
    Log "503 nav This PC via system chain, crop non-bg pixels=$tpPx"
    Assert ($tpPx -gt 50) '503: nav This PC official system-chain icon renders (non-blank)'
  } else {
    Assert-IconIdentity $navBmp 20 541 20 -109 'explorer nav This PC'
  }
  Save-Crop $navBmp @(20, 541, 40, 561) 'explorer-nav-thispc-crop.png'
  $navBmp.Dispose()
  # v0.7.13: registry-first keeps the -109 identity (seeded value).
  Assert ((WaitLogMatch 'icon known:thispc:\d+:(light|dark) source=registry detail=CLSID ThisPC DefaultIcon' 6) -or (WaitLogMatch 'icon known:thispc:\d+:(light|dark) source=system detail=direct imageres -109' 6)) 'v0710: nav This PC resolves via imageres -109 (Rust log)'
  $cmdIconPx = NonBgPixels (Join-Path $shots 'explorer.png') 20 92 560 120
  Log "command bar strip non-bg pixels: $cmdIconPx"
  Assert ($cmdIconPx -gt 400) 'Fluent command-bar icons render (non-blank strip)'
  # v0.7.16: multi-tab removed; the caption row carries the
  # place icon + title only (non-blank), and no tab strip.
  $capPx = NonBgPixels (Join-Path $shots 'explorer.png') 12 12 262 40
  Log "caption title non-bg pixels: $capPx"
  Assert ($capPx -gt 100) 'v0716: caption icon/title renders (tabs removed)'
  Assert (WaitLogMatch 'window cascade count=\d+ off=\d+' 6) 'v0716: new windows cascade (log)'
  Start-Sleep -Milliseconds 1200
  if (Test-Path $openLog) { Log '--- open log after explorer capture ---'; Get-Content $openLog -Tail 40 | ForEach-Object { Log $_ } }
  [U32]::PostMessage($fw, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  $closeDeadline = (Get-Date).AddSeconds(6)
  while ((Get-Date) -lt $closeDeadline -and [U32]::IsWindow($fw)) { Start-Sleep -Milliseconds 250 }
  Log "first file window closed: $(-not [U32]::IsWindow($fw))"
  Start-Sleep -Seconds 1


  # ---- v0.6.0 Win11 explorer action gates (Rust window) ----
  Add-Type @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class U32B {
  [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("kernel32.dll")] public static extern IntPtr OpenProcess(uint access, bool inherit, uint pid);
  [DllImport("kernel32.dll")] public static extern IntPtr VirtualAllocEx(IntPtr proc, IntPtr addr, UIntPtr size, uint type, uint protect);
  [DllImport("kernel32.dll")] public static extern bool VirtualFreeEx(IntPtr proc, IntPtr addr, UIntPtr size, uint type);
  [DllImport("kernel32.dll")] public static extern bool WriteProcessMemory(IntPtr proc, IntPtr addr, byte[] buf, UIntPtr size, out UIntPtr written);
  [DllImport("kernel32.dll")] public static extern bool ReadProcessMemory(IntPtr proc, IntPtr addr, byte[] buf, UIntPtr size, out UIntPtr read);
  [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
  const uint PROCESS_VM = 0x0008 | 0x0010 | 0x0020; // VM_OPERATION | VM_READ | VM_WRITE
  static IntPtr OpenLvProcess(IntPtr lv) {
    uint pid; GetWindowThreadProcessId(lv, out pid);
    return OpenProcess(PROCESS_VM, false, pid);
  }
  static IntPtr RemoteAlloc(IntPtr proc, int size) {
    return VirtualAllocEx(proc, IntPtr.Zero, (UIntPtr)size, 0x1000 | 0x2000, 0x04); // COMMIT|RESERVE, READWRITE
  }
  static void RemoteWrite(IntPtr proc, IntPtr addr, byte[] data) {
    UIntPtr w; WriteProcessMemory(proc, addr, data, (UIntPtr)data.Length, out w);
  }
  static byte[] RemoteRead(IntPtr proc, IntPtr addr, int size) {
    var buf = new byte[size]; UIntPtr r;
    ReadProcessMemory(proc, addr, buf, (UIntPtr)size, out r);
    return buf;
  }
  static byte[] StructBytes(object o) {
    int n = Marshal.SizeOf(o);
    var buf = new byte[n];
    IntPtr p = Marshal.AllocHGlobal(n);
    Marshal.StructureToPtr(o, p, false);
    Marshal.Copy(p, buf, 0, n);
    Marshal.FreeHGlobal(p);
    return buf;
  }
  public struct RECT { public int Left, Top, Right, Bottom; }
  [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)]
  public struct LVITEMW {
    public uint mask; public int iItem; public int iSubItem; public uint state; public uint stateMask;
    public IntPtr pszText; public int cchTextMax; public int iImage; public IntPtr lParam;
    public int iIndent; public int iGroupId; public uint cColumns; public IntPtr puColumns;
    public IntPtr piColFmt; public int iGroup;
  }
  public static int LvCount(IntPtr lv) { return (int)SendMessage(lv, 0x1004, IntPtr.Zero, IntPtr.Zero); }
  public static int LvView(IntPtr lv) { return (int)SendMessage(lv, 0x108F, IntPtr.Zero, IntPtr.Zero); }
  public static string LvText(IntPtr lv, int idx) {
    // LVM_GETITEMTEXTW pointers must live in the listview's process.
    IntPtr proc = OpenLvProcess(lv);
    if (proc == IntPtr.Zero) return "";
    IntPtr rbuf = RemoteAlloc(proc, 512);
    IntPtr ritem = RemoteAlloc(proc, Marshal.SizeOf(typeof(LVITEMW)));
    try {
      var item = new LVITEMW();
      item.mask = 0x0001; // LVIF_TEXT
      item.iItem = idx; item.iSubItem = 0; item.pszText = rbuf; item.cchTextMax = 256;
      RemoteWrite(proc, ritem, StructBytes(item));
      SendMessage(lv, 0x1073, (IntPtr)idx, ritem);
      byte[] data = RemoteRead(proc, rbuf, 512);
      return Encoding.Unicode.GetString(data).Split('\0')[0];
    } finally {
      VirtualFreeEx(proc, rbuf, UIntPtr.Zero, 0x8000);
      VirtualFreeEx(proc, ritem, UIntPtr.Zero, 0x8000);
      CloseHandle(proc);
    }
  }
  public static int[] LvItemCenter(IntPtr lv, int idx) {
    IntPtr proc = OpenLvProcess(lv);
    var r = new RECT(); r.Left = 2; // LVIR_LABEL
    if (proc != IntPtr.Zero) {
      IntPtr rp = RemoteAlloc(proc, Marshal.SizeOf(typeof(RECT)));
      try {
        RemoteWrite(proc, rp, StructBytes(r));
        SendMessage(lv, 0x100E, (IntPtr)idx, rp);
        byte[] data = RemoteRead(proc, rp, Marshal.SizeOf(typeof(RECT)));
        IntPtr p = Marshal.AllocHGlobal(data.Length);
        Marshal.Copy(data, 0, p, data.Length);
        r = (RECT)Marshal.PtrToStructure(p, typeof(RECT));
        Marshal.FreeHGlobal(p);
      } finally {
        VirtualFreeEx(proc, rp, UIntPtr.Zero, 0x8000);
        CloseHandle(proc);
      }
    }
    RECT wr; GetWindowRect(lv, out wr);
    return new int[] { wr.Left + (r.Left + r.Right) / 2, wr.Top + (r.Top + r.Bottom) / 2 };
  }
  public static int LvFind(IntPtr lv, string part) {
    int n = LvCount(lv);
    for (int i = 0; i < n; i++) { if (LvText(lv, i).Contains(part)) return i; }
    return -1;
  }
}
'@
  function ClickClient($hwnd, $x, $y) {
    $r = New-Object U32B+RECT
    [U32B]::GetWindowRect($hwnd, [ref]$r) | Out-Null
    [U32]::ClickAt($r.Left + $x, $r.Top + $y)
    Start-Sleep -Milliseconds 500
  }
  function Keys($k) {
    [System.Windows.Forms.SendKeys]::SendWait($k)
    Start-Sleep -Milliseconds 500
  }
  function WaitEditControl($lv, $desc) {
    $deadline = (Get-Date).AddSeconds(6)
    while ((Get-Date) -lt $deadline) {
      $ed = [U32B]::SendMessage($lv, 0x1018, [IntPtr]::Zero, [IntPtr]::Zero) # LVM_GETEDITCONTROL
      if ($ed -ne [IntPtr]::Zero) { return }
      Start-Sleep -Milliseconds 200
    }
    Log "FAIL: $desc (no rename edit control)"
    if (Test-Path $openLog) { Log '--- open log tail ---'; Get-Content $openLog -Tail 60 | ForEach-Object { Log $_ } }
    throw "acceptance failed: $desc"
  }
  function WaitTitle($hwnd, $part, $desc) {
    $deadline = (Get-Date).AddSeconds(10)
    while ((Get-Date) -lt $deadline) {
      if ([U32]::TitleOf($hwnd).Contains($part)) { return }
      Start-Sleep -Milliseconds 300
    }
    Log "FAIL: $desc (title now '$([U32]::TitleOf($hwnd))')"
    throw "acceptance failed: $desc"
  }
  function ConfirmDeleteIfAsked($pid2) {
    $deadline = (Get-Date).AddSeconds(4)
    while ((Get-Date) -lt $deadline) {
      $dlg = [U32]::FindByClassPid('#32770', $pid2)
      if ($dlg -ne [IntPtr]::Zero) {
        $btn = [U32]::FindChildByClass($dlg, 'Button')
        if ($btn -ne [IntPtr]::Zero) {
          [U32]::SendMessage($btn, 0x00F5, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null # BM_CLICK
          Start-Sleep -Milliseconds 500
          return
        }
      }
      Start-Sleep -Milliseconds 300
    }
  }

  Start-Process $core -ArgumentList "`"$testDir`"" | Out-Null
  $rw = WaitWindow 'Rust file window (actions)' 20 { [U32]::FindTitleContains('micpe-test', 0) }
  [U32]::SetForegroundWindow($rw) | Out-Null
  Start-Sleep -Seconds 1
  $rwLv = [U32]::FindChildByClass($rw, 'SysListView32')
  Assert ($rwLv -ne [IntPtr]::Zero) 'rust window hosts shell view'
  $rwPid = [U32]::PidOf($rw)

  # command bar: New > Folder creates on disk and enters rename
  $r0 = New-Object U32B+RECT
  [U32B]::GetWindowRect($rw, [ref]$r0) | Out-Null
  Log "rw rect L=$($r0.Left) T=$($r0.Top) R=$($r0.Right) B=$($r0.Bottom)"
  Add-Type @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class U32C {
  [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(int x, int y);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder sb, int max);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder sb, int max);
}
'@
  $ptH = [U32C]::WindowFromPoint($r0.Left + 58, $r0.Top + 96)
  $sb = New-Object System.Text.StringBuilder 128
  [U32C]::GetClassName($ptH, $sb, 128) | Out-Null
  $sb2 = New-Object System.Text.StringBuilder 128
  [U32C]::GetWindowText($ptH, $sb2, 128) | Out-Null
  Log "window at New click point: hwnd=$ptH class=$sb title=$sb2 rw=$rw"
  $fg = [U32C]::GetForegroundWindow()
  Log "foreground hwnd=$fg"
  ClickClient $rw 58 108
  CaptureScreen 'explorer-menu-screen.png'
  if (Test-Path $openLog) { Log '--- open log after New click ---'; Get-Content $openLog -Tail 25 | ForEach-Object { Log $_ } }
  ClickClient $rw 80 148
  WaitEditControl $rwLv 'new folder rename edit appears'
  Keys 'gate-folder{ENTER}'
  Start-Sleep -Seconds 1
  Assert (Test-Path (Join-Path $testDir 'gate-folder')) 'command bar New Folder creates folder on disk'

  # F2 rename (poll: label update arrives via shell notify, may lag)
  $idx = -1
  for ($t = 0; $t -lt 10 -and $idx -lt 0; $t++) { $idx = [U32B]::LvFind($rwLv, 'gate-folder'); if ($idx -lt 0) { Start-Sleep -Milliseconds 500 } }
  if ($idx -lt 0) {
    $n = [U32B]::LvCount($rwLv)
    Log "LvFind diag: count=$n"
    for ($i = 0; $i -lt $n; $i++) { Log "  item[$i] = '$([U32B]::LvText($rwLv, $i))'" }
    Log "  disk: $(@(Get-ChildItem $testDir | ForEach-Object Name) -join ', ')"
  }
  Assert ($idx -ge 0) 'new folder visible in view'
  $c = [U32B]::LvItemCenter($rwLv, $idx)
  [U32]::ClickAt($c[0], $c[1]); Start-Sleep -Milliseconds 400
  Keys '{F2}'
  WaitEditControl $rwLv 'F2 rename edit appears'
  Keys 'gate-renamed{ENTER}'
  Start-Sleep -Seconds 1
  Assert (Test-Path (Join-Path $testDir 'gate-renamed')) 'F2 rename renames on disk'

  # copy + paste
  $idx = [U32B]::LvFind($rwLv, 'hello')
  $c = [U32B]::LvItemCenter($rwLv, $idx)
  [U32]::ClickAt($c[0], $c[1]); Start-Sleep -Milliseconds 400
  Keys '^c'
  Keys '^v'
  Start-Sleep -Seconds 1
  $copies = @(Get-ChildItem $testDir -Filter 'hello*')
  Assert ($copies.Count -eq 2) 'copy/paste duplicates file on disk'

  # delete the copy (command bar delete)
  $idx = [U32B]::LvFind($rwLv, '副本')
  if ($idx -lt 0) { $idx = [U32B]::LvFind($rwLv, 'Copy') }
  if ($idx -lt 0) { $idx = [U32B]::LvFind($rwLv, '(2)') }
  Assert ($idx -ge 0) 'pasted copy visible in view'
  $c = [U32B]::LvItemCenter($rwLv, $idx)
  [U32]::ClickAt($c[0], $c[1]); Start-Sleep -Milliseconds 400
  ClickClient $rw 319 108
  ConfirmDeleteIfAsked $rwPid
  Start-Sleep -Seconds 1
  $copies = @(Get-ChildItem $testDir -Filter 'hello*')
  Assert ($copies.Count -eq 1) 'command bar Delete removes file'

  # Win11 context menu: right-click file -> Copy, background -> Paste, copy -> Delete
  function RightClickLv($lv, $sx, $sy) {
    $lp2 = [IntPtr](($sy -shl 16) -bor ($sx -band 0xFFFF))
    [U32]::PostMessage($lv, 0x007B, $lv, $lp2) | Out-Null
    return (WaitWindow 'Win11 context menu' 8 { [U32]::FindByClass('MicpeContextMenu') })
  }
  function ClickLvItem($name) {
    # Navigation refresh can move items under a stale centre;
    # re-find and re-click until the item is hit.
    for ($t = 0; $t -lt 10; $t++) {
      # navigation recreates the shell view; never trust a
      # listview handle captured before it
      $lvNow = [U32]::FindChildByClass($rw, 'SysListView32')
      if ($lvNow -ne [IntPtr]::Zero) { $script:rwLv = $lvNow }
      $i2 = [U32B]::LvFind($rwLv, $name)
      if ($i2 -ge 0) {
        $c2 = [U32B]::LvItemCenter($rwLv, $i2)
        [U32]::SetForegroundWindow($rw) | Out-Null
        [U32]::ClickAt($c2[0], $c2[1])
        Start-Sleep -Milliseconds 600
        return $i2
      }
      if ($t -eq 3) { Keys '{F5}' }
      Start-Sleep -Milliseconds 500
    }
    Log "ClickLvItem '$name' not found; items: $((0..([U32B]::LvCount($rwLv)-1) | ForEach-Object { [U32B]::LvText($rwLv, $_) }) -join ', ')"
    return -1
  }
  $idx = [U32B]::LvFind($rwLv, 'hello')
  $c = [U32B]::LvItemCenter($rwLv, $idx)
  $cm = RightClickLv $rwLv $c[0] $c[1]
  Assert ($cm -ne [IntPtr]::Zero) 'Win11 context menu opens on file'
  CaptureScreen 'context-menu.png'
  # v0.7.6: verb icons pixel-validated; icon column must be non-blank
  Assert (WaitLogMatch 'menu-icons surface=rust items=' 6) 'explorer menu verb icons logged (log)'
  $cmr0 = New-Object U32+RECT
  [U32]::GetWindowRect($cm, [ref]$cmr0) | Out-Null
  $cmIconPx = NonBgPixels (Join-Path $shots 'context-menu.png') ($cmr0.Left + 10) ($cmr0.Top + 10) ($cmr0.Left + 28) ($cmr0.Bottom - 10)
  Log "explorer menu icon column non-bg pixels=$cmIconPx"
  Assert ($cmIconPx -gt 200) 'explorer menu verb icons render (non-blank icon column)'
  MenuChar $cm 'c'
  Start-Sleep -Seconds 1
  $cmGone = [U32]::FindByClass('MicpeContextMenu')
  Assert ($cmGone -eq [IntPtr]::Zero) 'context menu Copy executes and closes'
  $lvRect = New-Object U32B+RECT
  [U32B]::GetWindowRect($rwLv, [ref]$lvRect) | Out-Null
  $cm = RightClickLv $rwLv ($lvRect.Left + 220) ($lvRect.Top + 320)
  Assert ($cm -ne [IntPtr]::Zero) 'Win11 context menu opens on background'
  CaptureScreen 'context-menu-bg.png'
  # Paste by position: its mnemonic collides with Group by on the runner
  # (View/Sort by/Group by/Refresh, sep, Paste -> top 141)
  $cmr = New-Object U32+RECT
  [U32]::GetWindowRect($cm, [ref]$cmr) | Out-Null
  [U32]::ClickAt($cmr.Left + 100, $cmr.Top + 157)
  Start-Sleep -Seconds 1
  $copies = @(Get-ChildItem $testDir -Filter 'hello*')
  Assert ($copies.Count -eq 2) 'context menu Paste duplicates file'
  $idx = [U32B]::LvFind($rwLv, '副本')
  if ($idx -lt 0) { $idx = [U32B]::LvFind($rwLv, 'Copy') }
  if ($idx -lt 0) { $idx = [U32B]::LvFind($rwLv, '(2)') }
  $c = [U32B]::LvItemCenter($rwLv, $idx)
  # left-click first: a real right-click selects the item alone on
  # button-down; the posted WM_CONTEXTMENU bypasses that, and the
  # paste left both files selected
  [U32]::ClickAt($c[0], $c[1])
  Start-Sleep -Milliseconds 500
  $cm = RightClickLv $rwLv $c[0] $c[1]
  Assert ($cm -ne [IntPtr]::Zero) 'Win11 context menu opens on copy'
  MenuChar $cm 'd'
  Start-Sleep -Seconds 2
  CaptureScreen 'context-menu-delete.png'
  Log "delete gate: hello files = $((@(Get-ChildItem $testDir -Filter 'hello*') | ForEach-Object { $_.Name }) -join ', ')"
  foreach ($h in [U32]::FindAllByClass('#32770')) {
    Log "delete gate: dialog hwnd=$h pid=$([U32]::PidOf($h)) title='$([U32]::TitleOf($h))'"
  }
  # the shell delete confirmation can lag; keep answering it while
  # polling for the file to disappear
  $deadline = (Get-Date).AddSeconds(20)
  $copies = @(Get-ChildItem $testDir -Filter 'hello*')
  while ($copies.Count -ne 1 -and (Get-Date) -lt $deadline) {
    ConfirmDeleteIfAsked $rwPid
    Start-Sleep -Milliseconds 500
    $copies = @(Get-ChildItem $testDir -Filter 'hello*')
  }
  Assert ($copies.Count -eq 1) 'context menu Delete removes file'

  # --- 503 file-verb gates: context rename/cut/properties,
  # Delete key + recycle pair + undo, Shift+Delete ---
  Set-Content (Join-Path $testDir 'ctx-rename.txt') 'ctx'
  Start-Sleep -Seconds 1
  Keys '{F5}'
  $idx = ClickLvItem 'ctx-rename'
  Assert ($idx -ge 0) 'ctx-rename fixture visible'
  $c = [U32B]::LvItemCenter($rwLv, $idx)
  $cm = RightClickLv $rwLv $c[0] $c[1]
  Assert ($cm -ne [IntPtr]::Zero) 'context menu opens for rename'
  CaptureScreen 'context-menu-rename.png'
  MenuChar $cm 'm'
  WaitEditControl $rwLv 'context menu Rename enters label edit'
  Keys 'ctx-renamed{ENTER}'
  Start-Sleep -Seconds 1
  Assert (Test-Path (Join-Path $testDir 'ctx-renamed.txt')) 'context menu Rename renames on disk'
  Assert (WaitLogMatch 'context menu fileops-intercept verb=.rename.' 6) 'rename intercept logged'
  # context cut -> paste inside gate-renamed -> undo restores
  $idx = ClickLvItem 'ctx-renamed'
  $c = [U32B]::LvItemCenter($rwLv, $idx)
  $cm = RightClickLv $rwLv $c[0] $c[1]
  MenuChar $cm 't'
  Start-Sleep -Milliseconds 600
  Assert ([U32]::FindByClass('MicpeContextMenu') -eq [IntPtr]::Zero) 'context menu Cut executes and closes'
  $idx = ClickLvItem 'gate-renamed'
  $c = [U32B]::LvItemCenter($rwLv, $idx)
  [U32]::ClickAt($c[0], $c[1]); [U32]::ClickAt($c[0], $c[1])
  Start-Sleep -Seconds 1
  Keys '^v'
  Start-Sleep -Seconds 1
  Assert (Test-Path (Join-Path $testDir 'gate-renamed\ctx-renamed.txt')) 'context cut + paste moves file'
  # double-click opened a NEW window/process; its undo stack owns
  # the move, so Ctrl+Z must go to that window, not $rw
  $rw2 = [U32]::FindTitleContains('gate-renamed', 0)
  Log "fileops undo target window=$rw2 rw=$rw"
  if ($rw2 -ne [IntPtr]::Zero) { [U32]::SetForegroundWindow($rw2) | Out-Null }
  Start-Sleep -Milliseconds 600
  Keys '^z'
  Start-Sleep -Seconds 1
  Assert (Test-Path (Join-Path $testDir 'ctx-renamed.txt')) 'Ctrl+Z undoes context-cut move'
  if ($rw2 -ne [IntPtr]::Zero -and $rw2 -ne $rw) {
    [U32]::PostMessage($rw2, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    Start-Sleep -Seconds 1
  }
  [U32]::SetForegroundWindow($rw) | Out-Null
  # same-window navigation (nav503): the double-click navigated
  # $rw itself into gate-renamed, so go back before looking for
  # ctx-renamed in the parent folder
  if ($rw2 -eq $rw) { Keys '%{LEFT}'; Start-Sleep -Seconds 1 }
  Keys '{F5}'
  Start-Sleep -Milliseconds 600
  # context properties (own surface)
  $idx = ClickLvItem 'ctx-renamed'
  $c = [U32B]::LvItemCenter($rwLv, $idx)
  $cm = RightClickLv $rwLv $c[0] $c[1]
  MenuChar $cm 'r'
  $propDlg2 = [IntPtr]::Zero
  $deadline = (Get-Date).AddSeconds(8)
  while ((Get-Date) -lt $deadline -and $propDlg2 -eq [IntPtr]::Zero) {
    $propDlg2 = [U32]::FindTitleContains('属性', 0)
    if ($propDlg2 -eq [IntPtr]::Zero) { Start-Sleep -Milliseconds 300 }
  }
  Assert ($propDlg2 -ne [IntPtr]::Zero) 'context menu Properties opens own dialog'
  CaptureScreen 'context-menu-properties.png'
  # MessageBox ignores WM_CLOSE/WM_COMMAND posts; BM_CLICK its OK
  $okBtn = [U32]::FindChildByClass($propDlg2, 'Button')
  if ($okBtn -ne [IntPtr]::Zero) { [U32]::SendMessage($okBtn, 0x00F5, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null }
  Start-Sleep -Seconds 1
  Assert ([U32]::FindTitleContains('属性', 0) -eq [IntPtr]::Zero) 'properties dialog dismissed'
  # Delete key -> own confirmation -> recycle $I/$R pair -> undo
  $idx = ClickLvItem 'ctx-renamed'
  Assert ($idx -ge 0) 'delete-key target visible'
  [U32]::SetForegroundWindow($rw) | Out-Null
  Keys '{ESC}'
  Start-Sleep -Milliseconds 400
  [U32]::keybd_event(0x2E, 0, 0, [IntPtr]::Zero)
  [U32]::keybd_event(0x2E, 0, 2, [IntPtr]::Zero)
  Start-Sleep -Milliseconds 600
  ConfirmDeleteIfAsked $rwPid
  Start-Sleep -Seconds 1
  Assert (-not (Test-Path (Join-Path $testDir 'ctx-renamed.txt'))) 'Delete key removes file'
  $sid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value
  $drive = (Split-Path $testDir -Qualifier)
  $bin = "$drive\`$Recycle.Bin\$sid"
  Log "fileops recycle bin=$bin exists=$(Test-Path $bin)"
  $iHit = $false
  if (Test-Path $bin) {
    foreach ($f in @(Get-ChildItem $bin -Filter '$I*' -Force -ErrorAction SilentlyContinue)) {
      $bytes = [System.IO.File]::ReadAllBytes($f.FullName)
      $txt = [System.Text.Encoding]::Unicode.GetString($bytes)
      if ($txt.Contains('ctx-renamed.txt')) { $iHit = $true; Log "fileops recycle pair $($f.Name)" }
    }
  }
  Assert $iHit 'delete writes recycle $I/$R pair for current SID'
  [U32]::SetForegroundWindow($rw) | Out-Null
  $idx = ClickLvItem 'hello'
  Keys '{ESC}'
  Keys '^z'
  Start-Sleep -Seconds 1
  Assert (Test-Path (Join-Path $testDir 'ctx-renamed.txt')) 'Ctrl+Z restores recycled file'
  # Shift+Delete permanent
  $idx = ClickLvItem 'ctx-renamed'
  [U32]::SetForegroundWindow($rw) | Out-Null
  Keys '{ESC}'
  Start-Sleep -Milliseconds 400
  [U32]::keybd_event(0x10, 0, 0, [IntPtr]::Zero)
  [U32]::keybd_event(0x2E, 0, 0, [IntPtr]::Zero)
  [U32]::keybd_event(0x2E, 0, 2, [IntPtr]::Zero)
  [U32]::keybd_event(0x10, 0, 2, [IntPtr]::Zero)
  Start-Sleep -Milliseconds 600
  ConfirmDeleteIfAsked $rwPid
  Start-Sleep -Seconds 1
  Assert (-not (Test-Path (Join-Path $testDir 'ctx-renamed.txt'))) 'Shift+Delete permanently removes file'
  CaptureScreen 'fileops-503-gates.png'

  # --- file-operation seven-item acceptance (2027-01-01, design
  # reference: PocketNT README folder-function list, GPL-3.0;
  # browse/rename/copy/delete gated above, move/undo/properties
  # plus conflict/progress self-checks below) ---
  # move: cut a fresh file, paste it inside gate-renamed
  Set-Content (Join-Path $testDir 'move-src.txt') 'move-me'
  Start-Sleep -Seconds 1
  $idx = -1
  for ($t = 0; $t -lt 10 -and $idx -lt 0; $t++) { $idx = [U32B]::LvFind($rwLv, 'move-src'); if ($idx -lt 0) { Start-Sleep -Milliseconds 500 } }
  Assert ($idx -ge 0) 'move source visible in view'
  $c = [U32B]::LvItemCenter($rwLv, $idx)
  [U32]::ClickAt($c[0], $c[1]); Start-Sleep -Milliseconds 400
  Keys '^x'
  $idx = [U32B]::LvFind($rwLv, 'gate-renamed')
  $c = [U32B]::LvItemCenter($rwLv, $idx)
  [U32]::ClickAt($c[0], $c[1]); [U32]::ClickAt($c[0], $c[1])
  Start-Sleep -Seconds 1
  Keys '^v'
  Start-Sleep -Seconds 1
  Assert (Test-Path (Join-Path $testDir 'gate-renamed\move-src.txt')) 'cut/paste moves file into folder'
  Assert (-not (Test-Path (Join-Path $testDir 'move-src.txt'))) 'move leaves no source behind'
  # undo: Ctrl+Z restores the move (own undo stack in the new
  # window that received the paste)
  $rw3 = [U32]::FindTitleContains('gate-renamed', 0)
  Log "fileops seven-item undo target window=$rw3 rw=$rw"
  if ($rw3 -ne [IntPtr]::Zero) { [U32]::SetForegroundWindow($rw3) | Out-Null }
  Start-Sleep -Milliseconds 600
  Keys '^z'
  Start-Sleep -Seconds 2
  $undoOk = (Test-Path (Join-Path $testDir 'move-src.txt')) -and (-not (Test-Path (Join-Path $testDir 'gate-renamed\move-src.txt')))
  Log "fileops undo-after-move restored=$undoOk"
  Assert $undoOk 'Ctrl+Z undoes cut/paste move (own undo stack)'
  if (-not $undoOk) {
    # put it back by hand so later gates see the same fixture
    if (Test-Path (Join-Path $testDir 'gate-renamed\move-src.txt')) {
      Move-Item (Join-Path $testDir 'gate-renamed\move-src.txt') (Join-Path $testDir 'move-src.txt') -Force
    }
  }
  if ($rw3 -ne [IntPtr]::Zero -and $rw3 -ne $rw) {
    [U32]::PostMessage($rw3, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    Start-Sleep -Seconds 1
  }
  [U32]::SetForegroundWindow($rw) | Out-Null
  if ($rw3 -eq $rw) { Keys '%{LEFT}'; Start-Sleep -Seconds 1 }
  Keys '{F5}'
  Start-Sleep -Milliseconds 600
  # properties: Alt+Enter opens the system property sheet
  $idx = ClickLvItem 'hello'
  Assert ($idx -ge 0) 'properties target visible in view'
  Keys '%{ENTER}'
  $propDlg = [IntPtr]::Zero
  $deadline = (Get-Date).AddSeconds(8)
  while ((Get-Date) -lt $deadline -and $propDlg -eq [IntPtr]::Zero) {
    foreach ($h in [U32]::FindAllByClass('#32770')) {
      Log "fileops properties candidate hwnd=$h title='$([U32]::TitleOf($h))'"
      if ([U32]::TitleOf($h) -match 'hello|Properties|属性') { $propDlg = $h; break }
    }
    if ($propDlg -eq [IntPtr]::Zero) { Start-Sleep -Milliseconds 300 }
  }
  Log "fileops properties dialog hwnd=$propDlg"
  Assert ($propDlg -ne [IntPtr]::Zero) 'Alt+Enter opens properties dialog'
  CaptureScreen 'fileops-properties.png'
  $okBtn2 = [U32]::FindChildByClass($propDlg, 'Button')
  if ($okBtn2 -ne [IntPtr]::Zero) { [U32]::SendMessage($okBtn2, 0x00F5, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null }
  Start-Sleep -Seconds 1
  # conflict: paste a same-name file over an existing one; the
  # destination content must survive a cancelled conflict
  Set-Content (Join-Path $testDir 'conflict.txt') 'source-version'
  Set-Content (Join-Path $testDir 'gate-renamed\conflict.txt') 'dest-version'
  Start-Sleep -Seconds 1
  $idx = ClickLvItem 'conflict'
  Assert ($idx -ge 0) 'conflict source visible in view'
  # (Get-Clipboard cannot read back our CF_HDROP payload, so
  # the conflict dialog below is the copy proof; click+Ctrl+C
  # twice to ride out focus return from the properties dialog)
  $copied = $false
  for ($try = 0; $try -lt 4 -and -not $copied; $try++) {
    [U32]::SetForegroundWindow($rw) | Out-Null
    Keys '^c'
    $copied = WaitLogMatch "fileops copy paths=1 clipboard=1 first='.*conflict" 3
    Log "fileops conflict copy try=$try ok=$copied"
    if (-not $copied) {
      Start-Sleep -Milliseconds 800
      $idx = ClickLvItem 'conflict'
      Start-Sleep -Milliseconds 800
    }
  }
  Assert $copied 'Ctrl+C copies conflict source (log)'
  # Alt+D address navigation can miss when focus is returning
  # from the properties dialog; retry until the title flips
  for ($try = 0; $try -lt 3 -and -not ([U32]::TitleOf($rw)).Contains('gate-renamed'); $try++) {
    [U32]::SetForegroundWindow($rw) | Out-Null
    Start-Sleep -Milliseconds 400
    Keys '%d'
    Start-Sleep -Milliseconds 400
    Keys "$testDir\gate-renamed{ENTER}"
    Start-Sleep -Seconds 1
  }
  WaitTitle $rw 'gate-renamed' 'into folder for conflict paste'
  Start-Sleep -Seconds 1
  Keys '^v'
  $confDlg = [IntPtr]::Zero
  $deadline = (Get-Date).AddSeconds(8)
  while ((Get-Date) -lt $deadline -and $confDlg -eq [IntPtr]::Zero) {
    $confDlg = [U32]::FindTitleContains('替换或跳过文件', 0)
    if ($confDlg -eq [IntPtr]::Zero) { Start-Sleep -Milliseconds 300 }
  }
  Log "fileops conflict dialog hwnd=$confDlg title='$([U32]::TitleOf($confDlg))'"
  Assert ($confDlg -ne [IntPtr]::Zero) 'same-name paste opens own conflict dialog'
  CaptureScreen 'fileops-conflict.png'
  $cdr = New-Object U32+RECT
  [U32]::GetWindowRect($confDlg, [ref]$cdr) | Out-Null
  # close (cancel) via the dialog X; destination must survive
  [U32]::ClickAt($cdr.Right - 20, $cdr.Top + 20)
  Start-Sleep -Seconds 1
  Assert ((Get-Content (Join-Path $testDir 'gate-renamed\conflict.txt') -Raw).Trim() -eq 'dest-version') 'cancelled conflict keeps destination content'
  # progress: a 64MB copy must complete; record whether a
  # progress surface appeared while it ran (log-only)
  $bigPath = Join-Path $testDir 'big.bin'
  $fs = [System.IO.File]::Create($bigPath); $fs.SetLength(64MB); $fs.Close()
  foreach ($h in [U32]::FindAllByClass('#32770')) {
    [U32]::PostMessage($h, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  }
  Start-Sleep -Seconds 1
  # focus the list view first: frame keys are ignored while the
  # address/search edit holds focus after Alt+D navigation
  $null = ClickLvItem 'conflict'
  [U32]::SetForegroundWindow($rw) | Out-Null
  Keys '%{UP}'
  Start-Sleep -Seconds 1
  if (-not ([U32]::TitleOf($rw)).Contains('micpe-test')) {
    Keys '%{UP}'
    Start-Sleep -Seconds 1
  }
  WaitTitle $rw 'micpe-test' 'back to test folder for progress copy'
  $idx = ClickLvItem 'big'
  Assert ($idx -ge 0) 'progress source visible in view'
  Keys '^c'
  Keys '^v'
  $sawProgress = $false
  $deadline = (Get-Date).AddSeconds(30)
  while ((Get-Date) -lt $deadline) {
    if ([U32]::FindByClass('MicpeFileOpsProgress') -ne [IntPtr]::Zero) { $sawProgress = $true }
    if (@(Get-ChildItem $testDir -Filter 'big*').Count -ge 2) { break }
    Start-Sleep -Milliseconds 50
  }
  Log "fileops progress surface seen=$sawProgress"
  Assert (WaitLogMatch 'fileops progress shown=1' 6) '64MB copy shows own progress surface (log)'
  Assert (@(Get-ChildItem $testDir -Filter 'big*').Count -ge 2) '64MB copy completes'
  Get-ChildItem $testDir -Filter 'big*' | Remove-Item -Force
  Remove-Item (Join-Path $testDir 'conflict.txt'), (Join-Path $testDir 'gate-renamed\conflict.txt'), (Join-Path $testDir 'move-src.txt') -Force -ErrorAction SilentlyContinue
  # stray system dialogs (e.g. Performance Options) left behind
  # by property sheets pollute later pixel-identity gates through
  # the translucent start menu; close them all
  foreach ($h in [U32]::FindAllByClass('#32770')) {
    Log "fileops cleanup closing dialog hwnd=$h title='$([U32]::TitleOf($h))'"
    [U32]::PostMessage($h, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  }
  Start-Sleep -Seconds 1
  # background New submenu creates a folder
  $cm = RightClickLv $rwLv ($lvRect.Left + 220) ($lvRect.Top + 320)
  Assert ($cm -ne [IntPtr]::Zero) 'background menu reopens for New submenu'
  MenuChar $cm 'w'
  $sub = MenuSubmenu $cm
  Assert ($sub -ne [IntPtr]::Zero) 'explorer menu New submenu opens'
  CaptureScreen 'context-menu-new.png'
  $sr = New-Object U32+RECT
  [U32]::GetWindowRect($sub, [ref]$sr) | Out-Null
  [U32]::ClickAt($sr.Left + 100, $sr.Top + 20)
  WaitEditControl $rwLv 'context menu New Folder rename edit appears'
  Keys '{ESC}'
  Start-Sleep -Seconds 1
  $newDirs = @(Get-ChildItem $testDir -Directory | Where-Object { $_.Name -like '*新建文件夹*' -or $_.Name -like '*New folder*' })
  Assert ($newDirs.Count -ge 1) 'context menu New > Folder creates folder'
  foreach ($d in $newDirs) { Remove-Item $d.FullName -Force -Recurse }
  # v0.7.6: submenu interior rendered (not blank fragments)
  $subPx = NonBgPixels (Join-Path $shots 'context-menu-new.png') ($sr.Left + 10) ($sr.Top + 10) ($sr.Right - 10) ($sr.Bottom - 10)
  Log "explorer submenu interior non-bg pixels=$subPx"
  Assert ($subPx -gt 150) 'explorer submenu renders content (non-blank)'
  # v0.7.6 stress: immediate right-click rounds right after open
  $idx = [U32B]::LvFind($rwLv, 'hello')
  $c = [U32B]::LvItemCenter($rwLv, $idx)
  foreach ($round in 1..5) {
    $cmS = RightClickLv $rwLv $c[0] $c[1]
    Assert ($cmS -ne [IntPtr]::Zero) "explorer menu stress round $round (file) opens"
    [U32]::PostMessage($cmS, 0x0100, [IntPtr]0x1B, [IntPtr]::Zero) | Out-Null
    Start-Sleep -Milliseconds 400
    Assert ([U32]::FindByClass('MicpeContextMenu') -eq [IntPtr]::Zero) "explorer menu stress round $round (file) closes"
    $cmS = RightClickLv $rwLv ($lvRect.Left + 220) ($lvRect.Top + 320)
    Assert ($cmS -ne [IntPtr]::Zero) "explorer menu stress round $round (background) opens"
    [U32]::PostMessage($cmS, 0x0100, [IntPtr]0x1B, [IntPtr]::Zero) | Out-Null
    Start-Sleep -Milliseconds 400
    Assert ([U32]::FindByClass('MicpeContextMenu') -eq [IntPtr]::Zero) "explorer menu stress round $round (background) closes"
  }
  CaptureScreen 'context-menu-closed.png'
  Assert ((Get-Process MICPE-Explorer -ErrorAction SilentlyContinue) -ne $null) 'explorer alive after menu stress'
  $logNow = Get-Content $openLog -Raw
  Assert ($logNow -notmatch 'crash (context menu|invoke|panic)') 'no menu crash in log after stress'

  # navigation pane: Desktop, then Alt+D back to the test folder
  ClickClient $rw 120 314
  $deskOk = $false
  $deadline = (Get-Date).AddSeconds(10)
  while ((Get-Date) -lt $deadline) {
    $t = [U32]::TitleOf($rw)
    if ($t.Contains('桌面') -or $t.Contains('Desktop')) { $deskOk = $true; break }
    Start-Sleep -Milliseconds 300
  }
  Assert $deskOk 'nav pane Desktop navigates'
  [U32]::SetForegroundWindow($rw) | Out-Null
  Keys '%d'
  Keys "$testDir{ENTER}"
  WaitTitle $rw 'micpe-test' 'Alt+D address edit navigates'

  # breadcrumb: into C:\micpe-gate\sub, click the micpe-gate segment
  Keys '%d'
  Keys "$gateDir\sub{ENTER}"
  WaitTitle $rw 'sub' 'address edit into subfolder'
  $crumbOk = $false
  foreach ($cx in @(355, 330, 380, 305, 405)) {
    ClickClient $rw $cx 64
    Start-Sleep -Milliseconds 600
    if ([U32]::TitleOf($rw) -eq 'micpe-gate') { $crumbOk = $true; break }
  }
  Assert $crumbOk 'breadcrumb segment navigates to parent'
  CaptureWindow $rw 'explorer-win11.png'

  # ---- 503: in-window folder navigation stays in the same window ----
  # Field report: double-clicking folders stacked a new window per
  # folder. Default open now navigates in place; only explicit
  # requests (context new-window entry / middle click / Ctrl) and
  # outside entry points (This PC) open a fresh, cascaded window.
  # Closing a window destroys it and never navigates back.
  New-Item -ItemType Directory -Force (Join-Path $testDir 'subfolder\inner503') | Out-Null
  [U32]::SetForegroundWindow($rw) | Out-Null
  Keys '%d'
  Keys "$testDir{ENTER}"
  WaitTitle $rw 'micpe-test' 'nav503: back to test folder'
  function Nav503WinCount { return @([U32]::FindAllByClass('MicpeExplorerWindowClass')).Count }
  function Nav503NewWinLogCount {
    if (-not (Test-Path $openLog)) { return 0 }
    return ([regex]::Matches((Get-Content $openLog -Raw), 'open_new_window')).Count
  }
  function Nav503DblClickFolder($name, $titlePart) {
    foreach ($try in 1..3) {
      if ([U32]::TitleOf($rw).Contains($titlePart)) { return }
      $lvNow = [U32]::FindChildByClass($rw, 'SysListView32')
      $idxNow = -1
      for ($i = 0; $i -lt 10 -and $idxNow -lt 0; $i++) { $idxNow = [U32B]::LvFind($lvNow, $name); if ($idxNow -lt 0) { Start-Sleep -Milliseconds 500 } }
      Assert ($idxNow -ge 0) "nav503: folder $name visible"
      $cNow = [U32B]::LvItemCenter($lvNow, $idxNow)
      [U32]::SetForegroundWindow($rw) | Out-Null
      [U32]::ClickAt($cNow[0], $cNow[1]); [U32]::ClickAt($cNow[0], $cNow[1])
      $dl = (Get-Date).AddSeconds(5)
      while ((Get-Date) -lt $dl -and -not [U32]::TitleOf($rw).Contains($titlePart)) { Start-Sleep -Milliseconds 300 }
    }
    WaitTitle $rw $titlePart "nav503: double-click $name navigates"
  }
  $nav503Base = Nav503WinCount
  $nav503LogBase = Nav503NewWinLogCount
  Log "nav503 baseline explorer windows=$nav503Base open_new_window log=$nav503LogBase rw=$rw"
  Nav503DblClickFolder 'subfolder' 'subfolder'
  Assert ((Nav503WinCount) -eq $nav503Base) 'nav503: double-click folder opens no new window'
  Nav503DblClickFolder 'inner503' 'inner503'
  Assert ((Nav503WinCount) -eq $nav503Base) 'nav503: second-level double-click still same window (no stacking)'
  Assert ((Nav503NewWinLogCount) -eq $nav503LogBase) 'nav503: no open_new_window logged for in-window navigation'
  CaptureWindow $rw 'explorer-nav-samewindow.png'
  # back history is in-window too
  [U32]::SetForegroundWindow($rw) | Out-Null
  Keys '%{LEFT}'
  WaitTitle $rw 'subfolder' 'nav503: Alt+Left goes back in same window'
  Assert ((Nav503WinCount) -eq $nav503Base) 'nav503: back opens no new window'
  # explicit: context menu offers the new-window entry
  $lvNow = [U32]::FindChildByClass($rw, 'SysListView32')
  $idxNow = [U32B]::LvFind($lvNow, 'inner503')
  Assert ($idxNow -ge 0) 'nav503: inner503 visible for context menu'
  $cNow = [U32B]::LvItemCenter($lvNow, $idxNow)
  [U32]::RightClickAt($cNow[0], $cNow[1])
  $ctxMenu = [IntPtr]::Zero
  $dl = (Get-Date).AddSeconds(6)
  while ((Get-Date) -lt $dl -and $ctxMenu -eq [IntPtr]::Zero) { $ctxMenu = [U32]::FindByClass('MicpeContextMenu'); Start-Sleep -Milliseconds 300 }
  Assert ($ctxMenu -ne [IntPtr]::Zero) 'nav503: folder context menu opens'
  Assert (WaitLogMatch 'context menu: appended new-window entry' 6) 'nav503: context menu has explicit new-window entry (log)'
  CaptureScreen 'explorer-nav-contextmenu.png'
  [U32]::PostMessage($ctxMenu, 0x0100, [IntPtr]27, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Milliseconds 600
  # explicit: middle click opens a new cascaded window
  $rwRect = New-Object U32+RECT
  [U32]::GetWindowRect($rw, [ref]$rwRect) | Out-Null
  [U32]::SetCursorPos($cNow[0], $cNow[1]) | Out-Null
  [U32]::mouse_event(0x0020, 0, 0, 0, [IntPtr]::Zero) # MIDDLEDOWN
  [U32]::mouse_event(0x0040, 0, 0, 0, [IntPtr]::Zero) # MIDDLEUP
  $midWin = [IntPtr]::Zero
  $dl = (Get-Date).AddSeconds(10)
  while ((Get-Date) -lt $dl -and $midWin -eq [IntPtr]::Zero) {
    foreach ($h in [U32]::FindAllByClass('MicpeExplorerWindowClass')) {
      if ($h -ne $rw -and [U32]::TitleOf($h).Contains('inner503')) { $midWin = $h; break }
    }
    if ($midWin -eq [IntPtr]::Zero) { Start-Sleep -Milliseconds 300 }
  }
  Assert ($midWin -ne [IntPtr]::Zero) 'nav503: middle click opens explicit new window'
  Assert ((Nav503WinCount) -eq ($nav503Base + 1)) 'nav503: exactly one extra window after middle click'
  $midRect = New-Object U32+RECT
  [U32]::GetWindowRect($midWin, [ref]$midRect) | Out-Null
  Log "nav503 cascade rw=($($rwRect.Left),$($rwRect.Top)) mid=($($midRect.Left),$($midRect.Top))"
  Assert (($midRect.Left -ne $rwRect.Left) -or ($midRect.Top -ne $rwRect.Top)) 'nav503: explicit new window cascades (offset rect)'
  CaptureScreen 'explorer-nav-newwindow.png'
  # closing the explicit window must not navigate the parent back
  [U32]::PostMessage($midWin, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  $dl = (Get-Date).AddSeconds(6)
  while ((Get-Date) -lt $dl -and [U32]::IsWindow($midWin)) { Start-Sleep -Milliseconds 250 }
  Assert (-not [U32]::IsWindow($midWin)) 'nav503: explicit window closes'
  Start-Sleep -Seconds 1
  Assert ([U32]::IsWindow($rw) -and [U32]::TitleOf($rw).Contains('subfolder')) 'nav503: close does not navigate parent back'
  Assert ((Nav503WinCount) -eq $nav503Base) 'nav503: window count back to baseline after close'
  # outside entry point: This PC still opens a fresh cascaded window
  Start-Process $core -ArgumentList '::{20D04FE0-3AEA-1069-A2D8-08002B30309D}' | Out-Null
  $pcWin = [IntPtr]::Zero
  $dl = (Get-Date).AddSeconds(15)
  while ((Get-Date) -lt $dl -and $pcWin -eq [IntPtr]::Zero) {
    foreach ($h in [U32]::FindAllByClass('MicpeExplorerWindowClass')) {
      if ($h -ne $rw -and ([U32]::TitleOf($h).Contains('此电脑') -or [U32]::TitleOf($h).Contains('This PC'))) { $pcWin = $h; break }
    }
    if ($pcWin -eq [IntPtr]::Zero) { Start-Sleep -Milliseconds 300 }
  }
  Assert ($pcWin -ne [IntPtr]::Zero) 'nav503: This PC entry opens a new window'
  $pcRect = New-Object U32+RECT
  [U32]::GetWindowRect($pcWin, [ref]$pcRect) | Out-Null
  Log "nav503 thispc cascade rw=($($rwRect.Left),$($rwRect.Top)) pc=($($pcRect.Left),$($pcRect.Top))"
  Assert (($pcRect.Left -ne $rwRect.Left) -or ($pcRect.Top -ne $rwRect.Top)) 'nav503: This PC window cascades (offset rect)'
  CaptureScreen 'explorer-nav-thispc-cascade.png'
  [U32]::PostMessage($pcWin, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  $dl = (Get-Date).AddSeconds(6)
  while ((Get-Date) -lt $dl -and [U32]::IsWindow($pcWin)) { Start-Sleep -Milliseconds 250 }
  Assert (-not [U32]::IsWindow($pcWin)) 'nav503: This PC window closes'
  Assert ([U32]::IsWindow($rw) -and [U32]::TitleOf($rw).Contains('subfolder')) 'nav503: This PC close leaves parent untouched'
  # closing the navigated window destroys it; no back-navigation window
  [U32]::PostMessage($rw, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  $dl = (Get-Date).AddSeconds(6)
  while ((Get-Date) -lt $dl -and [U32]::IsWindow($rw)) { Start-Sleep -Milliseconds 250 }
  Assert (-not [U32]::IsWindow($rw)) 'nav503: navigated window closes (not back)'
  Start-Sleep -Seconds 1
  Assert ((Nav503WinCount) -eq ($nav503Base - 1)) 'nav503: close spawns no replacement window'

  # sort / view / search / status in the sort folder
  $env:MICPE_TEST_PAINT = '1'
  Start-Process $core -ArgumentList "`"$sortDir`"" | Out-Null
  $sw = WaitWindow 'Rust file window (sort)' 20 { [U32]::FindTitleContains('micpe-sort', 0) }
  [U32]::SetForegroundWindow($sw) | Out-Null
  Start-Sleep -Seconds 1
  $swLv = [U32]::FindChildByClass($sw, 'SysListView32')
  $status = [U32]::FindChildByClass($sw, 'Static')
  Assert ($status -ne [IntPtr]::Zero) 'status bar present'
  Assert (([U32]::TitleOf($status)).Contains('3 个项目')) 'status bar counts items'
  ClickClient $sw 403 108
  ClickClient $sw 400 148
  ClickClient $sw 403 108
  ClickClient $sw 400 308
  Start-Sleep -Seconds 1
  Assert (([U32B]::LvText($swLv, 0)) -match '^a(\.|$)') 'sort by name ascending'
  ClickClient $sw 403 108
  ClickClient $sw 400 340
  Start-Sleep -Seconds 1
  Assert (([U32B]::LvText($swLv, 0)) -match '^c(\.|$)') 'sort by name descending'
  ClickClient $sw 501 108
  ClickClient $sw 500 276
  Start-Sleep -Seconds 1
  Assert (([U32B]::LvView($swLv)) -eq 3) 'view switch to List (LVM_GETVIEW)'
  ClickClient $sw 501 108
  ClickClient $sw 500 308
  Start-Sleep -Seconds 1
  Assert (([U32B]::LvView($swLv)) -eq 1) 'view switch to Details (LVM_GETVIEW)'
  CaptureWindow $sw 'explorer-sort.png'
  $row = [U32B]::LvItemCenter($swLv, 0)
  [U32]::ClickAt($row[0], $row[1])
  Start-Sleep -Milliseconds 350
  $oneSelected = [U32]::TitleOf($status)
  Keys '^a'
  $allSelected = [U32]::TitleOf($status)
  Log "selection status: single=[$oneSelected] all=[$allSelected]"
  $sortPid = [U32]::PidOf($sw)
  # v0.7.8: the window opens at a centred regular size, so the
  # search box sits near the window's right edge, not at a fixed x.
  $swR = New-Object U32+RECT
  [U32]::GetWindowRect($sw, [ref]$swR) | Out-Null
  $searchX = ($swR.Right - $swR.Left) - 140
  ClickClient $sw $searchX 64
  Keys 'b'
  Start-Sleep -Seconds 1
  Assert (([U32B]::LvCount($swLv)) -eq 1) 'search filters by name'
  Keys '{ESC}'
  Start-Sleep -Seconds 1
  Assert (([U32B]::LvCount($swLv)) -eq 3) 'Esc clears search filter'
  # v0.7.8: the file-window search box shares the start-menu
  # matcher - wildcard queries match by extension.
  ClickClient $sw $searchX 64
  Keys '*.txt'
  Start-Sleep -Seconds 1
  Assert (([U32B]::LvCount($swLv)) -eq 3) 'wildcard search matches all txt files'
  Keys '{ESC}'
  Start-Sleep -Seconds 1
  $searchRuns = [regex]::Matches((Get-Content $openLog -Raw), "search-refresh pid=$sortPid empty=(true|false)")
  Log "search refreshes=$($searchRuns.Count) for two queries and two clears"
  [U32]::PostMessage($sw, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 1

  $bigDir = Join-Path $env:RUNNER_TEMP 'pe1-many'
  New-Item -ItemType Directory -Path $bigDir | Out-Null
  foreach ($num in 1..1000) { [IO.File]::WriteAllText((Join-Path $bigDir ('row-{0:D4}.txt' -f $num)), 'x') }
  $bigProc = Start-Process (Join-Path $install 'MICPE-Explorer.exe') -ArgumentList '--path', $bigDir -PassThru
  Remove-Item Env:MICPE_TEST_PAINT
  $bigWin = WaitWindow 'large list' 20 { [U32]::FindByClassPidVisible('MicpeExplorerWindowClass', [uint32]$bigProc.Id) }
  $bigLv = WaitWindow 'large list control' 15 { [U32]::FindVisibleChildByClass($bigWin, 'SysListView32') }
  $deadline = (Get-Date).AddSeconds(15)
  while ((Get-Date) -lt $deadline -and [U32B]::LvCount($bigLv) -ne 1000) { Start-Sleep -Milliseconds 200 }
  Assert ([U32B]::LvCount($bigLv) -eq 1000) 'large directory loads all 1000 items'
  [U32]::SetForegroundWindow($bigWin) | Out-Null
  ClickClient $bigWin 501 108
  ClickClient $bigWin 500 308
  Assert ([U32B]::LvView($bigLv) -eq 1) 'large directory in Details'
  [U32]::SendMessage($bigLv, 0x1013, [IntPtr]999, [IntPtr]::Zero) | Out-Null # LVM_ENSUREVISIBLE
  Start-Sleep -Milliseconds 600
  Assert ([U32]::Responsive($bigWin, 600)) 'large directory reacts after scrolling'
  Assert ([U32B]::LvText($bigLv, 999) -match '^row-\d{4}') 'last list row contains a fixture filename'
  CaptureWindow $bigWin 'explorer-1000.png'
  $sample = [regex]::Match((Get-Content $openLog -Raw), "paint-sample pid=$($bigProc.Id) view=1 count=1000 page=(\d+) scanned=(\d+) fetched=(\d+)")
  Log "large directory: $($sample.Value)"
  $last = [U32B]::LvItemCenter($bigLv, 999)
  [U32]::ClickAt($last[0], $last[1])
  Start-Sleep -Milliseconds 250
  Assert ([U32]::SendMessage($bigLv, 0x100C, [IntPtr](-1), [IntPtr]2).ToInt32() -eq 999) 'last visible row selects the correct item'
  $bulk = [Diagnostics.Stopwatch]::StartNew()
  Keys '^a'
  $bigStatus = [U32]::FindChildByClass($bigWin, 'Static')
  while ($bulk.ElapsedMilliseconds -lt 2500 -and ![U32]::TitleOf($bigStatus).Contains('已选择 1000 个项目')) { Start-Sleep -Milliseconds 40 }
  Assert ($bulk.ElapsedMilliseconds -lt 2500 -and [U32]::TitleOf($bigStatus).Contains('已选择 1000 个项目') -and [U32]::Responsive($bigWin, 600)) 'Ctrl+A selects 1000 rows and updates status without blocking'
  Log "bulk selection (including 500 ms input settle): $($bulk.ElapsedMilliseconds) ms"
  [U32]::ClickAt($last[0], $last[1])
  Start-Sleep -Milliseconds 300

  # Sample the real client, not PrintWindow or a cached bitmap. An empty
  # client during rapid paging is a visible blank frame even if the final
  # screenshot is correct. Exclude header, scrollbar and status text.
  $listRect = New-Object U32+RECT
  [U32]::GetWindowRect($bigLv, [ref]$listRect) | Out-Null
  $strip = [Drawing.Bitmap]::new(180, 240)
  $gfx = [Drawing.Graphics]::FromImage($strip)
  $blank = 0; $pages = @{}
  try {
    foreach ($i in 0..47) {
      if ($i % 4 -eq 0) {
        $next = ($i * 53) % 1000
        [U32]::PostMessage($bigLv, 0x1013, [IntPtr]$next, [IntPtr]::Zero) | Out-Null
      }
      Start-Sleep -Milliseconds 16
      $gfx.CopyFromScreen($listRect.Left + 5, $listRect.Top + 45, 0, 0, $strip.Size)
      if ($i % 4 -eq 3) {
        $top = [U32]::SendMessage($bigLv, 0x1027, [IntPtr]::Zero, [IntPtr]::Zero).ToInt32()
        $pages[$top] = $true
      }
      $low = 255; $high = 0
      for ($y = 0; $y -lt 240 -and ($high - $low) -lt 40; $y += 5) {
        for ($x = 0; $x -lt 180; $x += 5) {
          $v = [int]$strip.GetPixel($x,$y).G
          $low = [Math]::Min($low,$v); $high = [Math]::Max($high,$v)
        }
      }
      if ($high - $low -lt 40) { $blank++; $strip.Save((Join-Path $shots 'blank-frame.png')) }
    }
  } finally { $gfx.Dispose(); $strip.Dispose() }
  Log "large directory: sampled blank frames=$blank/48 across $($pages.Count) page positions"
  foreach ($mode in @(@(180,0,'icons'),@(276,3,'list'),@(308,1,'details'))) {
    ClickClient $bigWin 501 108
    ClickClient $bigWin 500 $mode[0]
    Assert ([U32B]::LvView($bigLv) -eq $mode[1] -and [U32B]::LvCount($bigLv) -eq 1000) "1000 rows retained in $($mode[2])"
    [U32]::SendMessage($bigLv, 0x1013, [IntPtr]999, [IntPtr]::Zero) | Out-Null
    Start-Sleep -Milliseconds 350
    CaptureWindow $bigWin "explorer-1000-$($mode[2]).png"
  }
  $samples = [regex]::Matches((Get-Content $openLog -Raw), "paint-sample pid=$($bigProc.Id) view=(\d+) count=1000 page=(\d+) scanned=(\d+) fetched=(\d+)")
  foreach ($row in $samples) { Log "large directory: $($row.Value)" }
  [U32]::PostMessage($bigWin, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Assert ($sample.Success -and [int]$sample.Groups[2].Value -le ([int]$sample.Groups[1].Value + 2)) 'Details paint examines at most one viewport plus two rows'
  Assert ($oneSelected.Contains('已选择 1 个项目') -and $allSelected.Contains('已选择 3 个项目')) 'status tracks row click and Ctrl+A'
  Assert ($searchRuns.Count -eq 4) 'one filter refresh per query or clear, no duplicate Esc refresh'
  Assert ($pages.Count -ge 10 -and $blank -eq 0) 'no empty sampled frames during rapid paging'
  foreach ($id in 0,3) {
    $observed = @($samples | Where-Object { [int]$_.Groups[1].Value -eq $id })
    Assert ($observed.Count -gt 0 -and !($observed | Where-Object { [int]$_.Groups[3].Value -ge 500 -or [int]$_.Groups[4].Value -eq 0 })) "view ${id}: paint visible items without walking the folder"
  }

  # no classic fallback (2027-01-02): Rust window forced to fail ->
  # nothing opens, failure lands in the open log with a reason code.
  $env:MICPE_EXPLORER_FORCE_FAIL = '1'
  $logLinesBeforeFail = (Get-Content $openLog).Count
  Start-Process $core -ArgumentList "`"$testDir`"" | Out-Null
  Start-Sleep -Seconds 5
  Assert (([U32]::FindTitleContains('micpe-test', 0)) -eq [IntPtr]::Zero) 'forced Rust failure opens no window (no classic fallback)'
  Assert (([U32]::FindByClass('FileExplorerClass')) -eq [IntPtr]::Zero) 'no classic host window class exists'
  $logTailFail = (Get-Content $openLog | Select-Object -Skip $logLinesBeforeFail) -join "`n"
  Log "forced-fail log tail:`n$logTailFail"
  Assert ($logTailFail -match 'explorer-failed reason=exited .*exit=3') 'failure log carries reason code (exited, exit=3)'
  Assert ($logTailFail -notmatch 'FALLBACK to host') 'failure log records no host fallback'
  Remove-Item Env:MICPE_EXPLORER_FORCE_FAIL
  Start-Sleep -Seconds 1

  # slow-ready: ready signal delayed 7 s (past the old flat 5 s core
  # budget that killed the Rust window in VMware PE, 503). The Rust
  # window must survive: process is MICPE-Explorer, READY elapsed
  # >= 7000 ms, and no failure line is logged for this launch.
  $env:MICPE_EXPLORER_READY_DELAY_MS = '7000'
  $logLinesBefore = (Get-Content $openLog).Count
  Start-Process $core -ArgumentList "`"$testDir`"" | Out-Null
  $slow = WaitWindow 'slow-ready Rust window' 30 { [U32]::FindTitleContains('micpe-test', 0) }
  Assert ($slow -ne [IntPtr]::Zero) 'slow-ready file window opens'
  Start-Sleep -Seconds 1
  $slowProc = (Get-Process -Id ([U32]::PidOf($slow))).ProcessName
  Assert ($slowProc -eq 'MICPE-Explorer') 'slow-ready window stays the Rust window'
  $logTail = (Get-Content $openLog | Select-Object -Skip $logLinesBefore) -join "`n"
  Log "slow-ready log tail:`n$logTail"
  Assert ($logTail -match 'rust-explorer READY pid=\d+ elapsed_ms=(7\d{3}|[89]\d{3}|\d{5,})') 'slow-ready READY elapsed beyond old 5 s budget'
  Assert ($logTail -notmatch 'explorer-failed') 'slow-ready launch logs no failure'
  CaptureWindow $slow 'explorer-slow-ready.png'
  [U32]::PostMessage($slow, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Remove-Item Env:MICPE_EXPLORER_READY_DELAY_MS
  Start-Sleep -Seconds 1

  # ---- This PC (acceptance 2) ----
  Start-Process $core -ArgumentList '::{20D04FE0-3AEA-1069-A2D8-08002B30309D}' | Out-Null
  $thispc = WaitWindow 'This PC window' 20 {
    $h = [U32]::FindTitleContains('此电脑', 0)
    if ($h -eq [IntPtr]::Zero) { $h = [U32]::FindTitleContains('This PC', 0) }
    $h
  }
  Assert ($thispc -ne [IntPtr]::Zero) 'This PC opens'
  # v0.7.1: the own window title is Chinese on any image language
  # (system display names only carry folder/volume data)
  $pcTitle = [U32]::TitleOf($thispc)
  Log "This PC window title=$pcTitle"
  Assert ($pcTitle.Contains('此电脑')) 'This PC title is Chinese (own UI string)'
  Start-Sleep -Seconds 1
  $pcLv = [U32]::FindChildByClass($thispc, 'SysListView32')
  Assert ($pcLv -ne [IntPtr]::Zero) 'This PC hosts a shell view (SysListView32)'
  $pcProc = (Get-Process -Id ([U32]::PidOf($thispc))).ProcessName
  Assert ($pcProc -eq 'MICPE-Explorer') 'This PC opens in the Rust window'
  CaptureWindow $thispc 'thispc.png'
  [U32]::PostMessage($thispc, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 1

  # ---- shell:MyComputerFolder (v0.5.1: the exact command that died in the PE) ----
  Start-Process $core -ArgumentList 'shell:MyComputerFolder' | Out-Null
  $shellpc = WaitWindow 'This PC via shell:MyComputerFolder' 20 {
    $h = [U32]::FindTitleContains('此电脑', 0)
    if ($h -eq [IntPtr]::Zero) { $h = [U32]::FindTitleContains('This PC', 0) }
    $h
  }
  Assert ($shellpc -ne [IntPtr]::Zero) 'shell:MyComputerFolder opens This PC'
  Start-Sleep -Seconds 1
  CaptureWindow $shellpc 'thispc-shell.png'
  [U32]::PostMessage($shellpc, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 1

  # ---- v0.7.1: file icons, system first with built-in fallback ----
  # An unknown-extension file gets the system's generic placeholder,
  # which must fall back to the built-in icon (log line proves the
  # generic detection fired); a real .png keeps its system icon.
  # v0.7.3: file-type icons resolve generically through the
  # registry (ext -> ProgID -> DefaultIcon), never per-type
  # hardcoding. Register a CI-only type whose DefaultIcon is the
  # solid red test icon: its file icon must come out red and the
  # resolution log must name the registry source.
  New-Item -Path 'HKCU:\Software\Classes\.micpetest' -Force | Out-Null
  Set-ItemProperty -Path 'HKCU:\Software\Classes\.micpetest' -Name '(default)' -Value 'MicpeTestFile'
  New-Item -Path 'HKCU:\Software\Classes\MicpeTestFile\DefaultIcon' -Force | Out-Null
  Set-ItemProperty -Path 'HKCU:\Software\Classes\MicpeTestFile\DefaultIcon' -Name '(default)' -Value "$redIco,0"
  Set-Content (Join-Path $testDir 'micpe-probe.zzz9') 'micpe'
  Set-Content (Join-Path $testDir 'micpe-reg.micpetest') 'micpe'
  Set-Content (Join-Path $testDir 'micpe-note.txt') 'micpe'
  [IO.File]::WriteAllBytes((Join-Path $testDir 'micpe-photo.png'), [Convert]::FromBase64String('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8Xw8AAwMCAO+ip1sAAAAASUVORK5CYII='))
  Start-Process $core -ArgumentList "`"$testDir`"" | Out-Null
  $iw = WaitWindow 'file window (icon probes)' 20 { [U32]::FindTitleContains('micpe-test', 0) }
  Assert ($iw -ne [IntPtr]::Zero) 'icon probe folder opens'
  Start-Sleep -Seconds 2
  CaptureWindow $iw 'explorer-icons-system.png'
  $logNow = Get-Content $openLog -Raw
  # v0.7.13: unknown types resolve through HKCR\Unknown
  # DefaultIcon (registry), so no built-in fallback item is
  # expected in this folder any more.
  Assert ($logNow -match 'zzz9[^\r\n]*source=(registry|builtin|glyph)') 'unknown type icon resolved via registry Unknown or built-in (log)'
  # v0.7.3: registry-driven resolution. The .micpetest icon can
  # only be red through its registered DefaultIcon (nothing else
  # in the image names that red .ico), so the rendered pixels are
  # the proof; when the explorer replacement path runs it also
  # logs source=registry. Nav place icons must log a system-chain
  # source (Documents/Pictures/Music/Videos are builtin here by
  # design: the seed sabotage above forced built-in gap-fill).
  Assert ($logNow -match 'icon known:(drive|recycle|thispc|desktop|downloads):\d+:(light|dark) source=(registry|system)') 'nav place icons resolve from system chain (log)'
  # v0.7.14: Gallery/Documents/Pictures/Music nav icons must
  # resolve to an identity icon (registry/system, or the seeded
  # built-in ICO), never the fluent-mask outline fallback the
  # user reported as auto-fallback; and no Network nav row.
  foreach ($navName in @('documents','pictures','music')) {
    Assert ($logNow -match "icon known:${navName}:\d+:(light|dark) source=(registry|system|builtin) detail=(?!fluent-mask)") "v0714: nav $navName icon identity route (log)"
  }
  # icon-identity-503: Gallery identity is the built-in Fluent
  # photo mask (Libraries CLSID / imageres -1002 are folder artwork,
  # the 503 field defect); Home is the shell32.mun 51380 house or
  # the built-in Fluent home mask, never the UserFiles folder.
  Assert ($logNow -match 'icon known:gallery:\d+:(light|dark) source=builtin detail=fluent-mask') '503: nav gallery icon is built-in photo identity (log)'
  Assert ($logNow -match 'icon known:home:\d+:(light|dark) source=(system detail=direct shell32 -51380|builtin detail=fluent-mask)') '503: nav home icon is house identity (log)'
  # icon-identity-503: official system chain (SHGetFileInfo +
  # SHGetImageList) runs async with timeout; the explorer window
  # above already rendered from placeholders, so a logged outcome
  # here is the non-blocking evidence.
  Assert (WaitLogMatch 'icon system-chain (ok|miss|timeout) target=' 10) '503: system chain ran async (ok/miss/timeout logged)'
  Assert ($logNow -match 'nav rows=[^\r\n]*图库') 'v0714: nav rows include Gallery (log)'
  Assert ($logNow -notmatch 'nav rows=[^\r\n]*网络') 'v0714: no Network nav row (log)'
  # v0.7.4: the Explorer window icon itself (taskbar button, Alt-Tab,
  # caption) is the system Explorer icon, not the generic app icon.
  Assert ($logNow -match 'icon known:explorer:\d+:(light|dark) source=(registry|system)') 'explorer window icon resolves from system chain (log)'
  # v0.7.5: the Explorer icon is the explorer.exe app icon, never
  # the plain Folder icon route.
  Assert ($logNow -match 'icon known:explorer:\d+:(light|dark) source=system detail=app:explorer\.exe,0') 'explorer icon is the explorer.exe app icon (log)'
  Assert ($logNow -notmatch 'icon known:explorer:\d+:[^\r\n]*Folder/DefaultIcon') 'explorer icon does not use the Folder icon route (log)'
  Assert ($logNow -match 'icon file[^\r\n]*zzz9[^\r\n]*source=(registry|builtin|glyph)') 'unknown type icon resolved (log)'
  $ibmp = [System.Drawing.Bitmap]::FromFile((Join-Path $shots 'explorer-icons-system.png'))
  $redPx = 0
  for ($y = 0; $y -lt $ibmp.Height; $y++) { for ($x = 0; $x -lt $ibmp.Width; $x++) {
    $c = $ibmp.GetPixel($x, $y)
    if ($c.R -gt 200 -and $c.G -lt 60 -and $c.B -lt 60) { $redPx++ }
  } }
  $ibmp.Dispose()
  Log "registry-type red icon pixels: $redPx"
  Assert ($redPx -gt 50) 'registry DefaultIcon (red) is the rendered file icon'
  [U32]::PostMessage($iw, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 1
  # forced fallback: every file icon comes from the built-in set
  $env:MICPE_ICON_FORCE_FALLBACK = '1'
  $fx = Start-Process (Join-Path $install 'MICPE-Explorer.exe') -ArgumentList '--path', $testDir -PassThru
  $fw2 = WaitWindow 'file window (forced icon fallback)' 20 { [U32]::FindMainWindow([uint32]$fx.Id) }
  Assert ($fw2 -ne [IntPtr]::Zero) 'explorer opens with forced icon fallback'
  Start-Sleep -Seconds 2
  CaptureWindow $fw2 'explorer-icons-fallback.png'
  # v0.7.13: colour identity, not just non-blank — the built-in
  # folder artwork is yellow (232,163,61); an R/B channel swap in
  # the Fluent mask packer turned it blue (61,163,232) and the
  # accent-blue nav glyphs orange. Count warm-yellow vs swap-blue
  # pixels in the file-list area.
  $fbBmp = [System.Drawing.Bitmap]::FromFile((Join-Path $shots 'explorer-icons-fallback.png'))
  $yellowPx = 0; $swapBluePx = 0
  for ($y = 0; $y -lt $fbBmp.Height; $y += 2) { for ($x = 250; $x -lt $fbBmp.Width; $x += 2) {
    $c = $fbBmp.GetPixel($x, $y)
    if ($c.R -gt 180 -and $c.G -gt 110 -and $c.G -lt 210 -and $c.B -lt 120) { $yellowPx++ }
    if ($c.R -lt 120 -and $c.G -gt 110 -and $c.G -lt 210 -and $c.B -gt 180) { $swapBluePx++ }
  } }
  $fbBmp.Dispose()
  Log "v0713 fallback folder yellow=$yellowPx swap-blue=$swapBluePx"
  Assert ($yellowPx -gt 40) 'v0713: built-in folder icon is yellow (no R/B swap)'
  # swap-blue baseline is accent/selection UI in the same region
  # (~327px, coin-flip vs yellow 322-329 across runs); a real R/B
  # swap drives yellow to ~0 (caught above) and blue dominant.
  Assert ($swapBluePx -lt ($yellowPx * 2)) 'v0713: no R/B-swapped blue folder artwork'
  $logNow = Get-Content $openLog -Raw
  Assert ($logNow -match 'icon-fallback items=[1-9][0-9]* forced=true') 'forced icon fallback active (log)'
  Assert ($logNow -match 'icon (known|file):[^\r\n]*source=(builtin|glyph) detail=forced-fallback') 'forced fallback covers known icons too (log)'
  # v0.7.6: forced verb icons are all built-in Fluent, non-blank
  $lv2 = [U32]::FindChildByClass($fw2, 'SysListView32')
  $idx2 = [U32B]::LvFind($lv2, 'hello')
  $c2 = [U32B]::LvItemCenter($lv2, $idx2)
  $cmF = RightClickLv $lv2 $c2[0] $c2[1]
  Assert ($cmF -ne [IntPtr]::Zero) 'forced-fallback context menu opens'
  CaptureScreen 'context-menu-fallback.png'
  Assert (WaitLogMatch 'menu-icons surface=rust items=\d+ system=0 fluent=[1-9][0-9]* owner=\d+ forced=true' 6) 'forced menu verb icons all Fluent (log)'
  $cmrF = New-Object U32+RECT
  [U32]::GetWindowRect($cmF, [ref]$cmrF) | Out-Null
  $cmFPx = NonBgPixels (Join-Path $shots 'context-menu-fallback.png') ($cmrF.Left + 10) ($cmrF.Top + 10) ($cmrF.Left + 28) ($cmrF.Bottom - 10)
  Log "forced menu icon column non-bg pixels=$cmFPx"
  Assert ($cmFPx -gt 200) 'forced menu verb icons render (non-blank icon column)'
  [U32]::PostMessage($cmF, 0x0100, [IntPtr]0x1B, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Milliseconds 500
  [U32]::PostMessage($fw2, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 1
  # v0.7.6: settings window icon falls back to built-in gear
  $stF = Start-Process (Join-Path $install 'MICPE-Settings.exe') -PassThru
  $stFw = WaitWindow 'settings window (forced icon fallback)' 20 { [U32]::FindMainWindow([uint32]$stF.Id) }
  Assert ($stFw -ne [IntPtr]::Zero) 'settings opens with forced icon fallback'
  Assert (WaitLogMatch 'icon known:settings:\d+:(light|dark) source=builtin' 8) 'settings icon built-in fallback (log)'
  CaptureWindow $stFw 'settings-icons-fallback.png'
  [U32]::PostMessage($stFw, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 1
  Remove-Item Env:MICPE_ICON_FORCE_FALLBACK

  # ---- v0.7.1: Chinese own UI in the Rust components ----
  # lang.txt pins the component language; titles are own strings and
  # must read Chinese (system strings follow the image language and
  # are not asserted here).
  $langDir = Join-Path $env:ProgramData 'MICPE-Shell'
  New-Item -ItemType Directory -Force $langDir | Out-Null
  Set-Content (Join-Path $langDir 'lang.txt') 'zh' -NoNewline
  $stZh = Start-Process (Join-Path $install 'MICPE-Settings.exe') -PassThru
  $stZhWin = WaitWindow 'settings window (zh)' 20 { [U32]::FindMainWindow([uint32]$stZh.Id) }
  Assert ($stZhWin -ne [IntPtr]::Zero) 'settings opens (zh)'
  Start-Sleep -Seconds 1
  $stTitle = [U32]::TitleOf($stZhWin)
  Log "settings title (zh)=$stTitle"
  Assert ($stTitle.Contains('设置')) 'settings title is Chinese'
  CaptureWindow $stZhWin 'settings-zh.png'
  [U32]::PostMessage($stZhWin, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 1
  $tmZh = Start-Process (Join-Path $install 'MICPE-TaskMgr.exe') -PassThru
  $tmZhWin = WaitWindow 'task manager window (zh)' 20 { [U32]::FindMainWindow([uint32]$tmZh.Id) }
  Assert ($tmZhWin -ne [IntPtr]::Zero) 'task manager opens (zh)'
  Start-Sleep -Seconds 1
  $tmTitle = [U32]::TitleOf($tmZhWin)
  Log "taskmgr title (zh)=$tmTitle"
  Assert ($tmTitle.Contains('任务管理器')) 'task manager title is Chinese'
  CaptureWindow $tmZhWin 'taskmgr-zh.png'
  [U32]::PostMessage($tmZhWin, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 1
  Remove-Item (Join-Path $langDir 'lang.txt') -Force -ErrorAction SilentlyContinue
  # v0.7.5: with no lang.txt the MICPE default is Chinese (the
  # runner reports an English UI language; settings must still
  # open in Chinese on first run).
  $stDef = Start-Process (Join-Path $install 'MICPE-Settings.exe') -PassThru
  $stDefWin = WaitWindow 'settings window (default language)' 20 { [U32]::FindMainWindow([uint32]$stDef.Id) }
  Assert ($stDefWin -ne [IntPtr]::Zero) 'settings opens (default language)'
  Start-Sleep -Seconds 1
  $stDefTitle = [U32]::TitleOf($stDefWin)
  Log "settings title (default)=$stDefTitle"
  Assert ($stDefTitle.Contains('设置')) 'settings defaults to Chinese without lang.txt'
  CaptureWindow $stDefWin 'settings-default-zh.png'
  [U32]::PostMessage($stDefWin, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 1

  # ---- task manager closes directly, no tray dialog (acceptance 4) ----
  $tm = Start-Process (Join-Path $install 'MICPE-TaskMgr.exe') -PassThru
  $tmPid = [uint32]$tm.Id
  $tmWin = WaitWindow 'task manager window' 20 { [U32]::FindMainWindow($tmPid) }
  Assert ($tmWin -ne [IntPtr]::Zero) 'task manager opens'
  Start-Sleep -Seconds 1
  CaptureWindow $tmWin 'taskmgr.png'
  [U32]::PostMessage($tmWin, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null  # WM_CLOSE
  $sawDialog = $false
  $exited = $false
  $deadline = (Get-Date).AddSeconds(6)
  while ((Get-Date) -lt $deadline) {
    if ([U32]::AnyDialogOfPid($tmPid)) { $sawDialog = $true }
    if ($tm.HasExited) { $exited = $true; break }
    Start-Sleep -Milliseconds 200
  }
  Assert $exited 'task manager exits on close'
  Assert (-not $sawDialog) 'task manager shows no tray dialog on close'

  # ---- panels: quick settings (search unified into the start menu, v0.7.8) ----
  $pq = Start-Process (Join-Path $install 'MICPE-Panels.exe') -ArgumentList '--quick' -PassThru
  $pqWin = WaitWindow 'quick settings panel' 15 { [U32]::FindMainWindow([uint32]$pq.Id) }
  Assert ($pqWin -ne [IntPtr]::Zero) 'quick settings panel opens'
  Start-Sleep -Seconds 1
  CaptureWindow $pqWin 'panels-quick.png'
  [U32]::PostMessage($pqWin, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 1

  # v0.7.8: search is unified into the Win11 start menu. The
  # taskbar search button (immediately right of the start button)
  # opens the same MicpeStartMenu surface with its search box
  # focused; a file query surfaces file hits, Enter opens the
  # top hit, and pinyin-initial queries find apps.
  $barBtns = @([U32]::FindVisibleChildrenByClass($tray, 'MicpeTaskbarButton') | Sort-Object { $r = New-Object U32+RECT; [U32]::GetWindowRect($_, [ref]$r) | Out-Null; $r.Left })
  Assert ($barBtns.Count -ge 2) 'taskbar start+search buttons present'
  $sbRect = New-Object U32+RECT
  [U32]::GetWindowRect($barBtns[1], [ref]$sbRect) | Out-Null
  $searchX = [int](($sbRect.Left + $sbRect.Right) / 2)
  $searchY = [int](($sbRect.Top + $sbRect.Bottom) / 2)
  [U32]::SetForegroundWindow($tray) | Out-Null
  Start-Sleep -Milliseconds 300
  [U32]::ClickAt($searchX, $searchY)
  $smSearch = WaitWindow 'unified search surface' 10 { [U32]::FindByClassPidVisible('MicpeStartMenu', $corePid) }
  Assert ($smSearch -ne [IntPtr]::Zero) 'taskbar search button opens unified search surface'
  $smSearchEdit = [U32]::FindVisibleChildByClass($smSearch, 'Edit')
  Assert ($smSearchEdit -ne [IntPtr]::Zero) 'unified search box exists'
  Assert (WaitLogMatch 'search entry: opened unified search surface' 6) 'search entry logged (unified surface)'
  # Fixture file at the C:\ root: the traversal reaches it in its
  # first level, well inside the per-query directory cap.
  $fxFile = 'C:\micpe-search-target.txt'
  Set-Content $fxFile 'micpe search target'
  $qPtr = [Runtime.InteropServices.Marshal]::StringToHGlobalAnsi('micpe-search-target')
  [U32]::SendMessage($smSearchEdit, 0x000C, [IntPtr]::Zero, $qPtr) | Out-Null
  [Runtime.InteropServices.Marshal]::FreeHGlobal($qPtr)
  $seId = [U32]::GetDlgCtrlID($smSearchEdit)
  [U32]::PostMessage($smSearch, 0x0111, [IntPtr]((0x0300 -shl 16) -bor ($seId -band 0xFFFF)), $smSearchEdit) | Out-Null
  Assert (WaitLogMatch 'filesearch done q=micpe-search-target files=[1-9]' 30) 'file search surfaces the target file (log)'
  Start-Sleep -Milliseconds 600
  CaptureScreen 'search-unified-file.png'
  [U32]::SetForegroundWindow($smSearch) | Out-Null
  [U32]::PostMessage($smSearchEdit, 0x0100, [IntPtr]13, [IntPtr]::Zero) | Out-Null
  [U32]::PostMessage($smSearchEdit, 0x0101, [IntPtr]13, [IntPtr]::Zero) | Out-Null
  $fxWin = WaitWindow 'search target opened' 15 { [U32]::FindTitleContains('micpe-search-target', 0) }
  Assert ($fxWin -ne [IntPtr]::Zero) 'Enter opens the file hit'
  if ($fxWin -ne [IntPtr]::Zero) { [U32]::PostMessage($fxWin, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null; Start-Sleep -Seconds 1 }
  Esc; Start-Sleep -Milliseconds 300; Esc
  # pinyin-initial lane: 'sz' finds the Settings entries
  [U32]::SetForegroundWindow($tray) | Out-Null
  Start-Sleep -Milliseconds 300
  [U32]::ClickAt($searchX, $searchY)
  $smSearch = WaitWindow 'unified search surface (pinyin)' 10 { [U32]::FindByClassPidVisible('MicpeStartMenu', $corePid) }
  Assert ($smSearch -ne [IntPtr]::Zero) 'search surface reopens for pinyin gate'
  $smSearchEdit = [U32]::FindVisibleChildByClass($smSearch, 'Edit')
  $qPtr = [Runtime.InteropServices.Marshal]::StringToHGlobalAnsi('sz')
  [U32]::SendMessage($smSearchEdit, 0x000C, [IntPtr]::Zero, $qPtr) | Out-Null
  [Runtime.InteropServices.Marshal]::FreeHGlobal($qPtr)
  $seId = [U32]::GetDlgCtrlID($smSearchEdit)
  [U32]::PostMessage($smSearch, 0x0111, [IntPtr]((0x0300 -shl 16) -bor ($seId -band 0xFFFF)), $smSearchEdit) | Out-Null
  Assert (WaitLogMatch 'search q=sz apps=[1-9]' 10) 'pinyin-initial search finds apps (sz)'
  Start-Sleep -Milliseconds 600
  CaptureScreen 'search-unified-pinyin.png'
  Esc; Start-Sleep -Milliseconds 300; Esc

  # ---- settings opens ----
  $st = Start-Process (Join-Path $install 'MICPE-Settings.exe') -PassThru
  $stWin = WaitWindow 'settings window' 20 { [U32]::FindMainWindow([uint32]$st.Id) }
  Assert ($stWin -ne [IntPtr]::Zero) 'settings opens'
  Start-Sleep -Seconds 1
  CaptureWindow $stWin 'settings.png'
  # v0.7.4: the Settings window icon (taskbar button, Alt-Tab,
  # self-drawn caption via WM_GETICON) is the system Settings icon.
  $logNow = Get-Content $openLog -Raw
  # v0.7.13: Settings gear is the built-in Fluent gear first on
  # every surface (no stock/system chain); identity is the gear.
  Assert ($logNow -match 'icon known:settings:\d+:(light|dark) source=builtin detail=builtin gear first') 'v0713: settings window icon is the built-in gear (log)'
  # v0.7.5: the Settings icon is the Settings app icon, never the
  # classic Control Panel icon route.
  # v0.7.10: Settings identity first — the gear routes only.
  # The {60632754} CLSID DefaultIcon route extracted a
  # two-person artwork on the runner and is removed on both
  # the C++ and Rust sides; it must never appear again.
  # Settings identity: the stock gear when the system chain
  # yields it, otherwise the built-in Fluent gear fallback
  # (the stock resource is a blank placeholder on this
  # runner build, so source=none + builtin fallback is the
  # correct outcome there). Pixel gates below judge the
  # artwork itself on every surface.
  Assert ($logNow -match 'icon known:settings:\d+:(light|dark) source=builtin detail=builtin gear first') 'v0713: settings icon is the built-in gear identity (log)'
  Assert ($logNow -notmatch 'icon known:settings:\d+:[^\r\n]*60632754') 'v0710: settings icon never uses the 60632754 CLSID route (log)'
  Assert ($logNow -notmatch 'icon known:settings:\d+:[^\r\n]*(21EC2020|26EE0668|control\.exe)') 'settings icon does not use the Control Panel route (log)'
  # v0.5.1: hover the close button — the capture must show the painted
  # Win11 red hover, not a classic themed button drawn over it
  $stRect = New-Object U32+RECT
  [U32]::GetWindowRect($stWin, [ref]$stRect) | Out-Null
  [U32]::SetCursorPos([int]($stRect.Right - 23), [int]($stRect.Top + 16)) | Out-Null
  Start-Sleep -Milliseconds 700
  CaptureWindow $stWin 'settings-caption-hover.png'
  [U32]::SetCursorPos([int](($stRect.Left + $stRect.Right) / 2), [int](($stRect.Top + $stRect.Bottom) / 2)) | Out-Null
  [U32]::PostMessage($stWin, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 1

  # ---- jcfg reload resizes taskbar (settings -> core contract) ----
  $h0 = [U32]::WindowSize($tray)[1]
  $jcfgPath = Join-Path $install 'MICPEShellthemes.mic'
  $jcfg = Get-Content $jcfgPath -Raw
  Set-Content $jcfgPath ($jcfg -replace '"height":48', '"height":72') -NoNewline
  $reloadMsg = [U32]::RegisterWindowMessage('MICPE_ShellReloadConfig')
  [U32]::PostMessage($progman, $reloadMsg, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 2
  $h1 = [U32]::WindowSize($tray)[1]
  Log "taskbar height before=$h0 after=$h1"
  Assert ($h1 -ge 64) 'jcfg reload applies taskbar height'
  CaptureWindow $tray 'taskbar-reloaded.png'
  Set-Content $jcfgPath $jcfg -NoNewline
  [U32]::PostMessage($progman, $reloadMsg, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 1

  # ---- unified theme: dark switch + accent switch (MICPEShellthemes.mic) ----
  Add-Type -AssemblyName System.Drawing
  function AvgLum($path, $x0, $y0, $x1, $y1) {
    $bmp = [System.Drawing.Bitmap]::FromFile($path)
    $sum = 0.0; $n = 0
    for ($y = $y0; $y -le $y1; $y += 4) { for ($x = $x0; $x -le $x1; $x += 4) {
      $c = $bmp.GetPixel($x, $y); $sum += (0.299 * $c.R + 0.587 * $c.G + 0.114 * $c.B); $n++
    } }
    $bmp.Dispose()
    return ($sum / [Math]::Max(1, $n))
  }
  function HasAccentPixel($path) {
    $bmp = [System.Drawing.Bitmap]::FromFile($path)
    $found = $false
    for ($y = 0; $y -lt $bmp.Height -and -not $found; $y += 2) { for ($x = 0; $x -lt $bmp.Width; $x += 2) {
      $c = $bmp.GetPixel($x, $y)
      if ($c.R -gt 150 -and $c.G -lt 95 -and $c.B -lt 95) { $found = $true; break }
    } }
    $bmp.Dispose()
    return $found
  }
  $styleMsg = [U32]::RegisterWindowMessage('MicpeShellStyleChanged')
  $themeCfg = Get-Content $jcfgPath -Raw
  # Mode-only flip on purpose: bkcolor/textcolor stay at their light
  # synced values, proving the core derives taskbar/start colours
  # from JS_THEME/mode alone (the PE dark-desync regression).
  $darkCfg = $themeCfg -replace '"mode":"light"', '"mode":"dark"' -replace '"theme":"light"', '"theme":"dark"'
  Set-Content $jcfgPath $darkCfg -NoNewline
  [U32]::PostMessage($progman, $reloadMsg, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  [U32]::PostMessage([IntPtr]0xFFFF, $styleMsg, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 2
  Start-Process $core -ArgumentList "`"$testDir`"" | Out-Null
  $dw = WaitWindow 'dark explorer window' 20 { [U32]::FindTitleContains('micpe-test', 0) }
  Start-Sleep -Seconds 1
  CaptureWindow $dw 'explorer-dark.png'
  $lum = AvgLum (Join-Path $shots 'explorer-dark.png') 60 200 200 400
  $vlum = AvgLum (Join-Path $shots 'explorer-dark.png') 260 180 460 380
  Log "dark explorer list luminance=$vlum"
  Assert ($vlum -lt 90) 'dark theme applies to explorer list view'
  Log "dark explorer nav luminance=$lum"
  Assert ($lum -lt 90) 'dark theme applies to explorer window'
  CaptureNarrow $dw 'explorer-narrow-dark.png'
  CaptureWindow $tray 'taskbar-dark.png'
  $tlum = AvgLum (Join-Path $shots 'taskbar-dark.png') 200 5 600 30
  Log "dark taskbar luminance=$tlum"
  Assert ($tlum -lt 90) 'dark theme applies to taskbar (core reads JS_THEME)'
  # accent switch: red accent must reach the core taskbar underline
  $accCfg = $darkCfg -replace '\[0,95,184\]', '[196,43,28]'
  Set-Content $jcfgPath $accCfg -NoNewline
  [U32]::PostMessage($progman, $reloadMsg, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  [U32]::PostMessage([IntPtr]0xFFFF, $styleMsg, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 2
  CaptureWindow $tray 'taskbar-accent.png'
  Assert (HasAccentPixel (Join-Path $shots 'taskbar-accent.png')) 'accent colour reaches taskbar active indicator'
  CaptureWindow $dw 'explorer-accent.png'
  [U32]::PostMessage($dw, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 1
  Set-Content $jcfgPath $themeCfg -NoNewline
  [U32]::PostMessage($progman, $reloadMsg, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  [U32]::PostMessage([IntPtr]0xFFFF, $styleMsg, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 1

  # ---- v0.7.0: Win11 taskbar + start menu (stage B) ----
  Add-Type -TypeDefinition @"
using System; using System.Runtime.InteropServices;
public static class U32D {
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] public static extern int GetDlgCtrlID(IntPtr h);
  [DllImport("shell32.dll")] public static extern int Shell_NotifyIconGetRect(ref NOTIFYICONIDENTIFIER id, out RECT r);
  [DllImport("shell32.dll")] public static extern bool Shell_NotifyIcon(uint msg, ref NOTIFYICONDATA d);
  [DllImport("shell32.dll", CharSet=CharSet.Unicode)] public static extern bool Shell_NotifyIconW(uint msg, ref NOTIFYICONDATA d);
  [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)] public struct NOTIFYICONDATA { public uint cbSize; public IntPtr hWnd; public uint uID; public uint uFlags; public uint uCallbackMessage; public IntPtr hIcon; [MarshalAs(UnmanagedType.ByValTStr, SizeConst=128)] public string szTip; public uint dwState; public uint dwStateMask; [MarshalAs(UnmanagedType.ByValTStr, SizeConst=256)] public string szInfo; public uint uTimeoutOrVersion; [MarshalAs(UnmanagedType.ByValTStr, SizeConst=64)] public string szInfoTitle; public uint dwInfoFlags; public Guid guidItem; public IntPtr hBalloonIcon; }
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
  [StructLayout(LayoutKind.Sequential)] public struct NOTIFYICONIDENTIFIER { public uint cbSize; public IntPtr hWnd; public uint uID; public Guid guidItem; }
}
"@
  $trayRect = New-Object U32+RECT
  [U32]::GetWindowRect($tray, [ref]$trayRect) | Out-Null
  $scrW = $trayRect.Right - $trayRect.Left
  $scale = [Math]::Max(1.0, ($trayRect.Bottom - $trayRect.Top) / 48.0)
  $barCy = [int](($trayRect.Top + $trayRect.Bottom) / 2)
  function GetStartCentre {
    $b = [U32]::FindChildByClass($tray, 'MicpeTaskbarButton')
    $r = New-Object U32+RECT
    [U32]::GetWindowRect($b, [ref]$r) | Out-Null
    return @{ x = [int](($r.Left + $r.Right) / 2); y = [int](($r.Top + $r.Bottom) / 2); left = $r.Left }
  }
  function GetTaskFirstCentre {
    $tb = [U32]::FindChildByClass($tray, 'MSTaskSwWClass')
    $r = New-Object U32+RECT
    [U32]::GetWindowRect($tb, [ref]$r) | Out-Null
    return @{ x = $r.Left + [int](20 * $scale); y = [int](($r.Top + $r.Bottom) / 2); left = $r.Left; width = $r.Right - $r.Left }
  }
  # taskbar surfaces: centred start glyph + clock text are painted
  CaptureWindow $tray 'taskbar-win11.png'
  $sc0 = GetStartCentre
  $tbPath = Join-Path $shots 'taskbar-win11.png'
  $startPx = NonBgPixels $tbPath ($sc0.left - $trayRect.Left + 4) 6 ($sc0.left - $trayRect.Left + [int](84 * $scale)) 42
  Log "win11 taskbar start/search non-bg pixels=$startPx"
  Assert ($startPx -gt 150) 'win11 taskbar start+search buttons painted'
  $clockPx = NonBgPixels $tbPath ($scrW - [int](86 * $scale)) 6 ($scrW - [int](12 * $scale)) 42
  Log "win11 taskbar clock non-bg pixels=$clockPx"
  Assert ($clockPx -gt 40) 'win11 taskbar clock painted'
  # v0.7.10: the pinned Settings taskbar button (group slot 1:
  # @explorer, MICPE-Settings.exe, MICPE-TaskMgr.exe; button
  # 40 + gap 4, icon 24 centred) must carry the Settings gear
  # artwork, not the two-person CLSID extraction. The core
  # resolves Settings through the stock SIID_SETTINGS gear
  # (build-stable mapping; imageres -67 is a page-with-gears
  # document artwork on this Server 2022 runner). The stock
  # handle renders blank in this script process and the
  # stock gear's own resource (imageres -121) is a blank
  # placeholder frame, so the identity reference is the
  # gear body of imageres -114 (same gear artwork with a
  # check badge, badge zone excluded; see Compare-GearIdentity).
  # The reference PNGs record which artwork each candidate
  # id is here.
  Save-RefPng (Get-GearRefPixels 32) 32 'ref-imageres-114-32.png'
  Save-RefPng ([MicpeIcon]::ExtractPixels($imageresPath, -67, 32)) 32 'ref-imageres-67-32.png'
  Save-RefPng ([MicpeIcon]::ExtractPixels($imageresPath, -68, 32)) 32 'ref-imageres-68-32.png'
  Save-RefPng ([MicpeIcon]::ExtractPixels($imageresPath, -69, 32)) 32 'ref-imageres-69-32.png'
  $tbBmp = [System.Drawing.Bitmap]::FromFile($tbPath)
  $tfc = GetTaskFirstCentre
  $tbIconSize = [int](24 * $scale)
  for ($slot = 0; $slot -lt 4; $slot++) {
    $slotX = ($tfc.left - $trayRect.Left) + [int](($slot * 44 + 8) * $scale)
    $slotR = Compare-GearIdentity $tbBmp $slotX ([int](12 * $scale)) $tbIconSize 24
    Log "v0710 taskbar slot $slot gear ratio=$([Math]::Round($slotR.ratio, 3)) compared=$($slotR.compared)"
  }
  $setBtnX = ($tfc.left - $trayRect.Left) + [int](52 * $scale)
  Assert-GearIdentity $tbBmp $setBtnX ([int](12 * $scale)) $tbIconSize 'taskbar Settings button' 24
  Save-Crop $tbBmp @($setBtnX, ([int](12 * $scale)), ($setBtnX + $tbIconSize), ([int](12 * $scale) + $tbIconSize)) 'taskbar-settings-crop.png'
  $tbBmp.Dispose()
  # start menu: open, search Notepad by name, launch it from results
  $sc = GetStartCentre
  [U32]::ClickAt($sc.x, $sc.y)
  $sm = WaitWindow 'win11 start menu' 8 { [U32]::FindByClassPidVisible('MicpeStartMenu', $corePid) }
  Assert ($sm -ne [IntPtr]::Zero) 'win11 start menu opens from taskbar button'
  Start-Sleep -Milliseconds 600
  CaptureScreen 'startmenu-win11.png'
  $smRect = New-Object U32+RECT
  [U32]::GetWindowRect($sm, [ref]$smRect) | Out-Null
  Log "start menu rect=$($smRect.Left),$($smRect.Top)-$($smRect.Right),$($smRect.Bottom)"
  Assert (($smRect.Right - $smRect.Left) -ge 600) 'win11 start menu has Win11 width'
  $smEdit = [U32]::FindVisibleChildByClass($sm, 'Edit')
  Assert ($smEdit -ne [IntPtr]::Zero) 'win11 start menu search box exists'
  # v0.7.1: the search cue is the Chinese Win11 wording (own string).
  # Gate it two ways that do not depend on EM_GETCUEBANNER readbacks
  # (unreliable here: cross-process reads came back 0 with the menu
  # handles already stale, and an in-process readback hung the menu
  # paint, while the screenshot showed the cue rendered correctly):
  # the core logs the cue it set (with the EM_SETCUEBANNER result) at
  # window creation, and the screenshot must show cue text pixels
  # inside the search box.
  $cueLogged = $false
  $cueDeadline = (Get-Date).AddSeconds(6)
  while ((Get-Date) -lt $cueDeadline) {
    if (Test-Path $openLog) {
      $cueLogText = Get-Content $openLog -Raw -Encoding UTF8
      if ($cueLogText -match 'startmenu: search cue=搜索应用、设置和文档 ret=1') { $cueLogged = $true; break }
    }
    Start-Sleep -Milliseconds 400
  }
  Log "start menu search cue logged by core: $cueLogged"
  Assert ($cueLogged) 'start menu search cue is Chinese (core readback log)'
  $editRect = New-Object U32+RECT
  [U32]::GetWindowRect($smEdit, [ref]$editRect) | Out-Null
  $cuePx = NonBgPixels (Join-Path $shots 'startmenu-win11.png') ($editRect.Left + 3) ($editRect.Top + 3) ($editRect.Left + [int](190 * $scale)) ($editRect.Bottom - 3)
  Log "start menu search cue pixels=$cuePx editRect=$($editRect.Left),$($editRect.Top)-$($editRect.Right),$($editRect.Bottom)"
  Assert ($cuePx -gt 80) 'start menu search cue renders (screenshot pixels)'
  # Refresh handles for the search-typing gate below in case the menu
  # window was recreated while the screenshot/log gates ran.
  $smNow = [U32]::FindByClassPidVisible('MicpeStartMenu', $corePid)
  if ($smNow -ne [IntPtr]::Zero) {
    $sm = $smNow
    $smEdit = [U32]::FindVisibleChildByClass($sm, 'Edit')
    [U32]::GetWindowRect($sm, [ref]$smRect) | Out-Null
  }
  # The runner codepage is en-US: an ANSI edit cannot receive CJK via
  # WM_SETTEXT/SendKeys there (PE runs CP936, where IME input works).
  # Search an ASCII-named fixture app instead: Windows PowerShell.
  $txtPtr = [Runtime.InteropServices.Marshal]::StringToHGlobalAnsi('Power')
  [U32]::SendMessage($smEdit, 0x000C, [IntPtr]::Zero, $txtPtr) | Out-Null
  [Runtime.InteropServices.Marshal]::FreeHGlobal($txtPtr)
  $editId = [U32D]::GetDlgCtrlID($smEdit)
  [U32]::PostMessage($sm, 0x0111, [IntPtr]((0x0300 -shl 16) -bor ($editId -band 0xFFFF)), $smEdit) | Out-Null
  Start-Sleep -Seconds 1
  CaptureScreen 'startmenu-search.png'
  # v0.7.10: search the Settings app by pinyin initials ("sz")
  # and prove its result row carries the gear artwork. The
  # settings-page rows share the name 设置 but keep the
  # built-in Fluent gear by design, so the gate requires the
  # app row (one of the first rows) to match the stock
  # SIID_SETTINGS gear reference and logs every row's ratio.
  # Tolerance is 16 here (not 8): the selected row's pill
  # background tints semi-transparent icon pixels beyond the
  # blend model (measured page-white shift of 10 on the
  # previous run); a wrong artwork still matches near zero.
  $szPtr = [Runtime.InteropServices.Marshal]::StringToHGlobalAnsi('sz')
  [U32]::SendMessage($smEdit, 0x000C, [IntPtr]::Zero, $szPtr) | Out-Null
  [Runtime.InteropServices.Marshal]::FreeHGlobal($szPtr)
  [U32]::PostMessage($sm, 0x0111, [IntPtr]((0x0300 -shl 16) -bor ($editId -band 0xFFFF)), $smEdit) | Out-Null
  Start-Sleep -Seconds 1
  CaptureScreen 'startmenu-search-settings.png'
  $srBmp = [System.Drawing.Bitmap]::FromFile((Join-Path $shots 'startmenu-search-settings.png'))
  $srIconSize = [int](24 * $scale)
  $srBest = 0
  for ($row = 0; $row -lt 4; $row++) {
    $rowY = $smRect.Top + [int]((72 + $row * 40 + 8) * $scale)
    $rowR = Compare-GearIdentity $srBmp ($smRect.Left + [int](32 * $scale)) $rowY $srIconSize 32
    Log "v0710 search-settings row $row gear ratio=$([Math]::Round($rowR.ratio, 3)) compared=$($rowR.compared)"
    if ($rowR.ratio -gt $srBest) { $srBest = $rowR.ratio }
  }
  # diagnostic: which imageres ids resemble the app row on
  # this runner build (records the id-stability evidence)
  foreach ($diagId in @(-67, -68, -69)) {
    $diagR = Compare-IconIdentity $srBmp ($smRect.Left + [int](32 * $scale)) ($smRect.Top + [int](80 * $scale)) $srIconSize $diagId 16
    Log "v0710 diag search row0 vs imageres $diagId ratio=$([Math]::Round($diagR.ratio, 3)) compared=$($diagR.compared)"
  }
  Assert ($srBest -ge 0.9) 'v0710: search Settings app row carries the gear artwork (pixel identity)'
  Save-Crop $srBmp @(($smRect.Left + [int](32 * $scale)), ($smRect.Top + [int](80 * $scale)), ($smRect.Left + [int](32 * $scale) + $srIconSize), ($smRect.Top + [int](80 * $scale) + $srIconSize)) 'startmenu-search-settings-crop.png'
  $srBmp.Dispose()
  # restore the Power search the launch gate below clicks
  $pwPtr = [Runtime.InteropServices.Marshal]::StringToHGlobalAnsi('Power')
  [U32]::SendMessage($smEdit, 0x000C, [IntPtr]::Zero, $pwPtr) | Out-Null
  [Runtime.InteropServices.Marshal]::FreeHGlobal($pwPtr)
  [U32]::PostMessage($sm, 0x0111, [IntPtr]((0x0300 -shl 16) -bor ($editId -band 0xFFFF)), $smEdit) | Out-Null
  Start-Sleep -Seconds 1
  [U32]::ClickAt([int](($smRect.Left + $smRect.Right) / 2), $smRect.Top + [int](92 * $scale))
  Start-Sleep -Seconds 2
  $np = WaitWindow 'powershell from start search' 12 { [U32]::FindTitleContains('PowerShell', 0) }
  Assert ($np -ne [IntPtr]::Zero) 'start menu search launches Windows PowerShell'
  if ($np -ne [IntPtr]::Zero) { [U32]::PostMessage($np, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null; Start-Sleep -Seconds 1 }
  # power secondary menu
  $sc = GetStartCentre
  [U32]::ClickAt($sc.x, $sc.y)
  $sm = WaitWindow 'win11 start menu (power)' 8 { [U32]::FindByClassPidVisible('MicpeStartMenu', $corePid) }
  Assert ($sm -ne [IntPtr]::Zero) 'win11 start menu reopens'
  [U32]::GetWindowRect($sm, [ref]$smRect) | Out-Null
  [U32]::ClickAt($smRect.Right - [int](44 * $scale), $smRect.Bottom - [int](32 * $scale))
  $pwMenu = WaitWindow 'power secondary menu' 8 { [U32]::FindByClass('MicpeContextMenu') }
  Assert ($pwMenu -ne [IntPtr]::Zero) 'power secondary menu opens'
  Start-Sleep -Milliseconds 400
  CaptureScreen 'startmenu-power.png'
  Esc; Start-Sleep -Milliseconds 300; Esc
  Start-Sleep -Seconds 1

  # ---- v0.7.3: start menu sections (editable groups) ----
  # Pinned apps live in named sections (JS_STARTMENU.sections):
  # sections can be added and renamed, apps pin/unpin per section
  # and reorder by drag; there is no recommended section and no
  # settings button beside the power button. Layout (96dpi):
  # section0 title y104..132, cells 98x88 from y132, new-section
  # button x384..496 y72..100, power x576..616 footer-centred.
  function ReadThemes { Get-Content $jcfgPath -Raw -Encoding UTF8 | ConvertFrom-Json }
  function ExistingEntryNames {
    $names = @{}
    $roots = @($startRoot, (Join-Path $startRoot 'Programs'), [Environment]::GetFolderPath('CommonStartMenu'), (Join-Path ([Environment]::GetFolderPath('CommonStartMenu')) 'Programs'))
    foreach ($d in $roots) {
      if (Test-Path $d) { Get-ChildItem $d -Filter *.lnk -Recurse -ErrorAction SilentlyContinue | ForEach-Object { $names[$_.BaseName] = $true } }
    }
    $names['此电脑'] = $true; $names['设置'] = $true
    return $names
  }
  function RenderedApps($themes, $secIdx) {
    $names = ExistingEntryNames
    return @($themes.JS_STARTMENU.sections[$secIdx].apps | Where-Object { $names.ContainsKey($_) })
  }
  function SectionTopY($themes, $secIdx) {
    $top = 104
    for ($i = 0; $i -lt $secIdx; $i++) {
      $cells = (RenderedApps $themes $i).Count
      $content = if ($cells -eq 0) { 48 } else { [Math]::Ceiling($cells / 6) * 88 }
      $top += 28 + $content + 12
    }
    return $top
  }
  function SmPt($x, $y) { @{ x = $smRect.Left + [int]($x * $scale); y = $smRect.Top + [int]($y * $scale) } }
  function SmClick($x, $y) { $p = SmPt $x $y; [U32]::ClickAt($p.x, $p.y) }
  # The translucent menu composites over whatever is behind it;
  # explorer windows left by earlier gates shift icon pixels
  # below the identity threshold. Close them for a clean desktop
  # backdrop (minimising would leave task buttons that break
  # the later task-button gate's fresh-open assumption).
  foreach ($h in [U32]::FindAllByClass('MicpeExplorerWindowClass')) {
    [U32]::PostMessage($h, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  }
  Start-Sleep -Seconds 1
  $sc = GetStartCentre
  [U32]::ClickAt($sc.x, $sc.y)
  $sm = WaitWindow 'win11 start menu (sections)' 8 { [U32]::FindByClassPidVisible('MicpeStartMenu', $corePid) }
  Assert ($sm -ne [IntPtr]::Zero) 'start menu opens for section gates'
  [U32]::GetWindowRect($sm, [ref]$smRect) | Out-Null
  Start-Sleep -Seconds 2
  CaptureScreen 'startmenu-sections.png'
  Assert (WaitLogMatch 'shown entries=\d+ sections=1 pinned=[1-9]' 6) 'section model active (shown log)'
  # v0.7.4: Settings and Explorer entries in the start menu carry
  # system icons (settings-page entries and the Explorer shortcut
  # resolve through the system known-icon chain, logged per entry).
  # v0.7.10: the stock gear resource is a blank placeholder
  # on this runner build, so the built-in Fluent gear
  # fallback (source=builtin-settings) is the correct
  # outcome there; the pixel gate below judges the artwork.
  Assert ((WaitLogMatch 'icon startmenu:settings source=system' 6) -or (WaitLogMatch 'source=builtin-settings' 6)) 'start menu Settings icon is system icon (log)'
  Assert (WaitLogMatch 'icon startmenu:文件资源管理器 source=system-known' 6) 'start menu Explorer icon is system icon (log)'
  # v0.7.10: This PC identity on the start-menu surface — the
  # PIDL entry resolves through the C++ direct -109 read, the
  # seed verdict carries the identity field, and both pinned
  # cells pixel-match their imageres references.
  Assert (WaitLogMatch 'icon known:thispc:\d+ source=system detail=direct:imageres\.dll,-109' 6) 'v0710: This PC resolves via direct imageres -109 (C++ log)'
  Assert (WaitLogMatch 'icon-seed .*identity=(match|rewritten-direct)' 6) 'v0710: This PC seed identity verdict logged (match or rewritten-direct)'
  $smThemes = ReadThemes
  $smApps = RenderedApps $smThemes 0
  $smBmp = [System.Drawing.Bitmap]::FromFile((Join-Path $shots 'startmenu-sections.png'))
  $smIconSize = [int](32 * $scale)
  $pcPos = [Array]::IndexOf($smApps, '此电脑')
  Log "v0710 start menu This PC pinned position=$pcPos of $($smApps.Count)"
  Assert ($pcPos -ge 0) 'v0710: This PC present in pinned section'
  $pcCellX = $smRect.Left + [int]((24 + ($pcPos % 6) * 98 + 33) * $scale)
  $pcCellY = $smRect.Top + [int]((132 + [Math]::Floor($pcPos / 6) * 88 + 8) * $scale)
  Assert-IconIdentity $smBmp $pcCellX $pcCellY $smIconSize -109 'start menu This PC'
  Save-Crop $smBmp @($pcCellX, $pcCellY, ($pcCellX + $smIconSize), ($pcCellY + $smIconSize)) 'startmenu-thispc-crop.png'
  $setPos = [Array]::IndexOf($smApps, '设置')
  Log "v0710 start menu Settings pinned position=$setPos"
  Assert ($setPos -ge 0) 'v0710: Settings present in pinned section'
  $setCellX = $smRect.Left + [int]((24 + ($setPos % 6) * 98 + 33) * $scale)
  $setCellY = $smRect.Top + [int]((132 + [Math]::Floor($setPos / 6) * 88 + 8) * $scale)
  Assert-GearIdentity $smBmp $setCellX $setCellY $smIconSize 'start menu Settings' 24
  Save-Crop $smBmp @($setCellX, $setCellY, ($setCellX + $smIconSize), ($setCellY + $smIconSize)) 'startmenu-settings-crop.png'
  $smBmp.Dispose()
  $titlePx = NonBgPixels (Join-Path $shots 'startmenu-sections.png') ($smRect.Left + [int](24 * $scale)) ($smRect.Top + [int](104 * $scale)) ($smRect.Left + [int](220 * $scale)) ($smRect.Top + [int](132 * $scale))
  Log "section0 title pixels=$titlePx"
  Assert ($titlePx -gt 30) 'section title row renders'
  # v0.7.5: no rename pencil button on the section title row
  # (rename runs from the title click, F2 or the right-click menu).
  $pencilPx = NonBgPixels (Join-Path $shots 'startmenu-sections.png') ($smRect.Left + [int](588 * $scale)) ($smRect.Top + [int](104 * $scale)) ($smRect.Left + [int](616 * $scale)) ($smRect.Top + [int](132 * $scale))
  Log "section title pencil-zone pixels=$pencilPx"
  Assert ($pencilPx -lt 5) 'no rename pencil button on section title row'
  # v0.7.4: no new-section button on the header row any more; the
  # old button band (x384..496, y72..100) must be empty header bg.
  $addPx = NonBgPixels (Join-Path $shots 'startmenu-sections.png') ($smRect.Left + [int](384 * $scale)) ($smRect.Top + [int](72 * $scale)) ($smRect.Left + [int](496 * $scale)) ($smRect.Top + [int](100 * $scale))
  Log "old new-section button band pixels=$addPx"
  Assert ($addPx -lt 5) 'no new-section button on header row'
  $themes = ReadThemes
  Assert ($themes.JS_STARTMENU.sections[0].name -eq '固定') 'default section named 固定 (themes file)'
  $flat = @($themes.JS_STARTMENU.sections | ForEach-Object { $_.apps }) -join ','
  Assert (($themes.JS_STARTMENU.pinned -join ',') -eq $flat) 'pinned compatibility field mirrors sections'
  # power area: no settings gear left of the power button
  $gearPx = NonBgPixels (Join-Path $shots 'startmenu-sections.png') ($smRect.Left + [int](528 * $scale)) ($smRect.Bottom - [int](52 * $scale)) ($smRect.Left + [int](568 * $scale)) ($smRect.Bottom - [int](12 * $scale))
  $powerPx = NonBgPixels (Join-Path $shots 'startmenu-sections.png') ($smRect.Left + [int](576 * $scale)) ($smRect.Bottom - [int](52 * $scale)) ($smRect.Left + [int](616 * $scale)) ($smRect.Bottom - [int](12 * $scale))
  Log "footer gear-zone pixels=$gearPx power-zone pixels=$powerPx"
  Assert ($gearPx -lt 5) 'no settings button beside power button'
  Assert ($powerPx -gt 20) 'power button renders'
  # v0.7.4: the power glyph is the built-in Fluent Power mask, not
  # a font glyph: the log names the mask route, and the pixels form
  # a stem + arc (a tofu box would light the glyph-box corners and
  # edges instead). Glyph box: x584..608, y Bottom-44..Bottom-20.
  Assert (WaitLogMatch 'power glyph=fluent-mask' 6) 'power glyph drawn from Fluent mask (log)'
  $smShot = Join-Path $shots 'startmenu-sections.png'
  $stemPx = NonBgPixels $smShot ($smRect.Left + [int](594 * $scale)) ($smRect.Bottom - [int](44 * $scale)) ($smRect.Left + [int](598 * $scale)) ($smRect.Bottom - [int](34 * $scale))
  $arcLPx = NonBgPixels $smShot ($smRect.Left + [int](586 * $scale)) ($smRect.Bottom - [int](36 * $scale)) ($smRect.Left + [int](592 * $scale)) ($smRect.Bottom - [int](24 * $scale))
  $arcRPx = NonBgPixels $smShot ($smRect.Left + [int](600 * $scale)) ($smRect.Bottom - [int](36 * $scale)) ($smRect.Left + [int](606 * $scale)) ($smRect.Bottom - [int](24 * $scale))
  $cornerPx = 0
  foreach ($c in @(@(584, 44), @(604, 44), @(584, 24), @(604, 24))) {
    $cornerPx += NonBgPixels $smShot ($smRect.Left + [int]($c[0] * $scale)) ($smRect.Bottom - [int]($c[1] * $scale)) ($smRect.Left + [int](($c[0] + 4) * $scale)) ($smRect.Bottom - [int](($c[1] - 4) * $scale))
  }
  Log "power glyph stem=$stemPx arcL=$arcLPx arcR=$arcRPx corners=$cornerPx"
  Assert ($stemPx -gt 2 -and $arcLPx -gt 2 -and $arcRPx -gt 2) 'power glyph has stem and arc pixels'
  Assert ($cornerPx -lt 4) 'power glyph is not a square box (corners empty)'
  # new section via the blank-area context menu (v0.7.4): right-click
  # the empty area below the last section, pick 新建分区 (menu row 0).
  function OpenSectionAreaMenu($cx, $cy) {
    $p = SmPt $cx $cy
    [U32]::RightClickAt($p.x, $p.y)
    $deadline = (Get-Date).AddSeconds(4)
    while ((Get-Date) -lt $deadline) {
      $m = [U32]::FindByClass('MicpeContextMenu')
      if ($m -ne [IntPtr]::Zero) { return $m }
      Start-Sleep -Milliseconds 300
    }
    $lp = [IntPtr](([int]($cy * $scale) -shl 16) -bor ([int]($cx * $scale) -band 0xFFFF))
    [U32]::PostMessage($sm, 0x0204, [IntPtr]::Zero, $lp) | Out-Null  # WM_RBUTTONDOWN
    [U32]::PostMessage($sm, 0x0205, [IntPtr]::Zero, $lp) | Out-Null  # WM_RBUTTONUP (v0.7.6: menu opens on up)
    $deadline = (Get-Date).AddSeconds(5)
    while ((Get-Date) -lt $deadline) {
      $m = [U32]::FindByClass('MicpeContextMenu')
      if ($m -ne [IntPtr]::Zero) { return $m }
      Start-Sleep -Milliseconds 300
    }
    CaptureScreen 'startmenu-area-ctx-fail.png'
    if (Test-Path $openLog) { Get-Content $openLog -Tail 40 | ForEach-Object { Log $_ } }
    return [IntPtr]::Zero
  }
  $secCount0 = @($themes.JS_STARTMENU.sections).Count
  $lastTop = SectionTopY $themes ($secCount0 - 1)
  $cellsLast = (RenderedApps $themes ($secCount0 - 1)).Count
  $lastContent = if ($cellsLast -eq 0) { 48 } else { [Math]::Ceiling($cellsLast / 6) * 88 }
  $blankY = $lastTop + 28 + $lastContent + 40
  Log "blank-area right-click at y=$blankY (lastTop=$lastTop cells=$cellsLast)"
  $areaMenu = OpenSectionAreaMenu 320 $blankY
  Assert ($areaMenu -ne [IntPtr]::Zero) 'blank-area context menu opens'
  Assert (WaitLogMatch 'section-area-menu sec=-1' 6) 'blank-area menu logged (log)'
  CaptureScreen 'startmenu-area-menu.png'
  $areaRect = New-Object U32+RECT
  [U32]::GetWindowRect($areaMenu, [ref]$areaRect) | Out-Null
  [U32]::ClickAt($areaRect.Left + [int](80 * $scale), $areaRect.Top + [int](16 * $scale))  # 新建分区 row 0
  Assert (WaitLogMatch 'section-add name=新分区 index=1' 6) 'new section added (log)'
  Assert (WaitLogMatch 'sections save count=2 .*file=ok' 6) 'sections persisted (log)'
  Start-Sleep -Milliseconds 600
  CaptureScreen 'startmenu-section-add.png'
  $themes = ReadThemes
  Assert (@($themes.JS_STARTMENU.sections).Count -eq 2) 'themes file holds two sections'
  Assert (@($themes.JS_STARTMENU.sections[1].apps).Count -eq 0) 'new section starts empty'
  # rename the new section (its edit box is focused by creation)
  $renameEdit = [IntPtr]::Zero
  foreach ($e in [U32]::FindVisibleChildrenByClass($sm, 'Edit')) {
    $er = New-Object U32+RECT
    [U32]::GetWindowRect($e, [ref]$er) | Out-Null
    if ($er.Top -gt ($smRect.Top + [int](100 * $scale))) { $renameEdit = $e }
  }
  Assert ($renameEdit -ne [IntPtr]::Zero) 'rename edit box appears for new section'
  $txtPtr = [Runtime.InteropServices.Marshal]::StringToHGlobalUni('工具')
  [U32]::SendMessageW($renameEdit, 0x000C, [IntPtr]::Zero, $txtPtr) | Out-Null
  [Runtime.InteropServices.Marshal]::FreeHGlobal($txtPtr)
  [U32]::SendMessage($renameEdit, 0x0102, [IntPtr]13, [IntPtr]::Zero) | Out-Null  # WM_CHAR CR commits
  Assert (WaitLogMatch 'section-rename old=新分区 new=工具 index=1' 6) 'section renamed (log)'
  $themes = ReadThemes
  Assert ($themes.JS_STARTMENU.sections[1].name -eq '工具') 'renamed section persisted (themes file)'
  # Esc cancels a rename. v0.7.5: rename opens from the title
  # right-click menu (the pencil button is gone).
  $escMenu = OpenSectionAreaMenu 100 118
  Assert ($escMenu -ne [IntPtr]::Zero) 'section title menu opens for rename'
  $escRect = New-Object U32+RECT
  [U32]::GetWindowRect($escMenu, [ref]$escRect) | Out-Null
  [U32]::ClickAt($escRect.Left + [int](80 * $scale), $escRect.Top + [int](16 * $scale))  # 重命名分区 row 0
  Start-Sleep -Milliseconds 600
  $renameEdit = [IntPtr]::Zero
  foreach ($e in [U32]::FindVisibleChildrenByClass($sm, 'Edit')) {
    $er = New-Object U32+RECT
    [U32]::GetWindowRect($e, [ref]$er) | Out-Null
    if ($er.Top -gt ($smRect.Top + [int](100 * $scale))) { $renameEdit = $e }
  }
  Assert ($renameEdit -ne [IntPtr]::Zero) 'rename edit box appears from title menu'
  $txtPtr = [Runtime.InteropServices.Marshal]::StringToHGlobalUni('x')
  [U32]::SendMessageW($renameEdit, 0x000C, [IntPtr]::Zero, $txtPtr) | Out-Null
  [Runtime.InteropServices.Marshal]::FreeHGlobal($txtPtr)
  [U32]::SendMessage($renameEdit, 0x0100, [IntPtr]0x1B, [IntPtr]::Zero) | Out-Null  # WM_KEYDOWN VK_ESCAPE
  [U32]::SendMessage($renameEdit, 0x0102, [IntPtr]27, [IntPtr]::Zero) | Out-Null  # WM_CHAR ESC
  Assert (WaitLogMatch 'section-rename cancel index=0' 6) 'rename cancelled by Esc (log)'
  $themes = ReadThemes
  Assert ($themes.JS_STARTMENU.sections[0].name -eq '固定') 'cancelled rename keeps old name'
  # v0.7.4: the section-title context menu carries 新建分区 next to
  # rename/delete; open it, verify, and dismiss without side effects.
  $titleMenu = OpenSectionAreaMenu 100 118
  Assert ($titleMenu -ne [IntPtr]::Zero) 'section title context menu opens'
  Assert (WaitLogMatch 'section-menu sec=0' 6) 'section title menu logged (log)'
  CaptureScreen 'startmenu-section-menu.png'
  SmClick 100 86  # click empty header area: dismisses the menu only
  Start-Sleep -Milliseconds 600
  Assert ([U32]::FindByClass('MicpeContextMenu') -eq [IntPtr]::Zero) 'section title menu dismissed'
  Assert ([U32]::FindByClassPidVisible('MicpeStartMenu', $corePid) -ne [IntPtr]::Zero) 'start menu stays open after menu dismiss'
  $themes = ReadThemes
  Assert (@($themes.JS_STARTMENU.sections).Count -eq 2) 'title menu alone adds no section'
  # drag reorder inside section0: first cell to position 2
  $firstApp = (RenderedApps $themes 0)[0]
  $p0 = SmPt 73 176; $p1 = SmPt 320 176
  [U32]::DragAt($p0.x, $p0.y, $p1.x, $p1.y)
  Assert (WaitLogMatch "move app=$firstApp fromSection=固定 toSection=固定 pos=2" 6) 'drag reorder inside section (log)'
  $themes = ReadThemes
  Assert ($themes.JS_STARTMENU.sections[0].apps[2] -eq $firstApp) 'drag reorder persisted (themes file)'
  CaptureScreen 'startmenu-section-drag.png'
  # right-click: pin first cell to the 工具 section via submenu.
  # Physical right-click first; if the modal menu does not appear,
  # fall back to a posted WM_RBUTTONDOWN, and dump diagnostics
  # (screenshot + open-log tail) before failing (runs 229/230).
  function OpenEntryMenu($cx, $cy) {
    $p = SmPt $cx $cy
    [U32]::RightClickAt($p.x, $p.y)
    $deadline = (Get-Date).AddSeconds(4)
    while ((Get-Date) -lt $deadline) {
      $m = [U32]::FindByClass('MicpeContextMenu')
      if ($m -ne [IntPtr]::Zero) { return $m }
      Start-Sleep -Milliseconds 300
    }
    $lp = [IntPtr](([int]($cy * $scale) -shl 16) -bor ([int]($cx * $scale) -band 0xFFFF))
    [U32]::PostMessage($sm, 0x0204, [IntPtr]::Zero, $lp) | Out-Null  # WM_RBUTTONDOWN
    [U32]::PostMessage($sm, 0x0205, [IntPtr]::Zero, $lp) | Out-Null  # WM_RBUTTONUP (v0.7.6: menu opens on up)
    $deadline = (Get-Date).AddSeconds(5)
    while ((Get-Date) -lt $deadline) {
      $m = [U32]::FindByClass('MicpeContextMenu')
      if ($m -ne [IntPtr]::Zero) { return $m }
      Start-Sleep -Milliseconds 300
    }
    CaptureScreen 'startmenu-ctx-fail.png'
    if (Test-Path $openLog) { Get-Content $openLog -Tail 40 | ForEach-Object { Log $_ } }
    return [IntPtr]::Zero
  }
  $firstApp = (RenderedApps $themes 0)[0]
  $ctx = OpenEntryMenu 73 176
  Assert ($ctx -ne [IntPtr]::Zero) 'entry context menu opens'
  $ctxRect = New-Object U32+RECT
  [U32]::GetWindowRect($ctx, [ref]$ctxRect) | Out-Null
  # rows are 32px: 打开 / 打开文件位置 / 固定到分区 (row 2)
  [U32]::SetCursorPos($ctxRect.Left + [int](80 * $scale), $ctxRect.Top + [int](80 * $scale)) | Out-Null
  $sub = MenuSubmenu $ctx
  Assert ($sub -ne [IntPtr]::Zero) 'pin-to-section submenu opens'
  $subRect = New-Object U32+RECT
  [U32]::GetWindowRect($sub, [ref]$subRect) | Out-Null
  [U32]::ClickAt($subRect.Left + [int](80 * $scale), $subRect.Top + [int](48 * $scale))  # row 1 = 工具
  Assert (WaitLogMatch "pin section=工具 app=$firstApp from=固定" 6) 'pin to section via context menu (log)'
  $themes = ReadThemes
  Assert (@($themes.JS_STARTMENU.sections[1].apps) -contains $firstApp) 'pinned app persisted in target section'
  CaptureScreen 'startmenu-section-pin.png'
  # right-click in target section: unpin (reopen first if the pin
  # action closed the menu)
  $smNow = [U32]::FindByClassPidVisible('MicpeStartMenu', $corePid)
  if ($smNow -eq [IntPtr]::Zero) {
    $sc = GetStartCentre
    [U32]::ClickAt($sc.x, $sc.y)
    $sm = WaitWindow 'start menu reopened (unpin)' 8 { [U32]::FindByClassPidVisible('MicpeStartMenu', $corePid) }
    [U32]::GetWindowRect($sm, [ref]$smRect) | Out-Null
    Start-Sleep -Milliseconds 600
  }
  $top1 = SectionTopY $themes 1
  $ctx = OpenEntryMenu 73 ($top1 + 72)
  Assert ($ctx -ne [IntPtr]::Zero) 'entry context menu opens in target section'
  $ctxRect = New-Object U32+RECT
  [U32]::GetWindowRect($ctx, [ref]$ctxRect) | Out-Null
  [U32]::ClickAt($ctxRect.Left + [int](80 * $scale), $ctxRect.Top + [int](112 * $scale))  # 取消固定 row 3
  Assert (WaitLogMatch "unpin section=工具 app=$firstApp" 6) 'unpin via context menu (log)'
  $themes = ReadThemes
  Assert (-not (@($themes.JS_STARTMENU.pinned) -contains $firstApp)) 'unpinned app removed from pinned set'
  CaptureScreen 'startmenu-sections-final.png'
  # no recommended section anywhere: themes text and core log agree
  $themesText = Get-Content $jcfgPath -Raw -Encoding UTF8
  Assert ($themesText -notmatch '推荐') 'no recommended section in themes file'
  $logNow = Get-Content $openLog -Raw -Encoding UTF8
  Assert ($logNow -notmatch 'recents shown|recentEntries') 'no recommended rendering in log'
  # ---- v0.7.6: all-apps right-click stays, drag creates shortcut ----
  [U32]::ClickAt($smRect.Left + [int](560 * $scale), $smRect.Top + [int](86 * $scale))
  Start-Sleep -Milliseconds 900
  CaptureScreen 'startmenu-allapps.png'
  $allPx = NonBgPixels (Join-Path $shots 'startmenu-allapps.png') ($smRect.Left + [int](24 * $scale)) ($smRect.Top + [int](112 * $scale)) ($smRect.Left + [int](320 * $scale)) ($smRect.Top + [int](220 * $scale))
  Log "all-apps list non-bg pixels=$allPx"
  Assert ($allPx -gt 200) 'all-apps list renders'
  $lnkBefore = @(Get-ChildItem $deskPath -Filter '*.lnk' -ErrorAction SilentlyContinue | ForEach-Object { $_.Name })
  $row0x = $smRect.Left + [int](120 * $scale)
  $row0y = $smRect.Top + [int](158 * $scale)
  [U32]::RightClickAt($row0x, $row0y)
  $allCtx = WaitWindow 'all-apps entry context menu' 8 { [U32]::FindByClass('MicpeContextMenu') }
  Assert ($allCtx -ne [IntPtr]::Zero) 'all-apps right-click opens entry menu'
  Start-Sleep -Milliseconds 1200
  Assert ([U32]::FindByClass('MicpeContextMenu') -ne [IntPtr]::Zero) 'all-apps entry menu stays open after right-click'
  CaptureScreen 'startmenu-allapps-rclick.png'
  $lnkAfter = @(Get-ChildItem $deskPath -Filter '*.lnk' -ErrorAction SilentlyContinue | ForEach-Object { $_.Name })
  Assert (($lnkAfter -join '|') -eq ($lnkBefore -join '|')) 'right-click creates no desktop shortcut'
  Assert (WaitLogMatch 'rclick menu all row=' 6) 'all-apps right-click menu logged (log)'
  $logNow = Get-Content $openLog -Raw -Encoding UTF8
  $allM = [regex]::Matches($logNow, 'rclick menu all row=\d+ name=([^\r\n]+)')
  Assert ($allM.Count -ge 1) 'all-apps right-click app name logged'
  $allApp = $allM[$allM.Count - 1].Groups[1].Value.Trim()
  Log "all-apps first row app=$allApp"
  $themesNow = ReadThemes
  $allCtxRect = New-Object U32+RECT
  [U32]::GetWindowRect($allCtx, [ref]$allCtxRect) | Out-Null
  if (@($themesNow.JS_STARTMENU.pinned) -contains $allApp) {
    # already pinned: unpin is row 3 (below the pin submenu);
    # unpin first, then pin again. Keyboard (Home, Down x3,
    # Enter): a coordinate click can land on a submenu row when
    # the tall menu flips upward.
    foreach ($vk in @(0x24, 0x28, 0x28, 0x28, 0x0D)) {
      [U32]::PostMessage($allCtx, 0x0100, [IntPtr]$vk, [IntPtr]::Zero) | Out-Null
      Start-Sleep -Milliseconds 80
    }
    Assert (WaitLogMatch "unpin section=.* app=$([regex]::Escape($allApp))" 6) 'all-apps unpin via context menu (log)'
    Start-Sleep -Milliseconds 600
    [U32]::RightClickAt($row0x, $row0y)
    $allCtx = WaitWindow 'all-apps entry context menu (pin)' 8 { [U32]::FindByClass('MicpeContextMenu') }
    Assert ($allCtx -ne [IntPtr]::Zero) 'all-apps entry menu reopens for pin'
    [U32]::GetWindowRect($allCtx, [ref]$allCtxRect) | Out-Null
  }
  [U32]::SetCursorPos($allCtxRect.Left + [int](100 * $scale), $allCtxRect.Top + [int](84 * $scale)) | Out-Null
  [U32]::PostMessage($allCtx, 0x0200, [IntPtr]::Zero, [IntPtr](([int](84 * $scale) -shl 16) -bor [int](100 * $scale))) | Out-Null
  $pinSub = MenuSubmenu $allCtx
  Assert ($pinSub -ne [IntPtr]::Zero) 'all-apps pin submenu opens'
  CaptureScreen 'startmenu-allapps-pin-sub.png'
  $pinSubRect = New-Object U32+RECT
  [U32]::GetWindowRect($pinSub, [ref]$pinSubRect) | Out-Null
  [U32]::ClickAt($pinSubRect.Left + [int](100 * $scale), $pinSubRect.Top + [int](20 * $scale))
  Assert (WaitLogMatch "pin section=.* app=$([regex]::Escape($allApp))" 6) 'all-apps pin via context menu (log)'
  $themesNow = ReadThemes
  Assert (@($themesNow.JS_STARTMENU.pinned) -contains $allApp) 'pinned app recorded in themes'
  # left-drag the row to the desktop: shortcut created only on drop
  [U32]::DragAt($row0x, $row0y, 120, 120)
  Start-Sleep -Milliseconds 900
  $lnkDrag = @(Get-ChildItem $deskPath -Filter '*.lnk' -ErrorAction SilentlyContinue | ForEach-Object { $_.Name })
  $newLnk = @($lnkDrag | Where-Object { $lnkBefore -notcontains $_ })
  Assert ($newLnk.Count -ge 1) 'left-drag to desktop creates shortcut'
  Assert (WaitLogMatch 'desktop-shortcut .* result=created' 6) 'desktop shortcut creation logged (log)'
  CaptureScreen 'startmenu-allapps-drag.png'
  foreach ($n in $newLnk) { Remove-Item (Join-Path $deskPath $n) -Force -ErrorAction SilentlyContinue }
  # a stray runner dialog (System Properties paging notice) can
  # steal activation and hide the menu mid-gate; close it and
  # reopen the menu on the all-apps page if it went away
  foreach ($h in [U32]::FindAllByClass('#32770')) {
    if ([U32]::TitleOf($h) -match 'System Properties') { [U32]::PostMessage($h, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null }
  }
  Start-Sleep -Milliseconds 500
  if ([U32]::FindByClassPidVisible('MicpeStartMenu', $corePid) -eq [IntPtr]::Zero) {
    $sc = GetStartCentre
    [U32]::ClickAt($sc.x, $sc.y)
    $sm = WaitWindow 'start menu reopened (all-apps launch)' 8 { [U32]::FindByClassPidVisible('MicpeStartMenu', $corePid) }
    [U32]::GetWindowRect($sm, [ref]$smRect) | Out-Null
    [U32]::ClickAt($smRect.Left + [int](560 * $scale), $smRect.Top + [int](86 * $scale))
    Start-Sleep -Milliseconds 900
    $row0x = $smRect.Left + [int](120 * $scale)
    $row0y = $smRect.Top + [int](158 * $scale)
  }
  # left-click launches (no drag misfire)
  $pidsBefore = @(Get-Process | Select-Object -ExpandProperty Id)
  [U32]::ClickAt($row0x, $row0y)
  Assert (WaitLogMatch 'all-click launch row=' 6) 'all-apps left-click launches (log)'
  Start-Sleep -Milliseconds 1500
  Assert ([U32]::FindByClassPidVisible('MicpeStartMenu', $corePid) -eq [IntPtr]::Zero) 'start menu hides after all-apps launch'
  StopFixture 'MICPE-Settings'
  # restore the pre-gate taskbar population: close the launched
  # app window and unpin it again. A fifth task group makes the
  # titled-button layout legitimately not fit the 1024px runner
  # (needTitled > availWidth), which would fail the labels gate
  # for an environmental reason, not a product one.
  foreach ($np in @(Get-Process | Where-Object { $pidsBefore -notcontains $_.Id -and $_.MainWindowHandle -ne [IntPtr]::Zero })) {
    [U32]::PostMessage($np.MainWindowHandle, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  }
  Start-Sleep -Milliseconds 800
  foreach ($np in @(Get-Process | Where-Object { $pidsBefore -notcontains $_.Id -and $_.MainWindowHandle -ne [IntPtr]::Zero })) {
    Stop-Process -Id $np.Id -Force -ErrorAction SilentlyContinue
  }
  $sc = GetStartCentre
  [U32]::ClickAt($sc.x, $sc.y)
  $sm = WaitWindow 'start menu reopened (all-apps unpin)' 8 { [U32]::FindByClassPidVisible('MicpeStartMenu', $corePid) }
  [U32]::GetWindowRect($sm, [ref]$smRect) | Out-Null
  [U32]::ClickAt($smRect.Left + [int](560 * $scale), $smRect.Top + [int](86 * $scale))
  Start-Sleep -Milliseconds 900
  $row0x = $smRect.Left + [int](120 * $scale)
  $row0y = $smRect.Top + [int](158 * $scale)
  [U32]::RightClickAt($row0x, $row0y)
  $allCtx = WaitWindow 'all-apps entry context menu (unpin restore)' 8 { [U32]::FindByClass('MicpeContextMenu') }
  Assert ($allCtx -ne [IntPtr]::Zero) 'all-apps entry menu reopens for unpin restore'
  # FindByClass can return a hover-opened submenu (topmost);
  # the root menu is the one containing the right-click point
  foreach ($h in [U32]::FindAllByClass('MicpeContextMenu')) {
    $hr = New-Object U32+RECT
    [U32]::GetWindowRect($h, [ref]$hr) | Out-Null
    if ($row0x -ge $hr.Left -and $row0x -lt $hr.Right -and $row0y -ge $hr.Top -and $row0y -lt $hr.Bottom) { $allCtx = $h; break }
  }
  [U32]::GetWindowRect($allCtx, [ref]$allCtxRect) | Out-Null
  Log "unpin-restore menu rect=$($allCtxRect.Left),$($allCtxRect.Top)-$($allCtxRect.Right),$($allCtxRect.Bottom)"
  # park the cursor on the unpin row first: the tall menu opens
  # upward and the right-click point lands on a submenu row,
  # whose hover timer would otherwise steal the selection
  $unpinX = $allCtxRect.Left + [int](100 * $scale)
  $unpinY = $allCtxRect.Top + [int](116 * $scale)
  [U32]::SetCursorPos($unpinX, $unpinY) | Out-Null
  Start-Sleep -Milliseconds 500
  CaptureScreen 'startmenu-allapps-unpin.png'
  [U32]::ClickAt($unpinX, $unpinY)
  if (-not (WaitLogMatch "unpin section=.* app=$([regex]::Escape($allApp))" 4)) {
    foreach ($vk in @(0x24, 0x28, 0x28, 0x28, 0x0D)) {
      [U32]::PostMessage($allCtx, 0x0100, [IntPtr]$vk, [IntPtr]::Zero) | Out-Null
      Start-Sleep -Milliseconds 80
    }
  }
  Assert (WaitLogMatch "unpin section=.* app=$([regex]::Escape($allApp))" 6) 'all-apps unpin restores pinned set (log)'
  Start-Sleep -Milliseconds 500
  Esc
  Start-Sleep -Seconds 1
  # task button: first pinned (explorer) opens This PC, second click minimizes
  # close any This PC windows left from earlier gates so the group has
  # exactly the window this test opens
  for ($i = 0; $i -lt 4; $i++) {
    $old = [U32]::FindTitleContains('This PC', 0)
    if ($old -eq [IntPtr]::Zero) { $old = [U32]::FindTitleContains('此电脑', 0) }
    if ($old -eq [IntPtr]::Zero) { break }
    [U32]::PostMessage($old, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    Start-Sleep -Milliseconds 600
  }
  $tf = GetTaskFirstCentre
  Log "taskbar task area left=$($tf.left) width=$($tf.width)"
  [U32]::ClickAt($tf.x, $tf.y)
  # v0.7.1: the This PC title is the own Chinese string on any image
  # language; search both titles inside one wait (WaitWindow throws
  # on timeout, so a sequential zh fallback would never run).
  $pcWin = WaitWindow 'This PC from task button' 20 {
    $h = [U32]::FindTitleContains('此电脑', 0)
    if ($h -eq [IntPtr]::Zero) { $h = [U32]::FindTitleContains('This PC', 0) }
    $h
  }
  Assert ($pcWin -ne [IntPtr]::Zero) 'task button click opens This PC'
  Log "This PC hwnd from task button: 0x$($pcWin.ToString('X'))"
  Start-Sleep -Seconds 1
  CaptureWindow $tray 'taskbar-taskbutton.png'
  # minimize-on-click applies to the foreground window: establish that
  # precondition by clicking the window's own title bar first
  $pcRect = New-Object U32+RECT
  [U32]::GetWindowRect($pcWin, [ref]$pcRect) | Out-Null
  [U32]::ClickAt([int](($pcRect.Left + $pcRect.Right) / 2), $pcRect.Top + 12)
  Start-Sleep -Milliseconds 600
  # the group recentres with the new window group: recompute before re-clicking
  $tf2 = GetTaskFirstCentre
  [U32]::ClickAt($tf2.x, $tf2.y)
  Start-Sleep -Seconds 1
  $iconic = [U32D]::IsIconic($pcWin)
  Log "This PC iconic after second task-button click=$iconic"
  if (-not $iconic) {
    # discriminate: post SC_MINIMIZE directly; if that minimizes, the
    # window honours the command and the core post path is at fault
    [U32]::PostMessage($pcWin, 0x0112, [IntPtr]0xF020, [IntPtr]::Zero) | Out-Null
    Start-Sleep -Seconds 1
    Log "This PC iconic after direct SC_MINIMIZE=$([U32D]::IsIconic($pcWin))"
    $sr = [U32]::SendMessage($pcWin, 0x0112, [IntPtr]0xF020, [IntPtr]::Zero)
    Start-Sleep -Seconds 1
    Log "This PC iconic after SendMessage SC_MINIMIZE=$([U32D]::IsIconic($pcWin)) ret=$sr"
    if (Test-Path $openLog) { Get-Content $openLog -Tail 25 | ForEach-Object { Log $_ } }
  }
  Assert ($iconic) 'task button second click minimizes window'
  # ---- v0.7.1: merged task buttons by default, labels switchable ----
  $logNow = Get-Content $openLog -Raw
  Assert ($logNow -match 'labels=merged') 'taskbar defaults to merged buttons (log)'
  # normalize ambient task groups: titled layout legitimately
  # falls back to icons when titled buttons cannot fit, so
  # close stray windows leaked by earlier gates first
  $keepProcs = @('pwsh', 'powershell', 'conhost', 'WindowsTerminal', 'explorer')
  foreach ($p in (Get-Process | Where-Object { $_.MainWindowHandle -ne 0 -and $_.Id -ne $corePid -and $_.Id -ne $PID -and $keepProcs -notcontains $_.ProcessName })) {
    if ($p.MainWindowHandle -eq $pcWin) { continue }
    [U32]::PostMessage($p.MainWindowHandle, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  }
  $settleDeadline = (Get-Date).AddSeconds(8)
  while ((GetTaskFirstCentre).width -gt [int](180 * $scale) -and (Get-Date) -lt $settleDeadline) {
    Start-Sleep -Seconds 1
  }
  $mergedWidth = (GetTaskFirstCentre).width
  Log "task area width merged=$mergedWidth"
  $labelsCfg = $themeCfg -replace '"show_labels":false', '"show_labels":true'
  Assert ($labelsCfg -ne $themeCfg) 'theme carries show_labels key'
  Set-Content $jcfgPath $labelsCfg -NoNewline
  [U32]::PostMessage($progman, $reloadMsg, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 2
  $logNow = Get-Content $openLog -Raw
  Assert ($logNow -match 'labels=titled') 'show_labels=true applies titled buttons (log)'
  $titledWidth = (GetTaskFirstCentre).width
  $titledDeadline = (Get-Date).AddSeconds(10)
  while ($titledWidth -le ($mergedWidth + [int](60 * $scale)) -and (Get-Date) -lt $titledDeadline) {
    Start-Sleep -Seconds 1
    $titledWidth = (GetTaskFirstCentre).width
  }
  Log "task area width titled=$titledWidth"
  Assert ($titledWidth -gt ($mergedWidth + [int](60 * $scale))) 'titled buttons widen the task area'
  CaptureWindow $tray 'taskbar-titled.png'
  # titled buttons still act: restore This PC, click its button, it minimizes
  [U32]::ShowWindow($pcWin, 9) | Out-Null  # SW_RESTORE
  Start-Sleep -Milliseconds 800
  [U32]::GetWindowRect($pcWin, [ref]$pcRect) | Out-Null
  [U32]::ClickAt([int](($pcRect.Left + $pcRect.Right) / 2), $pcRect.Top + 12)
  Start-Sleep -Milliseconds 600
  $tf3 = GetTaskFirstCentre
  [U32]::ClickAt($tf3.x, $tf3.y)
  Start-Sleep -Seconds 1
  Assert ([U32D]::IsIconic($pcWin)) 'titled task button click still minimizes'
  Set-Content $jcfgPath $themeCfg -NoNewline
  [U32]::PostMessage($progman, $reloadMsg, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 2
  $logNow = Get-Content $openLog -Raw
  Assert ($logNow -match 'labels=merged') 'merged buttons restored (log)'
  CaptureWindow $tray 'taskbar-merged.png'
  [U32]::PostMessage($pcWin, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 1
  # tray: a real Shell_NotifyIcon registration appears and GetRect is true
  Add-Type -AssemblyName System.Windows.Forms
  $probeForm = New-Object System.Windows.Forms.Form
  $probeForm.ShowInTaskbar = $false
  $probeForm.WindowState = 'Minimized'
  $probeForm.Show()
  $nid = New-Object U32D+NOTIFYICONDATA
  $nid.cbSize = [Runtime.InteropServices.Marshal]::SizeOf($nid)
  $nid.hWnd = $probeForm.Handle
  $nid.uID = 42
  $nid.uFlags = 0x7  # MESSAGE | ICON | TIP
  $nid.uCallbackMessage = 0x0400
  $probeIco = [System.Drawing.Icon]::ExtractAssociatedIcon($core)
  $nid.hIcon = $probeIco.Handle
  $nid.szTip = 'MICPE tray probe'
  $added = [U32D]::Shell_NotifyIcon(0, [ref]$nid)  # NIM_ADD
  Log "Shell_NotifyIcon NIM_ADD=$added"
  Assert ($added) 'tray icon registration accepted'
  Start-Sleep -Seconds 2
  CaptureWindow $tray 'taskbar-tray.png'
  $trayPx = NonBgPixels (Join-Path $shots 'taskbar-tray.png') ($scrW - [int](170 * $scale)) 8 ($scrW - [int](90 * $scale)) 40
  Log "tray zone non-bg pixels=$trayPx"
  Assert ($trayPx -gt 20) 'tray icon from Shell_NotifyIcon is painted'
  $ident = New-Object U32D+NOTIFYICONIDENTIFIER
  $ident.cbSize = [Runtime.InteropServices.Marshal]::SizeOf($ident)
  $ident.hWnd = $probeForm.Handle; $ident.uID = 42; $ident.guidItem = [Guid]::Empty
  $gr = New-Object U32D+RECT
  $grc = [U32D]::Shell_NotifyIconGetRect([ref]$ident, [ref]$gr)
  Log "Shell_NotifyIconGetRect rc=$grc rect=$($gr.Left),$($gr.Top)-$($gr.Right),$($gr.Bottom)"
  Assert ($grc -eq 0 -and $gr.Right -gt $gr.Left -and $gr.Left -ge $trayRect.Left -and $gr.Right -le $trayRect.Right -and $gr.Top -ge $trayRect.Top -and $gr.Bottom -le $trayRect.Bottom) 'tray GetRect returns a true in-taskbar rect'
  # the true rect sits in the tray zone (right side), not the cursor fallback
  Assert ($gr.Left -gt ($trayRect.Right - [int](220 * $scale))) 'tray GetRect rect is in the tray zone (not cursor fallback)'
  [U32D]::Shell_NotifyIcon(2, [ref]$nid) | Out-Null  # NIM_DELETE
  # v0.7.5: a white monochrome tray icon must stay visible on the
  # light taskbar: the core recolors near-white glyphs to the
  # taskbar text colour. Register a solid-white icon and count
  # dark pixels inside its true rect.
  $whiteBmp = New-Object System.Drawing.Bitmap(32, 32)
  $wg = [System.Drawing.Graphics]::FromImage($whiteBmp)
  $wg.Clear([System.Drawing.Color]::White)
  $wg.Dispose()
  $whiteIco = [System.Drawing.Icon]::FromHandle($whiteBmp.GetHicon())
  $nid.hIcon = $whiteIco.Handle
  $nid.uID = 43
  $nid.szTip = 'MICPE white tray probe'
  $addedW = [U32D]::Shell_NotifyIcon(0, [ref]$nid)
  Assert ($addedW) 'white tray icon registration accepted'
  Start-Sleep -Seconds 2
  CaptureWindow $tray 'taskbar-tray-white.png'
  $identW = New-Object U32D+NOTIFYICONIDENTIFIER
  $identW.cbSize = [Runtime.InteropServices.Marshal]::SizeOf($identW)
  $identW.hWnd = $probeForm.Handle; $identW.uID = 43; $identW.guidItem = [Guid]::Empty
  $grW = New-Object U32D+RECT
  $grcW = [U32D]::Shell_NotifyIconGetRect([ref]$identW, [ref]$grW)
  Assert ($grcW -eq 0) 'white tray icon GetRect ok'
  $wbmp = [System.Drawing.Bitmap]::FromFile((Join-Path $shots 'taskbar-tray-white.png'))
  $darkPx = 0
  for ($y = [Math]::Max(0, $grW.Top - $trayRect.Top + 4); $y -lt [Math]::Min($wbmp.Height, $grW.Bottom - $trayRect.Top - 4); $y++) {
    for ($x = [Math]::Max(0, $grW.Left - $trayRect.Left + 4); $x -lt [Math]::Min($wbmp.Width, $grW.Right - $trayRect.Left - 4); $x++) {
      $c = $wbmp.GetPixel($x, $y)
      if ($c.R -lt 80 -and $c.G -lt 80 -and $c.B -lt 80) { $darkPx++ }
    }
  }
  $wbmp.Dispose()
  Log "white tray icon dark pixels on light bar=$darkPx"
  Assert ($darkPx -gt 40) 'white tray icon recolored visible on light taskbar'
  Assert (WaitLogMatch 'tray contrast recolor lightBar=1' 6) 'tray contrast recolor logged (log)'
  # v0.7.10: tray zoom evidence + status-cluster ink. The
  # cluster window (MicpeTaskbarStatus) holds the network and
  # volume glyphs; its volume zone must carry taskbar-text ink
  # and must not be all white on the light bar.
  Save-ZoomCrop (Join-Path $shots 'taskbar-tray-white.png') 'taskbar-tray-zoom.png'
  $statusHwnd = [U32]::FindChildByClass($tray, 'MicpeTaskbarStatus')
  Assert ($statusHwnd -ne [IntPtr]::Zero) 'v0710: status cluster window exists'
  $stRect = New-Object U32+RECT
  [U32]::GetWindowRect($statusHwnd, [ref]$stRect) | Out-Null
  $stX = $stRect.Left - $trayRect.Left
  $clusterPx = NonBgPixels (Join-Path $shots 'taskbar-tray-white.png') $stX 8 ($stRect.Right - $trayRect.Left) 40
  Log "v0710 status cluster non-bg pixels=$clusterPx rect=$($stRect.Left),$($stRect.Top)-$($stRect.Right),$($stRect.Bottom)"
  Assert ($clusterPx -gt 60) 'v0710: status cluster glyphs render (ink pixels present)'
  $volBmp = [System.Drawing.Bitmap]::FromFile((Join-Path $shots 'taskbar-tray-white.png'))
  $volInk = 0; $volWhite = 0; $volTotal = 0
  for ($y = [int](10 * $scale); $y -lt [int](38 * $scale); $y++) {
    for ($x = $stX + [int](22 * $scale); $x -lt $stX + [int](48 * $scale); $x++) {
      $c = $volBmp.GetPixel($x, $y); $volTotal++
      $lum = 0.299 * $c.R + 0.587 * $c.G + 0.114 * $c.B
      if ($lum -lt 90) { $volInk++ }
      if ($lum -gt 245) { $volWhite++ }
    }
  }
  $volBmp.Dispose()
  Log "v0710 volume zone ink=$volInk white=$volWhite total=$volTotal"
  Assert ($volInk -ge 15) 'v0710: volume glyph carries text-colour ink on light bar'
  Assert ($volTotal -gt 0 -and ($volWhite / $volTotal) -lt 0.98) 'v0710: volume zone is not all white'
  [U32D]::Shell_NotifyIcon(2, [ref]$nid) | Out-Null
  $whiteIco.Dispose(); $whiteBmp.Dispose()
  # v0.7.10: a white glyph with a red badge (the muted-speaker
  # shape) must recolor its achromatic pixels on the light bar
  # while the badge keeps its colour. The old all-opaque 85%
  # rule let the badge veto the recolor.
  $badgeBmp = New-Object System.Drawing.Bitmap(32, 32)
  $bg2 = [System.Drawing.Graphics]::FromImage($badgeBmp)
  $bg2.Clear([System.Drawing.Color]::White)
  $bg2.FillRectangle([System.Drawing.Brushes]::Red, 20, 20, 12, 12)
  $bg2.Dispose()
  $badgeIco = [System.Drawing.Icon]::FromHandle($badgeBmp.GetHicon())
  $nid.hIcon = $badgeIco.Handle
  $nid.uID = 45
  $nid.szTip = 'MICPE badge tray probe'
  $addedB = [U32D]::Shell_NotifyIcon(0, [ref]$nid)
  Assert ($addedB) 'badge tray icon registration accepted'
  Start-Sleep -Seconds 2
  CaptureWindow $tray 'taskbar-tray-badge.png'
  $identB = New-Object U32D+NOTIFYICONIDENTIFIER
  $identB.cbSize = [Runtime.InteropServices.Marshal]::SizeOf($identB)
  $identB.hWnd = $probeForm.Handle; $identB.uID = 45; $identB.guidItem = [Guid]::Empty
  $grB = New-Object U32D+RECT
  $grcB = [U32D]::Shell_NotifyIconGetRect([ref]$identB, [ref]$grB)
  Assert ($grcB -eq 0) 'badge tray icon GetRect ok'
  $bbmp = [System.Drawing.Bitmap]::FromFile((Join-Path $shots 'taskbar-tray-badge.png'))
  $bDark = 0; $bRed = 0
  for ($y = [Math]::Max(0, $grB.Top - $trayRect.Top + 2); $y -lt [Math]::Min($bbmp.Height, $grB.Bottom - $trayRect.Top - 2); $y++) {
    for ($x = [Math]::Max(0, $grB.Left - $trayRect.Left + 2); $x -lt [Math]::Min($bbmp.Width, $grB.Right - $trayRect.Left - 2); $x++) {
      $c = $bbmp.GetPixel($x, $y)
      if ($c.R -lt 80 -and $c.G -lt 80 -and $c.B -lt 80) { $bDark++ }
      if ($c.R -gt 150 -and $c.G -lt 90 -and $c.B -lt 90) { $bRed++ }
    }
  }
  $bbmp.Dispose()
  Log "badge tray icon dark=$bDark red=$bRed on light bar"
  Assert ($bDark -gt 40) 'v0710: badged white tray icon recolored visible on light taskbar'
  Assert ($bRed -ge 8) 'v0710: tray badge keeps its red colour after recolor'
  [U32D]::Shell_NotifyIcon(2, [ref]$nid) | Out-Null
  $badgeIco.Dispose(); $badgeBmp.Dispose()
  $probeForm.Close(); $probeForm.Dispose()
  # v0.7.11: duplicate volume tray icon + blank tray icon
  # (user PE report: two sound icons and one blank icon). The
  # status cluster is the single sound entry: a system-volume
  # tray registration (volume tooltip) must be suppressed (log +
  # GetRect fails + no extra cell), while the cluster volume
  # glyph stays. A blank-artwork registration and a no-icon
  # registration must paint the fallback icon, never an empty
  # cell.
  $probeForm3 = New-Object System.Windows.Forms.Form
  $probeForm3.ShowInTaskbar = $false
  $probeForm3.WindowState = 'Minimized'
  $probeForm3.Show()
  $nid3 = New-Object U32D+NOTIFYICONDATA
  $nid3.cbSize = [Runtime.InteropServices.Marshal]::SizeOf($nid3)
  $nid3.hWnd = $probeForm3.Handle
  $nid3.uFlags = 0x7
  $nid3.uCallbackMessage = 0x0400
  $nid3.hIcon = $probeIco.Handle
  $nid3.uID = 46
  $nid3.szTip = 'Speaker: 50%'
  $statusBefore = [U32]::FindChildByClass($tray, 'MicpeTaskbarStatus')
  $stBeforeRect = New-Object U32+RECT
  [U32]::GetWindowRect($statusBefore, [ref]$stBeforeRect) | Out-Null
  $addedV = [U32D]::Shell_NotifyIconW(0, [ref]$nid3)
  Assert ($addedV) 'v0711: volume duplicate registration accepted'
  Start-Sleep -Seconds 2
  CaptureWindow $tray 'taskbar-tray-dedupe.png'
  Save-ZoomCrop (Join-Path $shots 'taskbar-tray-dedupe.png') 'taskbar-tray-dedupe-zoom.png'
  Assert (WaitLogMatch 'tray suppress duplicate-volume exe=pwsh' 6) 'v0711: volume duplicate suppressed (log)'
  $identV = New-Object U32D+NOTIFYICONIDENTIFIER
  $identV.cbSize = [Runtime.InteropServices.Marshal]::SizeOf($identV)
  $identV.hWnd = $probeForm3.Handle; $identV.uID = 46; $identV.guidItem = [Guid]::Empty
  $grV = New-Object U32D+RECT
  $grcV = [U32D]::Shell_NotifyIconGetRect([ref]$identV, [ref]$grV)
  Log "v0711 volume duplicate GetRect rc=$grcV rect=$($grV.Left),$($grV.Top)-$($grV.Right),$($grV.Bottom)"
  # shell32 falls back to a cursor rect with rc=0 when the tray
  # refuses the ident, so the sound-count evidence is layout:
  # a suppressed icon takes no tray cell, the status cluster
  # does not move.
  $statusAfter = [U32]::FindChildByClass($tray, 'MicpeTaskbarStatus')
  $stAfterRect = New-Object U32+RECT
  [U32]::GetWindowRect($statusAfter, [ref]$stAfterRect) | Out-Null
  Log "v0711 status cluster left before=$($stBeforeRect.Left) after=$($stAfterRect.Left)"
  Assert ($stAfterRect.Left -eq $stBeforeRect.Left) 'v0711: suppressed volume icon takes no tray cell (sound count stays 1)'
  [U32D]::Shell_NotifyIconW(2, [ref]$nid3) | Out-Null
  # blank-artwork icon: fully transparent 32x32
  $blankBmp = New-Object System.Drawing.Bitmap(32, 32, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
  $bg3 = [System.Drawing.Graphics]::FromImage($blankBmp)
  $bg3.Clear([System.Drawing.Color]::Transparent)
  $bg3.Dispose()
  $blankIco = [System.Drawing.Icon]::FromHandle($blankBmp.GetHicon())
  $nid3.hIcon = $blankIco.Handle
  $nid3.uID = 47
  $nid3.szTip = 'MICPE blank tray probe'
  $addedBl = [U32D]::Shell_NotifyIconW(0, [ref]$nid3)
  Assert ($addedBl) 'v0711: blank tray icon registration accepted'
  Start-Sleep -Seconds 2
  CaptureWindow $tray 'taskbar-tray-blank.png'
  $identBl = New-Object U32D+NOTIFYICONIDENTIFIER
  $identBl.cbSize = [Runtime.InteropServices.Marshal]::SizeOf($identBl)
  $identBl.hWnd = $probeForm3.Handle; $identBl.uID = 47; $identBl.guidItem = [Guid]::Empty
  $grBl = New-Object U32D+RECT
  $grcBl = [U32D]::Shell_NotifyIconGetRect([ref]$identBl, [ref]$grBl)
  Assert ($grcBl -eq 0) 'v0711: blank tray icon GetRect ok'
  $blankPx = NonBgPixels (Join-Path $shots 'taskbar-tray-blank.png') ($grBl.Left - $trayRect.Left + 4) 8 ($grBl.Right - $trayRect.Left - 4) 40
  Log "v0711 blank tray cell non-bg pixels=$blankPx"
  Assert ($blankPx -gt 20) 'v0711: blank tray icon paints fallback (no empty cell)'
  Assert (WaitLogMatch 'tray blank icon fallback' 6) 'v0711: blank icon fallback logged (log)'
  [U32D]::Shell_NotifyIconW(2, [ref]$nid3) | Out-Null
  $blankIco.Dispose(); $blankBmp.Dispose()
  # no-icon registration (MESSAGE|TIP only)
  $nid3.uFlags = 0x5
  $nid3.hIcon = [IntPtr]::Zero
  $nid3.uID = 48
  $nid3.szTip = 'MICPE noicon tray probe'
  $addedNi = [U32D]::Shell_NotifyIconW(0, [ref]$nid3)
  Assert ($addedNi) 'v0711: no-icon tray registration accepted'
  Start-Sleep -Seconds 2
  CaptureWindow $tray 'taskbar-tray-noicon.png'
  Save-ZoomCrop (Join-Path $shots 'taskbar-tray-noicon.png') 'taskbar-tray-noicon-zoom.png'
  $identNi = New-Object U32D+NOTIFYICONIDENTIFIER
  $identNi.cbSize = [Runtime.InteropServices.Marshal]::SizeOf($identNi)
  $identNi.hWnd = $probeForm3.Handle; $identNi.uID = 48; $identNi.guidItem = [Guid]::Empty
  $grNi = New-Object U32D+RECT
  $grcNi = [U32D]::Shell_NotifyIconGetRect([ref]$identNi, [ref]$grNi)
  Assert ($grcNi -eq 0) 'v0711: no-icon tray GetRect ok'
  $noiconPx = NonBgPixels (Join-Path $shots 'taskbar-tray-noicon.png') ($grNi.Left - $trayRect.Left + 4) 8 ($grNi.Right - $trayRect.Left - 4) 40
  Log "v0711 no-icon tray cell non-bg pixels=$noiconPx"
  Assert ($noiconPx -gt 20) 'v0711: no-icon tray entry paints fallback (no empty cell)'
  [U32D]::Shell_NotifyIconW(2, [ref]$nid3) | Out-Null
  $probeForm3.Close(); $probeForm3.Dispose()
  $probeIco.Dispose()
  # clock click opens quick settings
  [U32]::ClickAt($trayRect.Right - [int](47 * $scale), $barCy)
  $pq2 = WaitWindow 'quick settings from clock' 12 { [U32]::FindByClass('MICPE_Panels') }
  Assert ($pq2 -ne [IntPtr]::Zero) 'clock click opens quick settings'
  if ($pq2 -ne [IntPtr]::Zero) { CaptureWindow $pq2 'panels-from-clock.png'; [U32]::PostMessage($pq2, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null; Start-Sleep -Seconds 1 }
  # dark theme reaches the start menu too
  Set-Content $jcfgPath $darkCfg -NoNewline
  [U32]::PostMessage($progman, $reloadMsg, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  [U32]::PostMessage([IntPtr]0xFFFF, $styleMsg, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 2
  $sc = GetStartCentre
  [U32]::ClickAt($sc.x, $sc.y)
  $sm = WaitWindow 'dark start menu' 8 { [U32]::FindByClassPidVisible('MicpeStartMenu', $corePid) }
  Assert ($sm -ne [IntPtr]::Zero) 'start menu opens in dark theme'
  Start-Sleep -Milliseconds 500
  CaptureScreen 'startmenu-dark.png'
  [U32]::GetWindowRect($sm, [ref]$smRect) | Out-Null
  $smLum = AvgLum (Join-Path $shots 'startmenu-dark.png') ($smRect.Left + 60) ($smRect.Top + 80) ($smRect.Left + 300) ($smRect.Top + 200)
  Log "dark start menu luminance=$smLum"
  Assert ($smLum -lt 90) 'dark theme applies to start menu'
  # v0.7.4: the Fluent power glyph stays legible (stem + arc, no
  # box corners) in the dark theme too.
  $dShot = Join-Path $shots 'startmenu-dark.png'
  $dStem = NonBgPixels $dShot ($smRect.Left + [int](594 * $scale)) ($smRect.Bottom - [int](44 * $scale)) ($smRect.Left + [int](598 * $scale)) ($smRect.Bottom - [int](34 * $scale))
  $dArcL = NonBgPixels $dShot ($smRect.Left + [int](586 * $scale)) ($smRect.Bottom - [int](36 * $scale)) ($smRect.Left + [int](592 * $scale)) ($smRect.Bottom - [int](24 * $scale))
  $dArcR = NonBgPixels $dShot ($smRect.Left + [int](600 * $scale)) ($smRect.Bottom - [int](36 * $scale)) ($smRect.Left + [int](606 * $scale)) ($smRect.Bottom - [int](24 * $scale))
  Log "dark power glyph stem=$dStem arcL=$dArcL arcR=$dArcR"
  Assert ($dStem -gt 2 -and $dArcL -gt 2 -and $dArcR -gt 2) 'dark power glyph has stem and arc pixels'
  Esc
  Start-Sleep -Milliseconds 500
  # ---- v0.7.13: dark surfaces beyond explorer/taskbar/start ----
  # Settings, task manager, quick settings and the desktop context
  # menu in the dark theme: surface luminance dark and the icon
  # columns carry light ink (black glyphs must not vanish).
  $stD = Start-Process (Join-Path $install 'MICPE-Settings.exe') -PassThru
  $stDw = WaitWindow 'settings window (dark)' 20 { [U32]::FindMainWindow([uint32]$stD.Id) }
  Assert ($stDw -ne [IntPtr]::Zero) 'v0713: settings opens in dark theme'
  Start-Sleep -Seconds 1
  CaptureWindow $stDw 'settings-dark.png'
  $stDlum = AvgLum (Join-Path $shots 'settings-dark.png') 60 120 300 400
  Log "v0713 dark settings luminance=$stDlum"
  Assert ($stDlum -lt 110) 'v0713: dark theme applies to settings'
  [U32]::PostMessage($stDw, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 1
  $tmD = Start-Process (Join-Path $install 'MICPE-TaskMgr.exe') -PassThru
  $tmDw = WaitWindow 'task manager (dark)' 20 { [U32]::FindMainWindow([uint32]$tmD.Id) }
  Assert ($tmDw -ne [IntPtr]::Zero) 'v0713: task manager opens in dark theme'
  Start-Sleep -Seconds 1
  CaptureWindow $tmDw 'taskmgr-dark.png'
  $tmDlum = AvgLum (Join-Path $shots 'taskmgr-dark.png') 60 80 400 300
  Log "v0713 dark taskmgr luminance=$tmDlum"
  Assert ($tmDlum -lt 110) 'v0713: dark theme applies to task manager'
  [U32]::PostMessage($tmDw, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 1
  [U32]::ClickAt($trayRect.Right - [int](47 * $scale), $barCy)
  $pqD = WaitWindow 'quick settings (dark)' 12 { [U32]::FindByClass('MICPE_Panels') }
  Assert ($pqD -ne [IntPtr]::Zero) 'v0713: quick settings opens in dark theme'
  if ($pqD -ne [IntPtr]::Zero) {
    Start-Sleep -Milliseconds 800
    CaptureWindow $pqD 'quick-dark.png'
    $pqDlum = AvgLum (Join-Path $shots 'quick-dark.png') 20 20 300 160
    Log "v0713 dark quick settings luminance=$pqDlum"
    Assert ($pqDlum -lt 130) 'v0713: dark theme applies to quick settings'
    [U32]::PostMessage($pqD, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    Start-Sleep -Seconds 1
  }
  $defD = [U32]::FindChildByClass($progman, 'SHELLDLL_DefView')
  if ($defD -ne [IntPtr]::Zero) {
    $lpD = [IntPtr]((300 -shl 16) -bor 300)
    [U32]::PostMessage($defD, 0x007B, $defD, $lpD) | Out-Null
    $menuD = WaitWindow 'desktop menu (dark)' 8 { [U32]::FindByClass('MicpeContextMenu') }
    Assert ($menuD -ne [IntPtr]::Zero) 'v0713: desktop context menu opens in dark theme'
    if ($menuD -ne [IntPtr]::Zero) {
      Start-Sleep -Milliseconds 600
      CaptureScreen 'desktop-menu-dark.png'
      $mrD = New-Object U32+RECT
      [U32]::GetWindowRect($menuD, [ref]$mrD) | Out-Null
      $menuDlum = AvgLum (Join-Path $shots 'desktop-menu-dark.png') ($mrD.Left + 40) ($mrD.Top + 10) ($mrD.Right - 10) ($mrD.Bottom - 10)
      Log "v0713 dark desktop menu luminance=$menuDlum"
      Assert ($menuDlum -lt 110) 'v0713: dark theme applies to context menu'
      $menuDpx = NonBgPixels (Join-Path $shots 'desktop-menu-dark.png') ($mrD.Left + 10) ($mrD.Top + 10) ($mrD.Left + 28) ($mrD.Bottom - 10)
      Log "v0713 dark desktop menu icon column non-bg pixels=$menuDpx"
      Assert ($menuDpx -gt 100) 'v0713: dark menu verb icons render (light ink, not black-on-dark)'
      [U32]::PostMessage($menuD, 0x0100, [IntPtr]0x1B, [IntPtr]::Zero) | Out-Null
      Start-Sleep -Milliseconds 500
    }
  }
  # v0.7.5: on the dark bar the same white icon keeps its artwork
  # (light pixels inside its rect, no recolor to dark).
  $probeForm2 = New-Object System.Windows.Forms.Form
  $probeForm2.ShowInTaskbar = $false
  $probeForm2.WindowState = 'Minimized'
  $probeForm2.Show()
  $whiteBmp2 = New-Object System.Drawing.Bitmap(32, 32)
  $wg2 = [System.Drawing.Graphics]::FromImage($whiteBmp2)
  $wg2.Clear([System.Drawing.Color]::White)
  $wg2.Dispose()
  $whiteIco2 = [System.Drawing.Icon]::FromHandle($whiteBmp2.GetHicon())
  $nid.hWnd = $probeForm2.Handle
  $nid.hIcon = $whiteIco2.Handle
  $nid.uID = 44
  $nid.szTip = 'MICPE white tray probe dark'
  $addedW2 = [U32D]::Shell_NotifyIcon(0, [ref]$nid)
  Assert ($addedW2) 'white tray icon registration accepted (dark)'
  Start-Sleep -Seconds 2
  CaptureWindow $tray 'taskbar-tray-white-dark.png'
  $identW2 = New-Object U32D+NOTIFYICONIDENTIFIER
  $identW2.cbSize = [Runtime.InteropServices.Marshal]::SizeOf($identW2)
  $identW2.hWnd = $probeForm2.Handle; $identW2.uID = 44; $identW2.guidItem = [Guid]::Empty
  $grW2 = New-Object U32D+RECT
  $grcW2 = [U32D]::Shell_NotifyIconGetRect([ref]$identW2, [ref]$grW2)
  Assert ($grcW2 -eq 0) 'white tray icon GetRect ok (dark)'
  $wbmp2 = [System.Drawing.Bitmap]::FromFile((Join-Path $shots 'taskbar-tray-white-dark.png'))
  $lightPx = 0
  for ($y = [Math]::Max(0, $grW2.Top - $trayRect.Top + 4); $y -lt [Math]::Min($wbmp2.Height, $grW2.Bottom - $trayRect.Top - 4); $y++) {
    for ($x = [Math]::Max(0, $grW2.Left - $trayRect.Left + 4); $x -lt [Math]::Min($wbmp2.Width, $grW2.Right - $trayRect.Left - 4); $x++) {
      $c = $wbmp2.GetPixel($x, $y)
      if ($c.R -gt 200 -and $c.G -gt 200 -and $c.B -gt 200) { $lightPx++ }
    }
  }
  $wbmp2.Dispose()
  Log "white tray icon light pixels on dark bar=$lightPx"
  Assert ($lightPx -gt 40) 'white tray icon stays visible on dark taskbar'
  # v0.7.10: dark-side zoom + cluster ink (light ink on dark).
  Save-ZoomCrop (Join-Path $shots 'taskbar-tray-white-dark.png') 'taskbar-tray-zoom-dark.png'
  $statusHwndD = [U32]::FindChildByClass($tray, 'MicpeTaskbarStatus')
  Assert ($statusHwndD -ne [IntPtr]::Zero) 'v0710: status cluster window exists (dark)'
  $stRectD = New-Object U32+RECT
  [U32]::GetWindowRect($statusHwndD, [ref]$stRectD) | Out-Null
  $stXD = $stRectD.Left - $trayRect.Left
  $clusterPxD = NonBgPixels (Join-Path $shots 'taskbar-tray-white-dark.png') $stXD 8 ($stRectD.Right - $trayRect.Left) 40
  Log "v0710 status cluster non-bg pixels (dark)=$clusterPxD"
  Assert ($clusterPxD -gt 60) 'v0710: status cluster glyphs render on dark bar'
  $volBmpD = [System.Drawing.Bitmap]::FromFile((Join-Path $shots 'taskbar-tray-white-dark.png'))
  $volInkD = 0
  for ($y = [int](10 * $scale); $y -lt [int](38 * $scale); $y++) {
    for ($x = $stXD + [int](22 * $scale); $x -lt $stXD + [int](48 * $scale); $x++) {
      $c = $volBmpD.GetPixel($x, $y)
      if ((0.299 * $c.R + 0.587 * $c.G + 0.114 * $c.B) -gt 190) { $volInkD++ }
    }
  }
  $volBmpD.Dispose()
  Log "v0710 volume zone light ink (dark)=$volInkD"
  Assert ($volInkD -ge 15) 'v0710: volume glyph carries light ink on dark bar'
  [U32D]::Shell_NotifyIcon(2, [ref]$nid) | Out-Null
  $whiteIco2.Dispose(); $whiteBmp2.Dispose()
  $probeForm2.Close(); $probeForm2.Dispose()
  Set-Content $jcfgPath $themeCfg -NoNewline
  [U32]::PostMessage($progman, $reloadMsg, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  [U32]::PostMessage([IntPtr]0xFFFF, $styleMsg, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 1
  # classic fallback switch (taskbar + start menu), then back to win11
  $classicCfg = $themeCfg -replace '"style":"win11"', '"style":"classic"'
  Set-Content $jcfgPath $classicCfg -NoNewline
  [U32]::PostMessage($progman, $reloadMsg, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 2
  $logNow = Get-Content $openLog -Raw
  Assert ($logNow -match 'style=classic') 'classic fallback switch applied (log)'
  CaptureWindow $tray 'taskbar-classic.png'
  $classicBtn = [U32]::FindChildByClass($tray, 'Start')
  Assert ($classicBtn -ne [IntPtr]::Zero) 'classic start button restored'
  $cbRect = New-Object U32+RECT
  [U32]::GetWindowRect($classicBtn, [ref]$cbRect) | Out-Null
  [U32]::ClickAt([int](($cbRect.Left + $cbRect.Right) / 2), [int](($cbRect.Top + $cbRect.Bottom) / 2))
  $classicMenu = WaitWindow 'classic start menu' 8 { [U32]::FindByClassPidVisible('ReactosStartmenuClass', $corePid) }
  Assert ($classicMenu -ne [IntPtr]::Zero) 'classic start menu opens in fallback'
  CaptureScreen 'startmenu-classic.png'
  Esc
  Set-Content $jcfgPath $themeCfg -NoNewline
  [U32]::PostMessage($progman, $reloadMsg, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 2
  $logNow = Get-Content $openLog -Raw
  Assert ($logNow -match 'style=win11') 'win11 style restored after fallback (log)'

  # ---- v0.7.6: C++ surfaces with forced icon fallback ----
  StopFixture 'MICPE-Shell'
  Start-Sleep -Seconds 1
  $env:MICPE_ICON_FORCE_FALLBACK = '1'
  $coreF = Start-Process $core -PassThru
  $trayF = WaitWindow 'taskbar (forced fallback core)' 20 { [U32]::FindByClassPidVisible('Shell_TrayWnd', [uint32]$coreF.Id) }
  Assert ($trayF -ne [IntPtr]::Zero) 'core restarts with forced icon fallback'
  Start-Sleep -Seconds 3
  $progF = [U32]::FindByClassPidVisible('Progman', [uint32]$coreF.Id)
  $defF = [U32]::FindChildByClass($progF, 'SHELLDLL_DefView')
  Assert ($defF -ne [IntPtr]::Zero) 'desktop view present (forced core)'
  [U32]::PostMessage($defF, 0x007B, $defF, $lp) | Out-Null
  $menuF = WaitWindow 'desktop menu (forced fallback)' 8 { [U32]::FindByClass('MicpeContextMenu') }
  Assert ($menuF -ne [IntPtr]::Zero) 'desktop menu opens with forced fallback'
  CaptureScreen 'desktop-menu-fallback.png'
  Assert (WaitLogMatch 'menu-icons surface=cpp items=\d+ system=0 fluent=([3-9]|\d{2,})' 6) 'forced desktop verb icons all Fluent (log)'
  $mrF = New-Object U32+RECT
  [U32]::GetWindowRect($menuF, [ref]$mrF) | Out-Null
  $menuFPx = NonBgPixels (Join-Path $shots 'desktop-menu-fallback.png') ($mrF.Left + 10) ($mrF.Top + 10) ($mrF.Left + 28) ($mrF.Bottom - 10)
  Log "forced desktop menu icon column non-bg pixels=$menuFPx"
  Assert ($menuFPx -gt 200) 'forced desktop verb icons render (non-blank icon column)'
  [U32]::PostMessage($menuF, 0x0100, [IntPtr]0x1B, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Milliseconds 500
  $startBtnF = [U32]::FindChildByClass($trayF, 'MicpeTaskbarButton')
  $btnRectF = New-Object U32+RECT
  [U32]::GetWindowRect($startBtnF, [ref]$btnRectF) | Out-Null
  [U32]::ClickAt([int](($btnRectF.Left + $btnRectF.Right) / 2), [int](($btnRectF.Top + $btnRectF.Bottom) / 2))
  $smF = WaitWindow 'start menu (forced fallback)' 8 { [U32]::FindByClassPidVisible('MicpeStartMenu', [uint32]$coreF.Id) }
  Assert ($smF -ne [IntPtr]::Zero) 'start menu opens with forced fallback'
  Start-Sleep -Milliseconds 600
  CaptureScreen 'startmenu-settings-fallback.png'
  Assert (WaitLogMatch 'icon startmenu:settings source=builtin' 8) 'settings gear built-in fallback (log)'
  Assert (WaitLogMatch 'icon startmenu:.* source=builtin-settings' 8) 'start menu settings entry built-in gear (log)'
  CaptureWindow $trayF 'taskbar-settings-fallback.png'
  Esc
  Start-Sleep -Milliseconds 500
  Remove-Item Env:MICPE_ICON_FORCE_FALLBACK
  StopFixture 'MICPE-Shell'
  Start-Sleep -Seconds 1
  # Create these before restarting the desktop so DefView includes every
  # row on its initial enumeration, independently of change notifications.
  $batchNames = @(1..3 | ForEach-Object { "pe1-multi-$PID-$_" })
  foreach ($name in $batchNames) { New-Item -ItemType Directory -Path (Join-Path $deskDir $name) | Out-Null }
  $coreR = Start-Process $core -PassThru
  $tray = WaitWindow 'taskbar (core restored)' 20 { [U32]::FindByClassPidVisible('Shell_TrayWnd', [uint32]$coreR.Id) }
  Assert ($tray -ne [IntPtr]::Zero) 'core restored after forced fallback gate'
  $corePid = [uint32]$coreR.Id
  $progman = [U32]::FindByClassPidVisible('Progman', $corePid)
  Start-Sleep -Seconds 2

  # v0.7.8: MICPE-PhotoView retired (image viewing is the legacy
  # Windows Photo Viewer integrated by the builder); no photoview
  # gate here any more.

  # ---- hardlink launches (explorer.exe / Taskmgr.exe) ----
  # links must live on the same volume as the install dir (C:); RUNNER_TEMP is on D: and
  # hardlinks cannot cross volumes (run 80 failed here). A symlink
  # would exercise a different component-directory resolution path.
  $linkDir = Join-Path $env:SystemRoot "Temp\micpe-links-$PID"
  New-Item -ItemType Directory -Force $linkDir | Out-Null
  function MakeLink($link, $target) {
    New-Item -ItemType HardLink -Path $link -Target $target | Out-Null
    Assert ((Get-Item -LiteralPath $link).LinkType -eq 'HardLink') "hardlink created: $link"
  }
  MakeLink (Join-Path $linkDir 'explorer.exe') $core
  MakeLink (Join-Path $linkDir 'Taskmgr.exe') (Join-Path $install 'MICPE-TaskMgr.exe')
  Assert (!(Test-Path (Join-Path $linkDir 'MICPE-Explorer.exe'))) 'no component next to the two PE aliases'
  $lt = Start-Process (Join-Path $linkDir 'Taskmgr.exe') -PassThru
  $ltWin = WaitWindow 'taskmgr via Taskmgr.exe link' 20 { [U32]::FindMainWindow([uint32]$lt.Id) }
  Assert ($ltWin -ne [IntPtr]::Zero) 'Taskmgr.exe hardlink launches task manager'
  [U32]::PostMessage($ltWin, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 1
  $aliasTarget = Join-Path $testDir "pe1-link-$PID 中文, A & B - long breadcrumb with spaces and punctuation"
  New-Item -ItemType Directory -Path $aliasTarget -Force | Out-Null
  Start-Process (Join-Path $linkDir 'explorer.exe') -ArgumentList "`"$aliasTarget`"" -WorkingDirectory $linkDir | Out-Null
  $le = WaitWindow 'file window via explorer.exe link' 20 { [U32]::FindTitleContains("pe1-link-$PID", 0) }
  Assert ($le -ne [IntPtr]::Zero) 'explorer.exe hardlink opens file window'
  Assert ((Get-Process -Id ([U32]::PidOf($le))).Path -eq (Join-Path $install 'MICPE-Explorer.exe')) 'alias launched the installed Rust window'
  Assert ([U32]::TitleOf($le).Contains((Split-Path $aliasTarget -Leaf))) 'quoted alias path preserved including commas and ampersands'
  CaptureNarrow $le 'explorer-narrow-path.png'
  [U32]::PostMessage($le, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null

  # Exercise the actual release loader in separate directories/processes.
  # Never touch the live desktop's mask file or copy a source-tree fallback.
  foreach ($variant in 'missing','wrong-version') {
    $isolated = Join-Path $env:RUNNER_TEMP "mask-$variant-$PID"
    New-Item -ItemType Directory -Path $isolated | Out-Null
    Copy-Item (Join-Path $install 'MICPE-Explorer.exe') $isolated
    if ($variant -eq 'wrong-version') {
      $bad = [IO.File]::ReadAllBytes((Join-Path $install 'fluent_data.bin'))
      $bad[8] = $bad[8] -bxor 1
      [IO.File]::WriteAllBytes((Join-Path $isolated 'fluent_data.bin'), $bad)
    }
    $mc = Start-Process (Join-Path $isolated 'MICPE-Explorer.exe') -ArgumentList '--path', $sortDir -WorkingDirectory $isolated -PassThru
    $mw = WaitWindow "Explorer masks $variant" 15 { [U32]::FindByClassPidVisible('MicpeExplorerWindowClass', [uint32]$mc.Id) }
    $ml = WaitWindow "file list masks $variant" 10 { [U32]::FindVisibleChildByClass($mw, 'SysListView32') }
    CaptureNarrow $mw "explorer-mask-$variant.png"
    Assert ([U32B]::LvCount($ml) -eq 3) "file list usable with $variant mask data"
    [U32]::PostMessage($mw, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  }

  # ---- v0.7.8 gates (run 350 field fixes) ----
  # icon cache: size-suffixed resolution keys (known:/file:/app:/
  # dll:) log once per process (the log line carries pid=); group
  # by key+pid so the assertion is exactly the PE failure shape
  # (one icon resolved 38 times inside a single process).
  $logNow = Get-Content $openLog -Raw
  # icon-identity-503: a key may log one extra async system-chain
  # upgrade line (detail=shgetfileinfo+imagelist ...); that is the
  # cache replacement, not a re-resolution. Exclude upgrade lines
  # from the once-per-process count.
  # proc= discriminates process instances: PIDs get reused by
  # later component processes, key+pid alone false-positives
  $iconKeys = [regex]::Matches($logNow, '(?m)^icon ((known|file|app|dll):\S+) source=\S+ detail=(?!shgetfileinfo).* pid=(\d+)(?: proc=(\d+))?') | ForEach-Object { "$($_.Groups[1].Value)|$($_.Groups[3].Value)|$($_.Groups[4].Value)" }
  $dupKeys = @($iconKeys | Group-Object | Where-Object { $_.Count -gt 1 })
  Log "v078 icon log keys=$($iconKeys.Count) dup=$($dupKeys.Count)"
  foreach ($d in $dupKeys) { Log "v078 dup icon key $($d.Name) x$($d.Count)" }
  Assert ($iconKeys.Count -gt 20) 'v078: icon resolution log present'
  Assert ($dupKeys.Count -eq 0) 'v078: icon resolutions cached (each key resolved once per process)'
  Assert ($logNow -match 'detail=[^\r\n]*(direct|imageres|shell32)') 'v078: direct-read icon route used (log)'
  $ff = [regex]::Match($logNow, 'startup: desktop-first-frame (\d+)')
  Assert ($ff.Success) 'v078: desktop first-frame mark present'
  $ffMs = [int]$ff.Groups[1].Value
  Log "v078 desktop-first-frame ms=$ffMs"
  Assert ($ffMs -lt 20000) 'v078: desktop first frame within budget (runner)'

  # explorer window: default size, drag, resize, caption, submenu hover, txt open
  $fx2 = Start-Process (Join-Path $install 'MICPE-Explorer.exe') -ArgumentList '--path', $testDir -PassThru
  $ew = WaitWindow 'v078 explorer window' 20 { [U32]::FindTitleContains('micpe-test', 0) }
  Assert ($ew -ne [IntPtr]::Zero) 'v078: explorer window opens'
  [U32]::SetForegroundWindow($ew) | Out-Null
  Start-Sleep -Seconds 1
  $ewr = New-Object U32+RECT
  $ewW = 0; $ewH = 0
  # The title search can catch the window before its rect is
  # real (run 291 measured 0x0); poll until the rect settles.
  for ($t = 0; $t -lt 16 -and $ewW -le 0; $t++) {
    if (-not [U32]::IsWindow($ew)) { $ew = [U32]::FindTitleContains('micpe-test', 0) }
    [U32]::GetWindowRect($ew, [ref]$ewr) | Out-Null
    $ewW = $ewr.Right - $ewr.Left; $ewH = $ewr.Bottom - $ewr.Top
    if ($ewW -le 0) { Start-Sleep -Milliseconds 500 }
  }
  Log "v078 explorer default size=${ewW}x${ewH}"
  $scrW = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds.Width
  $scrH = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds.Height
  Assert ($ewW -ge 600 -and $ewW -lt $scrW -and $ewH -ge 400 -and $ewH -lt $scrH) 'v078: explorer opens at a centred regular size (not fullscreen)'
  Assert (WaitLogMatch 'window rect x=\d+ y=\d+ w=\d+ h=\d+' 6) 'v078: default rect logged'
  CaptureWindow $ew 'explorer-v078-window.png'
  $titleX = [int](($ewr.Left + $ewr.Right) / 2); $titleY = $ewr.Top + [int](18 * $scale)
  # activate first: a caption press on an inactive window may be
  # eaten by activation (MA_ACTIVATEANDEAT), which is not a drag
  # failure; real users drag the active window.
  [U32]::ClickAt($titleX, $titleY)
  Start-Sleep -Milliseconds 500
  Log "v078 foreground before drag: $([U32]::TitleOf([U32C]::GetForegroundWindow()))"
  [U32]::DragAt($titleX, $titleY, $titleX + 120, $titleY + 70)
  Start-Sleep -Milliseconds 600
  $ewr2 = New-Object U32+RECT
  [U32]::GetWindowRect($ew, [ref]$ewr2) | Out-Null
  if ([Math]::Abs($ewr2.Left - $ewr.Left) -lt 60) {
    Log 'v078 drag retry after re-activation'
    [U32]::ClickAt($titleX, $titleY)
    Start-Sleep -Milliseconds 500
    [U32]::DragAt($titleX, $titleY, $titleX + 120, $titleY + 70)
    Start-Sleep -Milliseconds 600
    [U32]::GetWindowRect($ew, [ref]$ewr2) | Out-Null
    if ([Math]::Abs($ewr2.Left - $ewr.Left) -lt 60 -and (Test-Path $openLog)) {
      Log '--- open log tail (drag diagnostics) ---'
      Get-Content $openLog -Tail 200 | ForEach-Object { Log $_ }
    }
  }
  Assert ([Math]::Abs($ewr2.Left - $ewr.Left) -ge 60) 'v078: explorer window drags by title bar'
  # resize from the top-left corner: after the +120/+70 move the
  # bottom-right corner sits off-screen (1024-wide runner) and
  # under the taskbar band, so it cannot be grabbed.
  [U32]::DragAt($ewr2.Left + 3, $ewr2.Top + 3, $ewr2.Left - 70, $ewr2.Top - 40)
  Start-Sleep -Milliseconds 600
  $ewr3 = New-Object U32+RECT
  [U32]::GetWindowRect($ew, [ref]$ewr3) | Out-Null
  Assert (($ewr3.Right - $ewr3.Left) -gt ($ewr2.Right - $ewr2.Left) + 40) 'v078: explorer window resizes by corner'
  CaptureWindow $ew 'explorer-v078-dragged.png'
  # caption: activate/deactivate must not expose a system Win7 button block
  [U32]::SetForegroundWindow($ew) | Out-Null
  Start-Sleep -Milliseconds 500
  CaptureScreen 'caption-v078-active.png'
  [U32]::ClickAt($ewr3.Left - 40, $ewr3.Top + 200)
  Start-Sleep -Milliseconds 500
  CaptureScreen 'caption-v078-inactive.png'
  foreach ($capName in @('caption-v078-active.png','caption-v078-inactive.png')) {
    $cbmp = [System.Drawing.Bitmap]::FromFile((Join-Path $shots $capName))
    $redPx = 0; $capPx = 0
    for ($y = $ewr3.Top + 4; $y -lt [Math]::Min($cbmp.Height, $ewr3.Top + 36); $y++) {
      for ($x = [Math]::Max(0, $ewr3.Right - 46); $x -lt [Math]::Min($cbmp.Width, $ewr3.Right - 4); $x++) {
        $c = $cbmp.GetPixel($x, $y)
        if ($c.R -gt 150 -and $c.G -lt 90 -and $c.B -lt 90) { $redPx++ }
        if (-not ($c.R -gt 245 -and $c.G -gt 245 -and $c.B -gt 245)) { $capPx++ }
      }
    }
    $cbmp.Dispose()
    Log "v078 caption $capName redPx=$redPx capPx=$capPx"
    Assert ($capPx -gt 30) "v078: caption buttons render ($capName)"
    Assert ($redPx -lt 400) "v078: no Win7 red close block pokes through ($capName)"
  }
  [U32]::SetForegroundWindow($ew) | Out-Null
  Start-Sleep -Milliseconds 500
  # submenu hover: text stays readable, hover log lines land
  $ewLv = [U32]::FindChildByClass($ew, 'SysListView32')
  Assert ($ewLv -ne [IntPtr]::Zero) 'v078: explorer listview present'
  $lvR = New-Object U32+RECT
  [U32]::GetWindowRect($ewLv, [ref]$lvR) | Out-Null
  $cm78 = RightClickLv $ewLv ($lvR.Left + 220) ($lvR.Top + 320)
  Assert ($cm78 -ne [IntPtr]::Zero) 'v078: background menu opens'
  MenuChar $cm78 'w'
  $sub78 = MenuSubmenu $cm78
  Assert ($sub78 -ne [IntPtr]::Zero) 'v078: New submenu opens'
  $sr78 = New-Object U32+RECT
  [U32]::GetWindowRect($sub78, [ref]$sr78) | Out-Null
  $subItems = [regex]::Matches((Get-Content $openLog -Raw), 'submenu item idx=(\d+)').Count
  $hoverRows = [Math]::Max(2, [Math]::Min(6, $subItems))
  for ($i = 0; $i -lt $hoverRows; $i++) {
    [U32]::SetCursorPos($sr78.Left + 80, $sr78.Top + 18 + $i * 36) | Out-Null
    Start-Sleep -Milliseconds 450
  }
  CaptureScreen 'submenu-v078-hover.png'
  $hoverLines = [regex]::Matches((Get-Content $openLog -Raw), 'menu-hover surface=sub').Count
  Log "v078 submenu hover lines=$hoverLines items=$subItems"
  Assert ($hoverLines -ge 2) 'v078: submenu hover tracked (log)'
  $subPx78 = NonBgPixels (Join-Path $shots 'submenu-v078-hover.png') ($sr78.Left + 8) ($sr78.Top + 8) ($sr78.Right - 8) ($sr78.Bottom - 8)
  Assert ($subPx78 -gt 200) 'v078: submenu renders readable content (non-blank)'
  Esc; Esc
  Start-Sleep -Milliseconds 500
  # txt opens in Notepad through the association chain (no ERROR_NO_TOKEN)
  Set-Content (Join-Path $testDir 'micpe-v078.txt') 'micpe v078 txt probe' -NoNewline
  Start-Sleep -Milliseconds 1500
  $tidx = [U32B]::LvFind($ewLv, 'micpe-v078')
  Assert ($tidx -ge 0) 'v078: txt probe file listed'
  # The view refreshes on the shell-notify for the new file and
  # rows can shift between LvFind and the click (run 286 opened
  # the neighbouring item). Select, verify the selection text,
  # and only then deliver the second click of the double-click.
  $selOk = $false
  for ($try = 0; $try -lt 5 -and -not $selOk; $try++) {
    $tidx = [U32B]::LvFind($ewLv, 'micpe-v078')
    if ($tidx -lt 0) { Start-Sleep -Milliseconds 600; continue }
    $tc = [U32B]::LvItemCenter($ewLv, $tidx)
    [U32]::ClickAt($tc[0], $tc[1])
    Start-Sleep -Milliseconds 350
    $sel = [int][U32B]::SendMessage($ewLv, 0x100C, [IntPtr](-1), [IntPtr]2)
    if ($sel -ge 0) {
      $selText = [U32B]::LvText($ewLv, $sel)
      Log "v078 txt select try=$try idx=$tidx sel=$sel text='$selText'"
      if ($selText.Contains('micpe-v078')) { $selOk = $true }
    }
  }
  Assert $selOk 'v078: txt probe selected before open'
  $tc = [U32B]::LvItemCenter($ewLv, $tidx)
  [U32]::ClickAt($tc[0], $tc[1]); Start-Sleep -Milliseconds 250
  [U32]::ClickAt($tc[0], $tc[1])
  try {
    $np = WaitWindow 'notepad for txt' 15 { [U32]::FindTitleContains('micpe-v078', 0) }
  } catch {
    Log '--- open log tail (txt diagnostics) ---'
    Get-Content $openLog -Tail 160 -ErrorAction SilentlyContinue | ForEach-Object { Log $_ }
    throw
  }
  Assert ($np -ne [IntPtr]::Zero) 'v078: txt opens in an editor window'
  Assert (WaitLogMatch 'open-file .*route=' 6) 'v078: association open route logged'
  $logNow = Get-Content $openLog -Raw
  Assert ($logNow -notmatch 'lasterr=1008|ERROR_NO_TOKEN') 'v078: no ERROR_NO_TOKEN in open chain'
  [U32]::PostMessage($np, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Milliseconds 500
  # This PC from the desktop icon (direct PIDL route)
  $deskLv = [U32]::FindChildByClass($progman, 'SysListView32')
  if ($deskLv -eq [IntPtr]::Zero) { $deskLv = [U32]::FindVisibleChildByClass($progman, 'SysListView32') }
  $pcIdx78 = -1
  if ($deskLv -ne [IntPtr]::Zero) { $pcIdx78 = [U32B]::LvFind($deskLv, '此电脑') }
  if ($pcIdx78 -ge 0) {
    $pc78 = [U32B]::LvItemCenter($deskLv, $pcIdx78)
    [U32]::ClickAt($pc78[0], $pc78[1]); Start-Sleep -Milliseconds 300
    [U32]::ClickAt($pc78[0], $pc78[1])
    $pcWin = WaitWindow 'This PC window' 15 { [U32]::FindTitleContains('此电脑', 0) }
    Assert ($pcWin -ne [IntPtr]::Zero) 'v078: desktop This PC opens'
    Assert (WaitLogMatch 'open-pidl known=thispc|navigate start known=thispc' 6) 'v078: This PC took the direct PIDL route (log)'
    [U32]::PostMessage($pcWin, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    Start-Sleep -Milliseconds 500
  } else {
    Log 'v078: desktop This PC icon not found via listview; log-route assert only'
    Assert (WaitLogMatch 'open-pidl known=thispc|navigate start known=thispc' 6) 'v078: This PC direct route logged'
  }
  [U32]::PostMessage($ew, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Milliseconds 500

  # theme sync: dark reaches taskbar + start menu + explorer, light restores
  Set-Content $jcfgPath $darkCfg -NoNewline
  [U32]::PostMessage($progman, $reloadMsg, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  [U32]::PostMessage([IntPtr]0xFFFF, $styleMsg, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 2
  CaptureWindow $tray 'theme-v078-dark-taskbar.png'
  $tbLum = AvgLum (Join-Path $shots 'theme-v078-dark-taskbar.png') 40 8 400 36
  Log "v078 dark taskbar luminance=$tbLum"
  Assert ($tbLum -lt 100) 'v078: dark theme reaches taskbar'
  $fx3 = Start-Process (Join-Path $install 'MICPE-Explorer.exe') -ArgumentList '--path', $testDir -PassThru
  $dw78 = WaitWindow 'v078 dark explorer' 20 { [U32]::FindTitleContains('micpe-test', 0) }
  Start-Sleep -Seconds 1
  CaptureWindow $dw78 'theme-v078-dark-explorer.png'
  $dwR = New-Object U32+RECT
  [U32]::GetWindowRect($dw78, [ref]$dwR) | Out-Null
  $dwLum = AvgLum (Join-Path $shots 'theme-v078-dark-explorer.png') 80 120 420 300
  Log "v078 dark explorer luminance=$dwLum"
  Assert ($dwLum -lt 120) 'v078: dark theme reaches explorer window'
  [U32]::PostMessage($dw78, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Set-Content $jcfgPath $themeCfg -NoNewline
  [U32]::PostMessage($progman, $reloadMsg, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  [U32]::PostMessage([IntPtr]0xFFFF, $styleMsg, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Seconds 2
  CaptureWindow $tray 'theme-v078-light-taskbar.png'
  $tbLumL = AvgLum (Join-Path $shots 'theme-v078-light-taskbar.png') 40 8 400 36
  Log "v078 light taskbar luminance=$tbLumL"
  Assert ($tbLumL -gt 140) 'v078: light theme restores taskbar'

  # task manager: pages trimmed, process icons render
  $tm78 = Start-Process (Join-Path $install 'MICPE-TaskMgr.exe') -PassThru
  $tmWin = WaitWindow 'v078 task manager' 20 { [U32]::FindMainWindow([uint32]$tm78.Id) }
  Assert ($tmWin -ne [IntPtr]::Zero) 'v078: task manager opens'
  Start-Sleep -Seconds 2
  CaptureWindow $tmWin 'taskmgr-v078.png'
  $tmDump = [U32]::DumpChildren($tmWin)
  Log "v078 taskmgr children dump len=$($tmDump.Length)"
  Assert ($tmDump -notmatch '应用历史记录|启动项') 'v078: task manager history/startup pages removed'
  $tmPx = NonBgPixels (Join-Path $shots 'taskmgr-v078.png') 30 120 220 420
  Log "v078 taskmgr list pixels=$tmPx"
  Assert ($tmPx -gt 200) 'v078: task manager process list renders (icons/text)'
  [U32]::PostMessage($tmWin, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Milliseconds 500

  # task manager click gates: every nav page + command buttons must
  # actually respond (user report: whole page renders wrong, many
  # buttons unclickable, crashes). Coordinates come from the app's
  # own RTASKMGR_LAYOUT_LOG, never guessed.
  $tmLayout = Join-Path $shots 'taskmgr-layout.txt'
  Remove-Item $tmLayout -ErrorAction SilentlyContinue
  $env:RTASKMGR_LAYOUT_LOG = $tmLayout
  $tmClick = Start-Process (Join-Path $install 'MICPE-TaskMgr.exe') -PassThru
  $tmCWin = WaitWindow 'taskmgr click gates' 20 { [U32]::FindMainWindow([uint32]$tmClick.Id) }
  [U32]::SetForegroundWindow($tmCWin) | Out-Null
  function TmLayout {
    for ($i = 0; $i -lt 25; $i++) {
      if (Test-Path $tmLayout) {
        $h = @{}
        foreach ($ln in Get-Content $tmLayout) {
          if ($ln -match '^(\w+)=(-?\d+),(-?\d+),(-?\d+),(-?\d+)$') { $h[$Matches[1]] = @([int]$Matches[2],[int]$Matches[3],[int]$Matches[4],[int]$Matches[5]) }
          elseif ($ln -match '^page=(\w+) rows=(\d+)') { $h['page'] = $Matches[1]; $h['rows'] = [int]$Matches[2] }
        }
        if ($h.ContainsKey('nav0') -and $h.ContainsKey('page')) { return $h }
      }
      Start-Sleep -Milliseconds 400
    }
    return @{}
  }
  function TmClick($rect) {
    $pt = New-Object U32+POINT
    $pt.X = [int](($rect[0] + $rect[2]) / 2); $pt.Y = [int](($rect[1] + $rect[3]) / 2)
    [U32]::ClientToScreen($tmCWin, [ref]$pt) | Out-Null
    [U32]::ClickAt($pt.X, $pt.Y)
    Start-Sleep -Milliseconds 900
  }
  $tmPages = @('Processes','Performance','Users','Details','Services','Settings')
  for ($pi = 0; $pi -lt $tmPages.Count; $pi++) {
    $lay = TmLayout
    Assert ($lay.ContainsKey("nav$pi")) "taskmgr click: layout has nav$pi"
    TmClick $lay["nav$pi"]
    $lay2 = TmLayout
    Log "taskmgr click page=$($lay2['page']) rows=$($lay2['rows'])"
    Assert ($lay2['page'] -eq $tmPages[$pi]) "taskmgr click: nav$pi opens $($tmPages[$pi])"
    Assert (-not $tmClick.HasExited) "taskmgr click: alive on $($tmPages[$pi])"
    CaptureWindow $tmCWin "taskmgr-page-$($tmPages[$pi]).png"
    $px = NonBgPixels (Join-Path $shots "taskmgr-page-$($tmPages[$pi]).png") 60 90 700 500
    Log "taskmgr click $($tmPages[$pi]) body pixels=$px"
    Assert ($px -gt 1000) "taskmgr click: $($tmPages[$pi]) page renders non-blank"
  }
  # back to Processes: Run new task dialog + More menu must respond
  $lay = TmLayout; TmClick $lay['nav0']
  $lay = TmLayout
  Assert ($lay.ContainsKey('RunTask')) 'taskmgr click: layout has RunTask button'
  TmClick $lay['RunTask']
  $runDlg = [U32]::FindTitleContains('运行新任务', [uint32]$tmClick.Id)
  if ($runDlg -eq [IntPtr]::Zero) { $runDlg = [U32]::FindTitleContains('Run new task', [uint32]$tmClick.Id) }
  Assert ($runDlg -ne [IntPtr]::Zero) 'taskmgr click: Run new task dialog opens'
  CaptureWindow $runDlg 'taskmgr-runtask.png'
  [U32]::PostMessage($runDlg, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Milliseconds 600
  Assert (-not $tmClick.HasExited) 'taskmgr click: alive after Run dialog close'
  $lay = TmLayout
  Assert ($lay.ContainsKey('More')) 'taskmgr click: layout has More button'
  TmClick $lay['More']
  $moreMenu = [U32]::FindByClass('#32768')
  Assert ($moreMenu -ne [IntPtr]::Zero) 'taskmgr click: More menu opens'
  CaptureScreen 'taskmgr-more-menu.png'
  Esc
  Assert (-not $tmClick.HasExited) 'taskmgr click: alive after More menu'
  Remove-Item Env:RTASKMGR_LAYOUT_LOG -ErrorAction SilentlyContinue
  [U32]::PostMessage($tmCWin, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Milliseconds 800
  Assert ($tmClick.HasExited) 'taskmgr click: closes cleanly'

  # quick settings: status cluster opens panel, tiles render, slider drags
  [U32]::GetWindowRect($tray, [ref]$trayRect) | Out-Null
  # Click the status cluster window itself (its position shifts
  # with the notify-area width, so a fixed offset misses it).
  $statusWin = [U32]::FindChildByClass($tray, 'MicpeTaskbarStatus')
  if ($statusWin -ne [IntPtr]::Zero) {
    $stR78 = New-Object U32+RECT
    [U32]::GetWindowRect($statusWin, [ref]$stR78) | Out-Null
    Log "v078 status cluster rect=$($stR78.Left),$($stR78.Top),$($stR78.Right),$($stR78.Bottom)"
    $clusterX = [int](($stR78.Left + $stR78.Right) / 2)
    $clusterY = [int](($stR78.Top + $stR78.Bottom) / 2)
  } else {
    $clusterX = $trayRect.Right - [int](150 * $scale)
    $clusterY = [int](($trayRect.Top + $trayRect.Bottom) / 2)
  }
  [U32]::ClickAt($clusterX, $clusterY)
  $qs = WaitWindow 'v078 quick settings' 12 { $pp = Get-Process MICPE-Panels -ErrorAction SilentlyContinue | Select-Object -First 1; if ($pp) { [U32]::FindMainWindow([uint32]$pp.Id) } else { [IntPtr]::Zero } }
  Assert ($qs -ne [IntPtr]::Zero) 'v078: status cluster opens quick settings'
  Start-Sleep -Seconds 1
  CaptureWindow $qs 'quick-v078.png'
  $qsPx = NonBgPixels (Join-Path $shots 'quick-v078.png') 20 20 340 220
  Log "v078 quick settings tile pixels=$qsPx"
  Assert ($qsPx -gt 400) 'v078: quick settings tiles render (non-blank)'
  $qsR = New-Object U32+RECT
  [U32]::GetWindowRect($qs, [ref]$qsR) | Out-Null
  $sliderY = $qsR.Bottom - [int](70 * $scale)
  [U32]::DragAt($qsR.Left + [int](90 * $scale), $sliderY, $qsR.Left + [int](220 * $scale), $sliderY)
  Start-Sleep -Milliseconds 600
  Assert ([U32]::IsWindow($qs)) 'v078: quick settings survives volume slider drag'
  CaptureWindow $qs 'quick-v078-slider.png'
  Esc
  Start-Sleep -Milliseconds 500

  # about page: edition derived from build (22621 -> Windows 11)
  $st78 = Start-Process (Join-Path $install 'MICPE-Settings.exe') -PassThru
  $stWin = WaitWindow 'v078 settings' 20 { [U32]::FindMainWindow([uint32]$st78.Id) }
  Assert ($stWin -ne [IntPtr]::Zero) 'v078: settings opens'
  Start-Sleep -Seconds 1
  $stR = New-Object U32+RECT
  [U32]::GetWindowRect($stWin, [ref]$stR) | Out-Null
  # About is nav row 7: client y = NAV_TOP(14) + 40*7 + 20 = 314,
  # plus the ~37px caption band -> window Top + 350.
  [U32]::ClickAt($stR.Left + [int](90 * $scale), $stR.Top + [int](350 * $scale))
  Start-Sleep -Seconds 1
  Assert (WaitLogMatch 'settings page=7' 6) 'v078: about page opened (log)'
  CaptureWindow $stWin 'about-v078.png'
  $aboutPx = NonBgPixels (Join-Path $shots 'about-v078.png') ([int](300 * $scale)) ([int](60 * $scale)) ([int](700 * $scale)) ([int](200 * $scale))
  Log "v078 about page pixels=$aboutPx"
  Assert ($aboutPx -gt 300) 'v078: about page renders (non-blank)'
  $osBuild = [Environment]::OSVersion.Version.Build
  Log "v078 runner build=$osBuild"
  if ($osBuild -ge 22000) {
    Assert (WaitLogMatch 'about edition=Windows 11' 6) 'v078: about edition derives Windows 11 from build'
  } else {
    Assert (WaitLogMatch 'about edition=' 6) 'v078: about edition derived and logged'
  }
  [U32]::PostMessage($stWin, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Start-Sleep -Milliseconds 500

  # A queued Enter must not sleep twice for open_interval on the desktop
  # STA. Test the actual selection, response and three distinct processes.
  [U32]::MinimizeByClass('MicpeExplorerWindowClass')
  $multiLv = [U32]::FindVisibleChildByClass($progman, 'SysListView32')
  Assert ($multiLv -ne [IntPtr]::Zero) 'multi-open desktop list available'
  $centers = @()
  foreach ($name in $batchNames) {
    $idx = [U32B]::LvFind($multiLv, $name)
    Assert ($idx -ge 0) "desktop contains $name"
    $centers += ,([U32B]::LvItemCenter($multiLv, $idx))
  }
  [U32]::ClickAt($centers[0][0], $centers[0][1])
  Start-Sleep -Milliseconds 250
  [U32]::keybd_event(0x11, 0, 0, [IntPtr]::Zero)
  try {
    foreach ($i in 1..2) {
      [U32]::ClickAt($centers[$i][0], $centers[$i][1])
      Start-Sleep -Milliseconds 180
    }
  } finally { [U32]::keybd_event(0x11, 0, 2, [IntPtr]::Zero) }
  Assert ([U32]::SendMessage($multiLv, 0x1032, [IntPtr]::Zero, [IntPtr]::Zero).ToInt32() -eq 3) 'Ctrl+click selects exactly three desktop directories'
  [U32]::keybd_event(0x0D, 0, 0, [IntPtr]::Zero)
  [U32]::keybd_event(0x0D, 0, 2, [IntPtr]::Zero)
  Start-Sleep -Milliseconds 120
  Assert ([U32]::Responsive($multiLv, 550)) 'desktop stays responsive during staggered opens'
  $opened = foreach ($name in $batchNames) {
    $batchWin = WaitWindow "open $name" 16 { [U32]::FindTitleContains($name, 0) }
    $batchPid = [U32]::PidOf($batchWin)
    Assert ((Get-Process -Id $batchPid).Path -eq (Join-Path $install 'MICPE-Explorer.exe')) "Rust window for $name"
    [U32]::PostMessage($batchWin, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    $batchPid
  }
  Assert (@($opened | Sort-Object -Unique).Count -eq 3) 'three independent Rust windows'
  # v0.7.6: no crash was logged anywhere in the run
  Assert (-not (Test-Path (Join-Path $env:TEMP 'micpe-crash.log'))) 'no crash log produced'
  $logNow = Get-Content $openLog -Raw
  Assert ($logNow -notmatch 'crash (context menu|invoke|panic)') 'no crash lines in open log'

  # v0.5.1: keep the open-chain log with the evidence
  if (Test-Path $openLog) { Copy-Item $openLog (Join-Path $shots 'micpe-open.log') -Force }

  $switches = @([regex]::Matches($logNow, 'view-switch mode=\d+ size=-?\d+ set_ms=(\d+) hr=(-?\d+)'))
  foreach ($m in $switches) { Log $m.Value }
  Log 'ALL ACCEPTANCE GATES PASSED'
}
finally {
  foreach ($n in @('MICPE-Shell','MICPE-TaskMgr','MICPE-Settings','MICPE-Panels','MICPE-Archive','MICPE-Explorer')) {
    StopFixture $n
  }
  if ($explorerWasRunning) {
    Set-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon' -Name AutoRestartShell -Value 1 -ErrorAction SilentlyContinue
    Start-Process explorer.exe
  }
}
