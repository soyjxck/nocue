// SPDX-License-Identifier: GPL-3.0-or-later
using System.Text.Json;

namespace FanControl.NoCue;

internal readonly record struct Temperatures(float? Coolant, float? Psu, bool Emergency = false, int? FanTarget = null);

// Copy the discovery state into each report. A missing value is only optional
// if the corresponding type of input has never been advertised in this session.
internal readonly record struct Detected(bool Coolant, bool Psu, bool Fans)
{
    public int Maximum(Requests requests)
    {
        if (!Coolant && !Psu && !Fans) return 100;
        return Math.Max(Fans ? requests.Fan : 0,
            Math.Max(Coolant ? requests.Coolant : 0, Psu ? requests.Psu : 0));
    }

    public string Describe(Temperatures values)
    {
        if (values.Emergency) return "Critical alert or cooling emergency. All requests at 100%.";
        if (!Coolant && !Psu && !Fans) return "No sources detected. Check Sensors in noCUE. Automatic request at 100%.";
        static string Status(bool seen, bool ready) => !seen ? "not detected" : ready ? "ready" : "missing or invalid";
        return $"Coolant {Status(Coolant, values.Coolant.HasValue)}, PSU {Status(Psu, values.Psu.HasValue)}, " +
               $"fan targets {Status(Fans, values.FanTarget.HasValue)}.";
    }
}

// SystemState from crates/core/src/state.rs. Keep the identities local, so Fan
// Control profiles contain neither serial numbers nor USB paths.
internal sealed class Sources
{
    private sealed record Device(string Id, string Kind, bool Connected, bool NeedsConsent = false, string? Cooling = null);
    private sealed record Sensor(string Id, string Kind, string Name);
    private sealed record Channel(string DeviceId, string Key, string Kind, int? Target);
    private sealed record Alert(string Level);
    private sealed record State(string Cooling, Device[] Devices, Sensor[] Sensors,
        Dictionary<string, double?> Values, Alert[] Alerts, Channel[]? Channels = null);

