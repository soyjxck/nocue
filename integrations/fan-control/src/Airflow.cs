// SPDX-License-Identifier: GPL-3.0-or-later
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace FanControl.NoCue;

internal readonly record struct Point(int C, int Percent);

internal sealed record AirflowProfile(int Version, int HoldSeconds, int FanFloor, Point[] Coolant, Point[] Psu)
{
    public static readonly AirflowProfile Default = new(1, 5, 35,
        [new(28, 35), new(35, 50), new(40, 75), new(45, 100)],
        [new(32, 35), new(45, 50), new(58, 75), new(70, 100)]);

    private static readonly JsonSerializerOptions Options = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        RespectRequiredConstructorParameters = true,
        RespectNullableAnnotations = true,
        AllowDuplicateProperties = false,
        UnmappedMemberHandling = JsonUnmappedMemberHandling.Disallow,
        MaxDepth = 8
    };

    public static AirflowProfile? Load()
    {
        // Some hosts load plugin assemblies from bytes. In that case use the
        // host's Plugins directory, never the process's working directory.
        var directory = Path.GetDirectoryName(typeof(NoCuePlugin).Assembly.Location);
        if (string.IsNullOrEmpty(directory)) directory = Path.Combine(AppContext.BaseDirectory, "Plugins");
        return Load(Path.Combine(directory, "FanControl.NoCue.json"));
    }

    // One read at plugin initialisation. Missing means built-in curves.
    // A present but unreadable or incompatible profile must not reduce demand.
    internal static AirflowProfile? Load(string path)
    {
        try
        {
            using var file = File.OpenRead(path);
            Span<byte> buffer = stackalloc byte[4097];
            int count = file.ReadAtLeast(buffer, buffer.Length, throwOnEndOfStream: false);
            if (count == buffer.Length) return null;
            var json = buffer[..count];
            var profile = JsonSerializer.Deserialize<AirflowProfile>(
                json.StartsWith(Encoding.UTF8.Preamble) ? json[3..] : json, Options);
            return profile is { Version: 1, HoldSeconds: >= 1 and <= 30, FanFloor: >= 30 and <= 100 } &&
                   Valid(profile.Coolant, 45) && Valid(profile.Psu, 70) ? profile : null;
        }
        catch (FileNotFoundException) { return Default; }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or JsonException) { return null; }
    }

    private static bool Valid(Point[] points, int maximum)
    {
        int last = 0, floor = 30;
        if (points.Length != 4) return false;
        foreach (var point in points)
        {
            if (point.C <= last || point.C > maximum || point.Percent < floor || point.Percent > 100)
                return false;
            last = point.C;
            floor = point.Percent;
        }
        return floor == 100;
    }

    internal static int Interpolate(Point[] points, float? input)
    {
        if (input is not float c || !float.IsFinite(c) || c < 1) return 100;
        Point start = points[0];
        if (c <= start.C) return start.Percent;
        foreach (var end in points.AsSpan(1))
        {
            if (c <= end.C)
                return start.Percent + (int)Math.Ceiling(((double)c - start.C) *
                    (end.Percent - start.Percent) / (end.C - start.C));
            start = end;
        }
        return 100;
    }
}

internal readonly record struct Requests(int Coolant, int Psu, int Fan)
{
    public static readonly Requests Full = new(100, 100, 100);
}

// Single writer on the pipe task. Sensor reads on the host thread consume a
// complete snapshot, so polling more frequently cannot accelerate a decline.
internal sealed class Airflow(AirflowProfile? profile)
{
    private readonly Ramp coolant = new(), psu = new(), fan = new();
    private long? previous;

    public void Reset()
    {
        previous = null;
        coolant.Reset();
        psu.Reset();
        fan.Reset();
    }

    public Requests Next(Temperatures values, long now)
    {
        if (profile == null || values.Emergency)
        {
            Reset();
            return Requests.Full;
        }
        if (previous is long last && now - last is < 0 or >= Feed.LifetimeMs) Reset();
        previous = now;
        int hold = profile.HoldSeconds * 1000;
        return new(
            coolant.Next(AirflowProfile.Interpolate(profile.Coolant, values.Coolant), now, hold),
            psu.Next(AirflowProfile.Interpolate(profile.Psu, values.Psu), now, hold),
            fan.Next(values.FanTarget is >= 0 and <= 100 ? Math.Max(profile.FanFloor, values.FanTarget.Value) : 100,
                now, hold));
    }

    // Rises are immediate. Require a sustained drop of at least two points
    // before ramping down. Once moving, allow the last one-point step.
    private sealed class Ramp
    {
        private double current = 100;
        private long? decliningSince;
        private long last;

        public void Reset()
        {
            current = 100;
            decliningSince = null;
        }

        public int Next(int target, long now, int hold)
        {
            if (target >= current)
            {
                current = target;
                decliningSince = null;
            }
            else if (decliningSince == null && current - target >= 2)
                decliningSince = now;
            else if (decliningSince is long since)
            {
                long elapsed = now - since;
                if (elapsed < hold && current - target < 2) decliningSince = null;
                else if (elapsed > hold)
                {
                    double step = Math.Min(now - last, elapsed - hold) * 0.003;
                    current = Math.Max(target, current - step);
                    if (current == target) decliningSince = null;
                }
            }
            last = now;
            return (int)Math.Ceiling(current);
        }
    }
}
