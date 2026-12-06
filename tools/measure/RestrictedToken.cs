// Starts a command line with a restricted copy of the caller's token:
// the Administrators group deny-only, every privilege but SeChangeNotify
// dropped, medium integrity. Used by Measure-Scene.ps1 -Restricted, so a
// run started from an elevated shell does not give the title admin rights.
// (On the built-in Administrator account there is no unelevated token to
// ask Windows for, and `runas /trustlevel` keeps high integrity.)
using System;
using System.Runtime.InteropServices;

public static class LarpRestricted
{
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool OpenProcessToken(IntPtr process, uint access, out IntPtr token);
    [DllImport("kernel32.dll")]
    static extern IntPtr GetCurrentProcess();
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool CreateRestrictedToken(IntPtr token, uint flags, uint disableCount, SidAndAttributes[] disable,
        uint deleteCount, IntPtr delete, uint restrictCount, IntPtr restrict, out IntPtr newToken);
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool ConvertStringSidToSid(string sid, out IntPtr psid);
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool SetTokenInformation(IntPtr token, int infoClass, ref MandatoryLabel label, int length);
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool GetTokenInformation(IntPtr token, int infoClass, IntPtr buffer, int length, out int returned);
    [DllImport("advapi32.dll")]
    static extern uint GetLengthSid(IntPtr sid);
    [DllImport("advapi32.dll")]
    static extern IntPtr GetSidSubAuthority(IntPtr sid, uint index);
    [DllImport("advapi32.dll")]
    static extern IntPtr GetSidSubAuthorityCount(IntPtr sid);
    [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern bool CreateProcessAsUser(IntPtr token, string app, string cmd, IntPtr pa, IntPtr ta, bool inherit,
        uint flags, IntPtr env, string dir, ref StartupInfo si, out ProcessInformation pi);

    [StructLayout(LayoutKind.Sequential)]
    public struct SidAndAttributes { public IntPtr Sid; public uint Attributes; }
    [StructLayout(LayoutKind.Sequential)]
    public struct MandatoryLabel { public SidAndAttributes Label; }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct StartupInfo
    {
        public int cb; public string reserved, desktop, title;
        public int x, y, xSize, ySize, xChars, yChars, fill, flags;
        public short show, reserved2; public IntPtr reserved3, stdIn, stdOut, stdErr;
    }
    [StructLayout(LayoutKind.Sequential)]
    public struct ProcessInformation { public IntPtr process, thread; public int pid, tid; }

    const uint TOKEN_ACCESS = 0x0001 | 0x0002 | 0x0008 | 0x0080 | 0x0100;
    const uint DISABLE_MAX_PRIVILEGE = 0x1;
    const int TokenIntegrityLevel = 25;
    const uint SE_GROUP_INTEGRITY = 0x20;
    const uint CREATE_NEW_CONSOLE = 0x10;

    /// Starts `commandLine` under the restricted token; returns its process id.
    public static int Start(string commandLine)
    {
        IntPtr token;
        if (!OpenProcessToken(GetCurrentProcess(), TOKEN_ACCESS, out token))
            throw new Exception("OpenProcessToken failed: " + Marshal.GetLastWin32Error());
        IntPtr admins;
        ConvertStringSidToSid("S-1-5-32-544", out admins);
        var disable = new[] { new SidAndAttributes { Sid = admins } };
        IntPtr restricted;
        if (!CreateRestrictedToken(token, DISABLE_MAX_PRIVILEGE, 1, disable, 0, IntPtr.Zero, 0, IntPtr.Zero, out restricted))
            throw new Exception("CreateRestrictedToken failed: " + Marshal.GetLastWin32Error());
        IntPtr medium;
        ConvertStringSidToSid("S-1-16-8192", out medium);
        var label = new MandatoryLabel { Label = new SidAndAttributes { Sid = medium, Attributes = SE_GROUP_INTEGRITY } };
        if (!SetTokenInformation(restricted, TokenIntegrityLevel, ref label, Marshal.SizeOf(label) + (int)GetLengthSid(medium)))
            throw new Exception("SetTokenInformation failed: " + Marshal.GetLastWin32Error());
        var si = new StartupInfo();
        si.cb = Marshal.SizeOf(si);
        ProcessInformation pi;
        if (!CreateProcessAsUser(restricted, null, commandLine, IntPtr.Zero, IntPtr.Zero, false, CREATE_NEW_CONSOLE,
                IntPtr.Zero, null, ref si, out pi))
            throw new Exception("CreateProcessAsUser failed: " + Marshal.GetLastWin32Error());
        return pi.pid;
    }

    /// The integrity level RID of a process (0x2000 medium, 0x3000 high), or -1.
    public static int Integrity(IntPtr process)
    {
        IntPtr token;
        if (!OpenProcessToken(process, 0x0008, out token)) return -1;
        IntPtr buffer = Marshal.AllocHGlobal(256);
        try
        {
            int returned;
            if (!GetTokenInformation(token, TokenIntegrityLevel, buffer, 256, out returned)) return -1;
            IntPtr sid = Marshal.ReadIntPtr(buffer);
            int count = Marshal.ReadByte(GetSidSubAuthorityCount(sid));
            return Marshal.ReadInt32(GetSidSubAuthority(sid, (uint)(count - 1)));
        }
        finally { Marshal.FreeHGlobal(buffer); }
    }
}
