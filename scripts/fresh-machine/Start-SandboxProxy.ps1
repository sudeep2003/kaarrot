#Requires -Version 5.1
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)] [string] $ListenAddress,
    [Parameter(Mandatory = $true)] [int] $PrefixLength,
    [int] $Port = 8899,
    [Parameter(Mandatory = $true)] [string] $LogFile,
    [Parameter(Mandatory = $true)] [string] $StopFile,
    [int] $MaxHours = 4
)

$ErrorActionPreference = 'Stop'

Add-Type -TypeDefinition @'
using System;
using System.IO;
using System.Net;
using System.Net.Sockets;
using System.Text;
using System.Threading.Tasks;

public static class FreshMachineProxy
{
    static TcpListener listener;
    static uint network;
    static uint mask;
    static string logFile;
    static readonly object logLock = new object();

    public static void Start(string address, int port, int prefixLength, string log)
    {
        IPAddress ip = IPAddress.Parse(address);
        mask = prefixLength == 0 ? 0u : uint.MaxValue << (32 - prefixLength);
        network = ToUInt(ip) & mask;
        logFile = log;
        listener = new TcpListener(ip, port);
        listener.Start();
        Log("listening on " + address + ":" + port + " for " + address + "/" + prefixLength);
        Task.Run(() => AcceptLoop());
    }

    public static void Stop()
    {
        try { listener.Stop(); } catch { }
        Log("stopped");
    }

    static uint ToUInt(IPAddress a)
    {
        byte[] b = a.GetAddressBytes();
        return (uint)(b[0] << 24 | b[1] << 16 | b[2] << 8 | b[3]);
    }

    static void Log(string line)
    {
        lock (logLock)
        {
            File.AppendAllText(logFile, DateTime.Now.ToString("HH:mm:ss") + " " + line + Environment.NewLine);
        }
    }

    static async Task AcceptLoop()
    {
        while (true)
        {
            TcpClient client;
            try { client = await listener.AcceptTcpClientAsync(); }
            catch { return; }
            Task ignored = Handle(client);
        }
    }

    static async Task<string> ReadHead(NetworkStream s)
    {
        byte[] one = new byte[1];
        StringBuilder sb = new StringBuilder();
        while (sb.Length < 16384)
        {
            int n = await s.ReadAsync(one, 0, 1);
            if (n == 0) return null;
            sb.Append((char)one[0]);
            if (sb.Length >= 4 && sb.ToString(sb.Length - 4, 4) == "\r\n\r\n") return sb.ToString();
        }
        return null;
    }

    static async Task Reply(NetworkStream s, string text)
    {
        byte[] b = Encoding.ASCII.GetBytes(text);
        await s.WriteAsync(b, 0, b.Length);
    }

    static async Task<long> Pump(Stream from, Stream to)
    {
        byte[] buffer = new byte[65536];
        long total = 0;
        try
        {
            int n;
            while ((n = await from.ReadAsync(buffer, 0, buffer.Length)) > 0)
            {
                await to.WriteAsync(buffer, 0, n);
                total += n;
            }
        }
        catch { }
        return total;
    }

    static async Task Handle(TcpClient client)
    {
        using (client)
        {
            IPAddress remote = ((IPEndPoint)client.Client.RemoteEndPoint).Address;
            if (remote.AddressFamily != AddressFamily.InterNetwork || (ToUInt(remote) & mask) != network)
            {
                Log("refused a connection from " + remote);
                return;
            }
            NetworkStream cs = client.GetStream();
            string head;
            try { head = await ReadHead(cs); } catch { return; }
            if (head == null) return;
            string first = head.Substring(0, head.IndexOf("\r\n", StringComparison.Ordinal));
            string[] parts = first.Split(' ');
            if (parts.Length < 2 || parts[0] != "CONNECT")
            {
                await Reply(cs, "HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                Log("405 (only HTTPS is proxied): " + first);
                return;
            }
            string target = parts[1];
            int colon = target.LastIndexOf(':');
            int port;
            if (colon <= 0 || !int.TryParse(target.Substring(colon + 1), out port) || port != 443)
            {
                await Reply(cs, "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                Log("403 (port 443 only): " + target);
                return;
            }
            string host = target.Substring(0, colon);
            using (TcpClient upstream = new TcpClient())
            {
                // This compiler cannot await inside a catch, so note the failure first.
                string failure = null;
                try { await upstream.ConnectAsync(host, port); }
                catch (Exception e) { failure = e.Message; }
                if (failure != null)
                {
                    await Reply(cs, "HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    Log("502 " + target + ": " + failure);
                    return;
                }
                await Reply(cs, "HTTP/1.1 200 Connection Established\r\n\r\n");
                NetworkStream us = upstream.GetStream();
                DateTime started = DateTime.Now;
                Task<long> up = Pump(cs, us);
                Task<long> down = Pump(us, cs);
                await Task.WhenAny(up, down);
                upstream.Close();
                client.Close();
                long sent = await up;
                long received = await down;
                Log("CONNECT " + target + " for " + remote + ": " + sent + " B up, " + received + " B down, "
                    + (int)(DateTime.Now - started).TotalSeconds + " s");
            }
        }
    }
}
'@

New-Item -ItemType Directory -Force -Path (Split-Path $LogFile) | Out-Null
Remove-Item $StopFile -ErrorAction SilentlyContinue
[FreshMachineProxy]::Start($ListenAddress, $Port, $PrefixLength, $LogFile)
$deadline = (Get-Date).AddHours($MaxHours)
try {
    while (-not (Test-Path $StopFile) -and (Get-Date) -lt $deadline) { Start-Sleep -Seconds 1 }
} finally {
    [FreshMachineProxy]::Stop()
}
