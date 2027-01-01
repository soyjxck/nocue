// SPDX-License-Identifier: GPL-3.0-or-later
using System.Diagnostics;
using FanControl.Plugins;

namespace FanControl.NoCue;

public sealed class NoCuePlugin : IPlugin
{
    private readonly Func<Feed> create;
    private readonly IPluginLogger? logger;
    private Feed? feed;

    public NoCuePlugin(IPluginLogger? logger = null) : this(() =>
    {
        // Windows' performance counter includes time spent asleep.
        var clock = Stopwatch.StartNew();
        return new Feed(ServicePipe.Connect, () => clock.ElapsedMilliseconds, AirflowProfile.Load());
    }, logger) { }

    internal NoCuePlugin(Func<Feed> create, IPluginLogger? logger = null)
    {
        this.create = create;
        this.logger = logger;
    }

    public string Name => "noCUE";

    public void Initialize()
    {
        Close();
        feed = create();
    }

    public void Load(IPluginSensorsContainer container)
    {
        var session = feed;
        if (session == null || session.Worker != null) return;
        container.TempSensors.Add(new Sensor("coolant", "noCUE hottest coolant", () => session.Current.Coolant));
        container.TempSensors.Add(new Sensor("psu", "noCUE hottest PSU", () => session.Current.Psu));
        container.TempSensors.Add(new Sensor("coolant-curve", "noCUE coolant curve (100 °C on fault)", () => session.Curve(true)));
        container.TempSensors.Add(new Sensor("psu-curve", "noCUE PSU curve (100 °C on fault)", () => session.Curve(false)));
        // The host accepts temperatures as curve inputs. These virtual inputs
        // map one degree to one percentage point on a 1:1 Linear curve.
        string units = session.InvalidProfile ? "invalid profile, 100%" : "°C = %";
        void AddRequest(string id, string label, Func<Requests, int> select) =>
            container.TempSensors.Add(new Sensor(id, $"noCUE {label} request ({units})", () => session.Demand(select)));
        AddRequest("coolant-demand", "coolant", requests => requests.Coolant);
        AddRequest("psu-demand", "PSU", requests => requests.Psu);
        AddRequest("fan-demand", "highest fan", requests => requests.Fan);
        string? reported = null;
        void Report()
        {
            if (logger == null || session != feed) return;
            var message = session.Diagnostic();
            if (message == reported) return;
            reported = message;
            // Diagnostic I/O belongs on the host update hook, never on the
            // reader. A failed host logger must not interrupt sensor updates.
            try { logger.Log("noCUE: " + message); }
            catch (Exception) { }
        }
        container.TempSensors.Add(new Sensor("auto-demand", $"noCUE automatic request ({units})",
            session.Automatic, Report));
        session.Start();
    }

    public void Close() => Interlocked.Exchange(ref feed, null)?.Dispose();

    // A sensor can withdraw its contribution. Only Fan Control owns the header
    // and its reset operation. Never expose a PSU tachometer for auto-pairing.
    private sealed class Sensor(string id, string name, Func<float?> read, Action? update = null) : IPluginSensor
    {
        public string Id => id;
        public string Name => name;
        public float? Value => read();
        public void Update() => update?.Invoke();
    }
}
