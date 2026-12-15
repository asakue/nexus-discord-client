param(
  [string]$Out = "ui-now.png",
  [string]$Mode = "none",   # none | hscan | vscan
  [int]$At = 0              # y for hscan, x for vscan (0 = middle)
)
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public class Shot {
  public delegate bool Cb(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool EnumWindows(Cb cb, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  public struct RECT { public int L,T,R,B; }
  public static List<IntPtr> All() {
    var l = new List<IntPtr>();
    EnumWindows((h, p) => { l.Add(h); return true; }, IntPtr.Zero);
    return l;
  }
}
"@
[Shot]::SetProcessDPIAware() | Out-Null
$proc = Get-Process nexus -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $proc) { Write-Output "nexus is not running"; exit 1 }

function Find-Nexus() {
  $best = [IntPtr]::Zero; $area = 0
  foreach ($h in [Shot]::All()) {
    $pid2 = 0; [Shot]::GetWindowThreadProcessId($h, [ref]$pid2) | Out-Null
    if ($pid2 -ne $proc.Id) { continue }
    $sb = New-Object System.Text.StringBuilder 256
    [Shot]::GetWindowText($h, $sb, 256) | Out-Null
    if ($sb.ToString() -ne 'Nexus') { continue }
    return $h
  }
  return $best
}

$h = Find-Nexus
if ($h -eq [IntPtr]::Zero) { Write-Output "Nexus window not found"; exit 1 }
[Shot]::ShowWindow($h, 9) | Out-Null   # SW_RESTORE
Start-Sleep -Milliseconds 400
[Shot]::SetForegroundWindow($h) | Out-Null
Start-Sleep -Milliseconds 1200

$r = New-Object Shot+RECT
[Shot]::GetWindowRect($h, [ref]$r) | Out-Null
$w = $r.R - $r.L; $hh = $r.B - $r.T
if ($w -lt 200) { Write-Output "window still collapsed: ${w}x${hh}"; exit 1 }

$bmp = New-Object System.Drawing.Bitmap $w, $hh
$g = [System.Drawing.Graphics]::FromImage($bmp)
$hdc = $g.GetHdc()
$ok = [Shot]::PrintWindow($h, $hdc, 2)
$g.ReleaseHdc($hdc)
$bmp.Save($Out)
Write-Output ("{0}: {1}x{2} print={3}" -f $Out, $w, $hh, $ok)

if ($Mode -eq "hscan" -or $Mode -eq "vscan") {
  $limit = if ($Mode -eq "hscan") { $w } else { $hh }
  $fixed = if ($At -gt 0) { $At } else { [int]($limit / 2) }
  $prev = ""; $start = 0
  for ($i = 0; $i -lt $limit; $i += 2) {
    if ($Mode -eq "hscan") { $px = $bmp.GetPixel($i, $fixed) } else { $px = $bmp.GetPixel($fixed, $i) }
    $k = "{0:x2}{1:x2}{2:x2}" -f $px.R, $px.G, $px.B
    if ($k -ne $prev) {
      if ($prev -ne "" -and ($i - $start) -ge 12) { Write-Output ("  {0,5}-{1,5} #{2}" -f $start, $i, $prev) }
      $prev = $k; $start = $i
    }
  }
  if (($limit - $start) -ge 12) { Write-Output ("  {0,5}-{1,5} #{2}" -f $start, $limit, $prev) }
}
$bmp.Dispose()
