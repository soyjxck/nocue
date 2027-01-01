// SPDX-License-Identifier: GPL-3.0-or-later
using System.IO.Pipes;
using System.Runtime.InteropServices;
using System.Security.Principal;
using Microsoft.Win32.SafeHandles;

namespace FanControl.NoCue;

// Mirror crates/ipc/src/{pipe,service}.rs. Check the server before sending even
// the greeting, and never let the server impersonate the Fan Control process.
internal static class ServicePipe
{
    public static async Task<Stream> Connect(CancellationToken stop)
    {
        const PipeAccessRights rights = PipeAccessRights.ReadData | PipeAccessRights.WriteData
            | PipeAccessRights.ReadAttributes | PipeAccessRights.Synchronize;
        var pipe = new NamedPipeClientStream(".", "noCUE.Service", rights, PipeOptions.Asynchronous,
            TokenImpersonationLevel.Anonymous, HandleInheritability.None);
        try
        {
            await pipe.ConnectAsync(1000, stop).ConfigureAwait(false);
            if (!GetNamedPipeServerProcessId(pipe.SafePipeHandle, out uint server) || !IsService(server))
                throw new UnauthorizedAccessException("Cannot verify the noCUE service.");
            return pipe;
        }
        catch
        {
            pipe.Dispose();
            throw;
        }
    }

    private static bool IsService(uint server)
    {
        const uint connect = 1, queryStatus = 4, processInfo = 0;
        using var manager = OpenSCManagerW(null, null, connect);
        if (manager.IsInvalid) return false;
        using var service = OpenServiceW(manager, "noCUE", queryStatus);
        return !service.IsInvalid
            && QueryServiceStatusEx(service, processInfo, out var status, (uint)Marshal.SizeOf<ServiceStatus>(), out _)
            && Matches(server, status.ProcessId, status.ServiceType, status.State);
    }

    internal static bool Matches(uint server, uint process, uint type, uint state)
    {
        const uint ownProcess = 0x10, running = 4;
        return server != 0 && server == process && (type & ownProcess) != 0 && state == running;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct ServiceStatus
    {
        public uint ServiceType, State, ControlsAccepted, Win32ExitCode, ServiceExitCode,
            CheckPoint, WaitHint, ProcessId, ServiceFlags;
    }

    private sealed class ServiceHandle : SafeHandleZeroOrMinusOneIsInvalid
    {
        public ServiceHandle() : base(true) { }
        protected override bool ReleaseHandle() => CloseServiceHandle(handle);
    }

    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern bool GetNamedPipeServerProcessId(SafePipeHandle pipe, out uint server);

    [DllImport("advapi32.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
    private static extern ServiceHandle OpenSCManagerW(string? machine, string? database, uint access);

    [DllImport("advapi32.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
    private static extern ServiceHandle OpenServiceW(ServiceHandle manager, string name, uint access);

    [DllImport("advapi32.dll", ExactSpelling = true)]
    private static extern bool QueryServiceStatusEx(ServiceHandle service, uint level, out ServiceStatus status,
        uint size, out uint needed);

    [DllImport("advapi32.dll", ExactSpelling = true)]
    private static extern bool CloseServiceHandle(nint handle);
}
