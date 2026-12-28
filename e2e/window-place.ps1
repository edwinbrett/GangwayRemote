# Where a process's window with this title is, and whether every taskbar is below it.
param([int]$Owner, [string]$Title)
Add-Type @"
using System; using System.Text; using System.Runtime.InteropServices;
public class P {
  [StructLayout(LayoutKind.Sequential)] public struct Rect { public int L, T, R, B; }
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr c);
  [DllImport("user32.dll")] public static extern IntPtr GetTopWindow(IntPtr p);
  [DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr h, uint c);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out Rect r);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  public static string Find(uint owner, string title) {
    SetProcessDpiAwarenessContext((IntPtr)(-4));
    int bars = 0;
    for (var h = GetTopWindow(IntPtr.Zero); h != IntPtr.Zero; h = GetWindow(h, 2)) {
      if (!IsWindowVisible(h)) continue;
      var name = new StringBuilder(200); GetClassName(h, name, 200);
      if (name.ToString().StartsWith("Shell_") && name.ToString().EndsWith("TrayWnd")) { bars++; continue; }
      uint pid; GetWindowThreadProcessId(h, out pid);
      var text = new StringBuilder(200); GetWindowText(h, text, 200);
      if (pid != owner || text.ToString() != title) continue;
      Rect r; GetWindowRect(h, out r);
      return r.L + "," + r.T + "," + (r.R - r.L) + "," + (r.B - r.T) + " bars above: " + bars;
    }
    return "none";
  }
}
"@
[P]::Find($Owner, $Title)