    private static readonly JsonSerializerOptions Options = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        RespectRequiredConstructorParameters = true,
        RespectNullableAnnotations = true,
        AllowDuplicateProperties = false,
        MaxDepth = 32
    };

    // Remember which inputs existed across reconnects. Losing the hotter
    // device must not quietly turn into an apparently cooler sample.
    private sealed record Input(string Owner, string? Kind, int Max, string? ExpectedName = null);
    private readonly Dictionary<string, Input> coolant = [];
    private readonly Dictionary<string, Input> supplies = [];
    private readonly HashSet<(string Device, string Key)> fans = [];
    public Detected Detected => new(coolant.Count > 0, supplies.Count > 0, fans.Count > 0);
    public string? Problem { get; private set; }

    public Temperatures Read(byte[] json)
    {
        var state = JsonSerializer.Deserialize<State>(json, Options) ?? throw new JsonException();
        Problem = null;
        if (state.Cooling is not ("normal" or "disconnected" or "critical" or "failsafe") ||
            state.Alerts.Any(alert => alert?.Level is not ("info" or "warning" or "critical")))
        {
            Problem = state.Cooling == "blocked"
                ? "Cooling is blocked. Check noCUE for conflicting software. All requests at 100%."
                : "Unknown cooling or alert state. Check the service version. All requests at 100%.";
            return default;
        }

        var devices = new Dictionary<string, Device>();
        var sensors = new Dictionary<string, Sensor>();
        foreach (var device in state.Devices)
        {
            if (device == null || !devices.TryAdd(device.Id, device)) throw new JsonException();
            if (device.Kind == "powerSupply" && (device.Id.StartsWith("psu-hid:", StringComparison.Ordinal)
                || device.Id.StartsWith("psu-axi:", StringComparison.Ordinal)))
            {
                // Require both physical inputs even when a combined reading exists.
                Remember(supplies, device.Id + "/temperature.vrm", new(device.Id, "powerSupply", 150));
                Remember(supplies, device.Id + "/temperature.case", new(device.Id, "powerSupply", 125));
            }
        }
        foreach (var sensor in state.Sensors)
        {
            if (sensor == null || !sensors.TryAdd(sensor.Id, sensor)) throw new JsonException();
            int slash = sensor.Id.IndexOf('/');
            if (slash < 1) continue; // Ignore the first cooler's cooler.coolant alias.
            string owner = sensor.Id[..slash];
            string part = sensor.Id[(slash + 1)..];
            if (part == "coolant")
            {
                // The XC7 thermometer works independently of controlled coolers.
                // Its owner switches between screen and lights with the display setting.
                string? kind = owner.StartsWith("lcd:", StringComparison.Ordinal) ? null :
                    owner.StartsWith("coolit:", StringComparison.Ordinal) ? "accessory" : "cooler";
                Remember(coolant, sensor.Id, new(owner, kind, 100));
            }
            else if (owner.StartsWith("link-hub:", StringComparison.Ordinal) &&
                     part.Length == "link-0000000000000000-temperature".Length &&
                     part.StartsWith("link-", StringComparison.Ordinal) &&
                     part.EndsWith("-temperature", StringComparison.Ordinal) &&
                     !part.AsSpan(5, 16).ContainsAnyExcept("0123456789abcdef") &&
                     sensor.Name is "HX1000i temperature" or "HX1200i temperature" or "HX1500i temperature")
                Remember(supplies, sensor.Id, new(owner, "cooler", 125, sensor.Name));
        }

        float? Hottest(Dictionary<string, Input> seen)
        {
            double hottest = 0;
            foreach (var (id, input) in seen)
            {
                if (!devices.TryGetValue(input.Owner, out var device) || !device.Connected || device.NeedsConsent ||
                    (input.Kind != null && device.Kind != input.Kind) || (input.Kind == "cooler" && state.Cooling == "disconnected") ||
                    !sensors.TryGetValue(id, out var sensor) || sensor.Kind != "temperature" ||
                    (input.ExpectedName != null && input.ExpectedName != sensor.Name) ||
                    !state.Values.TryGetValue(id, out var data) || data is not double value ||
                    !double.IsFinite(value) || value < 1 || value > input.Max)
                    return null;
                hottest = Math.Max(hottest, value);
            }
            return seen.Count == 0 ? null : (float)hottest;
        }

        bool emergency = state.Cooling is "critical" or "failsafe" || state.Alerts.Any(alert => alert.Level == "critical");
        return new(Hottest(coolant), Hottest(supplies), emergency, HighestFan(state, devices));
    }

    // Targets come from the service after profile, scene, group and port overrides.
    // Never include a pump or use a tachometer or an observed duty as a target.
    private int? HighestFan(State state, Dictionary<string, Device> devices)
    {
        if (state.Channels == null) return null;
        var present = new HashSet<(string Device, string Key)>();
        int highest = 0;
        bool valid = state.Cooling == "normal";
        foreach (var channel in state.Channels)
        {
            if (channel == null || channel.Kind is not ("fan" or "pump")) throw new JsonException();
            if (channel.Kind == "pump") continue;
            var id = (channel.DeviceId, channel.Key);
            if (channel.DeviceId.Length is 0 or > 512 || channel.Key.Length is 0 or > 256 ||
                !present.Add(id) || (fans.Count >= 256 && !fans.Contains(id))) throw new JsonException();
            fans.Add(id);
            if (!devices.TryGetValue(channel.DeviceId, out var device) || !device.Connected ||
                device.NeedsConsent || device.Kind != "cooler" || device.Cooling != "normal" ||
                channel.Target is not (>= 0 and <= 100)) valid = false;
            else highest = Math.Max(highest, channel.Target.Value);
        }
        return valid && fans.Count > 0 && fans.SetEquals(present) ? highest : null;
    }

    private static void Remember(Dictionary<string, Input> seen, string id, Input input)
    {
        if (id.Length > 512 || (seen.Count >= 128 && !seen.ContainsKey(id))) throw new JsonException();
        seen.TryAdd(id, input);
    }
}
