// SPDX-License-Identifier: GPL-3.0-or-later
using System.Text.Json;

namespace FanControl.NoCue;

// One reader per plugin instance. Neither I/O nor reconnects run on the host's
// update thread. A new plugin session never sees a late reply from an old one.
internal sealed class Feed(Func<CancellationToken, Task<Stream>> connect, Func<long> now, AirflowProfile? profile) : IDisposable
{
    internal Feed(Func<CancellationToken, Task<Stream>> connect, Func<long> now)
        : this(connect, now, AirflowProfile.Default) { }

    internal const int LifetimeMs = 3000;
    private sealed record Sample(long At, Temperatures Values, Requests Requests, Detected Detected, string? Problem);
    private readonly Airflow airflow = new(profile);
    public bool InvalidProfile { get; } = profile == null;
    private readonly Sources sources = new();
    private readonly CancellationTokenSource stop = new();
    private Sample? latest;
    private string unavailable = "Waiting for a verified noCUE service report.";
    private bool closed;

    internal Task? Worker { get; private set; }

    private Sample? Latest
    {
        get
        {
            var sample = Volatile.Read(ref latest);
            if (Volatile.Read(ref closed) || sample == null || now() - sample.At is < 0 or >= LifetimeMs)
                return default;
            return sample;
        }
    }

    public Temperatures Current => Latest?.Values ?? default;

    public float? Automatic()
    {
        var sample = Latest;
        if (Volatile.Read(ref closed)) return null;
        return sample?.Detected.Maximum(sample.Requests) ?? 100;
    }

    // No exception text, serial numbers, USB paths or profile data in the host log.
    public string Diagnostic()
    {
        if (InvalidProfile) return "Invalid FanControl.NoCue.json. Fix or remove it and restart Fan Control.";
        var sample = Latest;
        if (sample != null) return sample.Problem ?? sample.Detected.Describe(sample.Values);
        return Volatile.Read(ref latest) == null ? Volatile.Read(ref unavailable) :
            "No fresh noCUE report for three seconds. All requests at 100%.";
    }

    public float? Demand(Func<Requests, int> select)
    {
        var requests = Latest?.Requests ?? Requests.Full;
        if (Volatile.Read(ref closed)) return null;
        return select(requests);
    }

    // Fan Control owns the outputs. Its plugin API has no way to reset another
    // provider's control. Separate, explicitly labelled curve inputs let a Max
    // mix request full airflow even on hosts that hold the last missing input.
    public float? Curve(bool coolant)
    {
        var sample = Current;
        float? input = coolant ? sample.Coolant : sample.Psu;
        if (Volatile.Read(ref closed)) return null;
        if (input == null) return 100;
        return sample.Emergency ? Math.Max(100, input.Value) : input;
    }

    public void Start()
    {
        if (closed || Worker != null) return;
        var token = stop.Token;
        Worker = Task.Run(() => Run(token));
    }

    public void Dispose()
    {
        if (closed) return;
        Volatile.Write(ref closed, true);
        stop.Cancel();
        if (Worker == null)
            stop.Dispose();
        else
            _ = Worker.ContinueWith(_ => stop.Dispose(), TaskScheduler.Default);
    }

    private async Task Run(CancellationToken token)
    {
        while (!token.IsCancellationRequested)
        {
            try
            {
                using var pipe = await connect(token).ConfigureAwait(false);
                await Listen(pipe, token).ConfigureAwait(false);
            }
            catch (Exception e) when (e is IOException or UnauthorizedAccessException or TimeoutException
                                      or OperationCanceledException or InvalidDataException or JsonException)
            {
                Volatile.Write(ref unavailable, e switch
                {
                    UnauthorizedAccessException => "Cannot verify or access the noCUE service. Check service permissions.",
                    InvalidDataException => "Incompatible noCUE protocol or message. Update the plugin and service together.",
                    JsonException => "Invalid noCUE report. Check the service version.",
                    OperationCanceledException => "No fresh noCUE report for three seconds. All requests at 100%.",
                    _ => "Connection unavailable. Check that the installed noCUE service is running."
                });
            }
            if (token.IsCancellationRequested) return;
            try { await Task.Delay(1000, token).ConfigureAwait(false); }
            catch (OperationCanceledException) { return; }
        }
    }

    internal async Task Listen(Stream pipe, CancellationToken token)
    {
        try
        {
            using var deadline = CancellationTokenSource.CreateLinkedTokenSource(token);
            long started = now();
            deadline.CancelAfter(LifetimeMs);
            await Wire.Greet(pipe, deadline.Token).ConfigureAwait(false);
            while (true)
            {
                // A pause/resume or stalled read must discard the entire connection
                // including any queued frames. Config traffic cannot renew a reading.
                var json = await Wire.ReadState(pipe, deadline.Token).ConfigureAwait(false);
                if (now() - started is < 0 or >= LifetimeMs) throw new TimeoutException();
                var temperatures = sources.Read(json);
                long received = now();
                deadline.Token.ThrowIfCancellationRequested();
                if (received - started is < 0 or >= LifetimeMs) throw new TimeoutException();
                Volatile.Write(ref latest, new Sample(received, temperatures, airflow.Next(temperatures, received),
                    sources.Detected, sources.Problem));
                started = received;
                deadline.CancelAfter(LifetimeMs);
            }
        }
        finally
        {
            Volatile.Write(ref latest, null);
            airflow.Reset();
        }
    }
}
