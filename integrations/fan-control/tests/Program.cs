// SPDX-License-Identifier: GPL-3.0-or-later
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using FanControl.NoCue;
using FanControl.Plugins;
using static FanControl.Plugins.Pipe;

static class Program
{
    // Same shape as the v4 SystemState. The unqualified coolant and the
    // speed reading deliberately disagree with the actual inputs.
    private const string State = """
        {
          "cooling":"normal", "activeProfileId":"quiet", "alerts":[],
          "devices":[
            {"id":"commander-core:private","kind":"cooler","connected":true,"needsConsent":false},
            {"id":"psu-hid:private","kind":"powerSupply","connected":true}
          ],
          "sensors":[
            {"id":"commander-core:private/coolant","kind":"temperature","name":"Coolant"},
            {"id":"psu-hid:private/temperature.vrm","kind":"temperature","name":"VRM temperature"},
            {"id":"psu-hid:private/temperature.case","kind":"temperature","name":"PSU case temperature"},
            {"id":"psu-hid:private/fan.rpm","kind":"speed","name":"Fan speed"},
            {"id":"cooler.coolant","kind":"temperature","name":"Coolant"}
          ],
          "values":{"commander-core:private/coolant":32.25,"psu-hid:private/temperature.vrm":40.5,
                    "psu-hid:private/temperature.case":51.75,"psu-hid:private/fan.rpm":0,"cooler.coolant":99}
        }
        """;

    private static byte[] Sample(Action<JsonNode>? edit = null)
    {
        var state = JsonNode.Parse(State)!;
        edit?.Invoke(state);
        return JsonSerializer.SerializeToUtf8Bytes(state);
    }

    private static void Equal<T>(T actual, T expected)
    {
        if (!EqualityComparer<T>.Default.Equals(actual, expected))
            throw new Exception($"Expected {expected}, got {actual}.");
    }

    private static async Task Reject<T>(Func<Task> action) where T : Exception
    {
        try { await action(); }
        catch (T) { return; }
        throw new Exception($"Expected {typeof(T).Name}.");
    }

    private static void TemperaturesAndLoss()
    {
        var sources = new Sources();
        Equal(sources.Read(Sample()), new Temperatures(32.25f, 51.75f));
        foreach (var id in new[] { "psu-hid:private/temperature.vrm", "psu-hid:private/temperature.case" })
        {
            foreach (double? invalid in new double?[] { null, -40, 0, 0.5, 151, 1e90 })
                Equal(sources.Read(Sample(x => x["values"]![id] = invalid)), new Temperatures(32.25f, null));
            Equal(sources.Read(Sample(x => x["values"]!.AsObject().Remove(id))), new Temperatures(32.25f, null));
        }
        Equal(sources.Read(Sample(x => x["values"]!["psu-hid:private/temperature.case"] = 126)).Psu, null);
        Equal(sources.Read(Sample(x => x["values"]!["psu-hid:private/temperature.vrm"] = 150)).Psu, 150f);
        Equal(sources.Read(Sample(x => x["sensors"]![1]!["kind"] = "speed")).Psu, null);
        Equal(sources.Read(Sample(x => x["sensors"]!.AsArray().RemoveAt(2))).Psu, null);
        Equal(sources.Read(Sample(x => x["devices"]![1]!["connected"] = false)).Psu, null);
        Equal(sources.Read(Sample(x => x["devices"]![0]!["needsConsent"] = true)).Coolant, null);
        Equal(sources.Read(Sample(x => x["devices"]![0]!["kind"] = "lights")).Coolant, null);
        Equal(sources.Read(Sample(x => x["values"]!["commander-core:private/coolant"] = 101)).Coolant, null);
        Equal(sources.Read(Sample(x => x["values"] = new JsonObject())), default);
        Equal(sources.Read(Sample(x => x["cooling"] = "disconnected")), new Temperatures(null, 51.75f));
        foreach (string status in new[] { "blocked", "unexpected" })
            Equal(sources.Read(Sample(x => x["cooling"] = status)), default);
        foreach (string status in new[] { "critical", "failsafe" })
            Equal(sources.Read(Sample(x => x["cooling"] = status)), new Temperatures(32.25f, 51.75f, true));
        Equal(sources.Read(Sample()).Emergency, false);
        Equal(sources.Read(Sample(x => x["alerts"]!.AsArray().Add(new { level = "critical" }))).Emergency, true);
        Equal(sources.Read(Sample(x => x["alerts"]!.AsArray().Add(new { level = "warning" }))).Emergency, false);
        Equal(sources.Read(Sample()), new Temperatures(32.25f, 51.75f));
    }

    private static void MoreDevices()
    {
        var sources = new Sources();
        var several = Sample(state =>
        {
            var devices = state["devices"]!.AsArray();
            devices.Add(new { id = "coolit:old", kind = "accessory", connected = true });
            devices.Add(new { id = "psu-axi:1C11@1", kind = "powerSupply", connected = true });
            devices.Add(new { id = "link-hub:A", kind = "cooler", connected = true });
            devices.Add(new { id = "lcd:block", kind = "screen", connected = true });
            void Add(string id, string name, double value)
            {
                state["sensors"]!.AsArray().Add(new { id, name, kind = "temperature" });
                state["values"]![id] = value;
            }
            Add("coolit:old/coolant", "Coolant", 41);
            Add("psu-axi:1C11@1/temperature.vrm", "VRM temperature", 74);
            Add("psu-axi:1C11@1/temperature.case", "PSU case temperature", 50);
            Add("link-hub:A/link-0011223344556677-temperature", "QX RGB temperature", 91);
            Add("link-hub:A/link-abcdef0011223344-temperature", "HX1500i temperature", 65);
            Add("link-hub:A/link-xyz-temperature", "HX1500i temperature", 92);
            Add("link-hub:A/coolant", "Coolant", 39);
            Add("lcd:block/coolant", "Coolant", 33);
        });
        Equal(sources.Read(several), new Temperatures(41, 74));
        var changed = JsonNode.Parse(several)!;
        changed["values"]!["psu-axi:1C11@1/temperature.vrm"] = 60;
        changed["values"]!["link-hub:A/coolant"] = 45;
        Equal(sources.Read(JsonSerializer.SerializeToUtf8Bytes(changed)), new Temperatures(45, 65));
        var link = changed["sensors"]!.AsArray().Single(s => s!["id"]!.GetValue<string>() == "link-hub:A/link-abcdef0011223344-temperature")!;
        link["name"] = "QX RGB temperature";
        Equal(sources.Read(JsonSerializer.SerializeToUtf8Bytes(changed)), new Temperatures(45, null));
        Equal(sources.Read(Sample()), default); // Do not switch to the survivors.
        Equal(sources.Read(several), new Temperatures(41, 74));
        Equal(new Sources().Read(Sample()), new Temperatures(32.25f, 51.75f)); // Deliberate refresh.

        static byte[] Block(string kind, string cooling, Action<JsonNode>? edit = null) => Sample(state =>
        {
            state["cooling"] = cooling;
            state["devices"]![0]!["id"] = "lcd:block";
            state["devices"]![0]!["kind"] = kind;
            state["sensors"]![0]!["id"] = "lcd:block/coolant";
            state["values"]!["lcd:block/coolant"] = 33;
            edit?.Invoke(state);
        });
        var block = new Sources();
        foreach (string cooling in new[] { "normal", "disconnected" })
            foreach (string kind in new[] { "screen", "lights" })
                Equal(block.Read(Block(kind, cooling)).Coolant, 33f);
        Equal(block.Read(Block("screen", "disconnected", x => x["devices"]![0]!["connected"] = false)).Coolant, null);
        Equal(block.Read(Block("lights", "normal", x => x["devices"]![0]!["needsConsent"] = true)).Coolant, null);
        Equal(block.Read(Block("screen", "normal", x => x["sensors"]![0]!["kind"] = "speed")).Coolant, null);
        Equal(block.Read(Block("lights", "disconnected", x => x["values"]!["lcd:block/coolant"] = 101)).Coolant, null);
    }

    private static byte[] Fans(Action<JsonNode>? edit = null) => Sample(state =>
    {
        state["devices"]![0]!["cooling"] = "normal";
        state["devices"]!.AsArray().Add(JsonSerializer.SerializeToNode(
            new { id = "link-hub:B", kind = "cooler", connected = true, cooling = "normal" }));
        state["channels"] = JsonNode.Parse("""
            [
              {"deviceId":"commander-core:private","key":"0","kind":"pump","target":100},
              {"deviceId":"commander-core:private","key":"1","kind":"fan","rpm":1600,"duty":95,"target":42},
              {"deviceId":"link-hub:B","key":"1","kind":"fan","target":77}
            ]
            """);
        edit?.Invoke(state);
    });

    private static void FanTargets()
    {
        // Three radiator fans and three case fans with a faster pump.
        var six = Fans(x =>
        {
            var channels = x["channels"]!.AsArray();
            channels.RemoveAt(2);
            channels.RemoveAt(1);
            for (int i = 1; i <= 6; i++)
                channels.Add(new { deviceId = "commander-core:private", key = i.ToString(), kind = "fan",
                    target = i <= 3 ? 55 : 40 });
        });
        Equal(new Sources().Read(six).FanTarget, 55);
        var emergency = new Sources();
        Equal(emergency.Read(Fans(x => x["cooling"] = "critical")).FanTarget, null);
        Equal(emergency.Read(Fans(x => x["channels"]!.AsArray().RemoveAt(2))).FanTarget, null);
        var sources = new Sources();
        Equal(sources.Read(Fans()).FanTarget, 77);
        foreach (var edit in new Action<JsonNode>[] {
            x => x["channels"]!.AsArray().RemoveAt(2),
            x => x["channels"]![2]!["kind"] = "pump",
            x => x["channels"]![2]!["target"] = null,
            x => x["channels"]![2]!["target"] = -1,
            x => x["channels"]![2]!["target"] = 101,
            x => x["devices"]![2]!["connected"] = false,
            x => x["devices"]![2]!["needsConsent"] = true,
            x => x["devices"]![2]!["cooling"] = "blocked",
            x => x["devices"]![2]!["kind"] = "lights",
            x => x["cooling"] = "disconnected" })
            Equal(sources.Read(Fans(edit)).FanTarget, null);
        Equal(sources.Read(Fans(x => x["channels"]![2]!["target"] = 0)).FanTarget, 42);
        Equal(sources.Read(Fans()).FanTarget, 77);
    }

    private static void Profiles()
    {
        var path = Path.GetTempFileName();
        try
        {
            var value = JsonSerializer.Serialize(AirflowProfile.Default, new JsonSerializerOptions(JsonSerializerDefaults.Web));
            File.WriteAllText(path, value, Encoding.UTF8);
            var profile = AirflowProfile.Load(path)!;
            Equal(profile.Coolant.SequenceEqual(AirflowProfile.Default.Coolant), true);
            Equal(profile.Psu.SequenceEqual(AirflowProfile.Default.Psu), true);
            Equal(profile.HoldSeconds, 5);
            Equal(profile.FanFloor, 35);
            var custom = JsonNode.Parse(value)!;
            custom["holdSeconds"] = 1;
            custom["fanFloor"] = 70;
            custom["coolant"]![1]!["percent"] = 63;
            File.WriteAllText(path, custom.ToJsonString());
            var air = new Airflow(AirflowProfile.Load(path));
            for (int t = 0; t < 20; t++)
            {
                var next = air.Next(new(35, 58, false, 0), t * 1000);
                int ramp = Math.Min(100, 100 - 3 * (t - 1));
                Equal(next, new Requests(Math.Max(63, ramp), Math.Max(75, ramp), Math.Max(70, ramp)));
            }
            custom["psu"] = null;
            File.WriteAllText(path, custom.ToJsonString());
            Equal(AirflowProfile.Load(path), null);
            foreach (string broken in new[] { "", "null", "{}",
                value.Replace("\"version\":1", "\"version\":1,\"version\":1"),
                value.Replace("\"version\":1", "\"version\":2"),
                value.Replace("\"fanFloor\":35", "\"fanFloor\":29"),
                value.Replace("\"holdSeconds\":5", "\"holdSeconds\":31"),
                value.Replace("\"c\":35", "\"c\":28"),
                value.Replace("\"c\":45", "\"c\":46"),
                value.Replace("\"c\":70", "\"c\":71"),
                value.Replace("\"percent\":50", "\"percent\":34"),
                value.Replace("\"percent\":100", "\"percent\":99"),
                value.Replace("\"psu\":", "\"psu\":null,\"extra\":"),
                value.Replace("\"c\":28", "\"c\":28,\"unknown\":1"),
                value.PadRight(4097) })
            {
                File.WriteAllText(path, broken);
                Equal(AirflowProfile.Load(path), null);
            }
        }
        finally { File.Delete(path); }
        Equal(AirflowProfile.Load(path), AirflowProfile.Default);
    }

    private static void Ramps()
    {
        var profile = AirflowProfile.Default;
        foreach (var input in new float?[] { null, -1, 0, float.NaN, float.PositiveInfinity, 45, 90 })
            Equal(AirflowProfile.Interpolate(profile.Coolant, input), 100);
        Equal(AirflowProfile.Interpolate(profile.Coolant, 15), 35);
        Equal(AirflowProfile.Interpolate(profile.Coolant, 35.5f), 53);
        Equal(AirflowProfile.Interpolate(profile.Psu, 52), 64);
        var low = new Temperatures(28, 45, false, 0);
        var air = new Airflow(profile);
        var invalid = new Airflow(null);
        for (int t = 0; t <= 30; t++)
        {
            int ramp = Math.Min(100, 100 - 3 * (t - 5));
            Equal(air.Next(low, t * 1000), new Requests(Math.Max(35, ramp), Math.Max(50, ramp), Math.Max(35, ramp)));
            Equal(invalid.Next(low, t * 1000), Requests.Full);
        }
        Equal(air.Next(new(40, null, false, 80), 30500), new Requests(75, 100, 80));
        for (int t = 31; t <= 40; t++)
            Equal(air.Next(new(39.8f, 32, false, 79), t * 1000).Fan, 80);
        Equal(air.Next(new(null, 32), 41000), new Requests(100, 85, 100));
        Equal(air.Next(low with { Emergency = true }, 41001), Requests.Full);
        for (int t = 42; t <= 48; t++) air.Next(low, t * 1000);
        Equal(air.Next(low, 48000), new Requests(97, 97, 97));
        Equal(air.Next(low, 51000), Requests.Full);
        for (int t = 52; t <= 58; t++) air.Next(low, t * 1000);
        Equal(air.Next(low, 5000), Requests.Full);

        var random = new Random(31337);
        long now = 0;
        for (int i = 0; i < 5000; i++)
        {
            now += random.Next(0, 3300);
            var values = new Temperatures(random.Next(10, 60), random.Next(15, 100), i % 101 == 0, random.Next(0, 101));
            var next = air.Next(values, now);
            Equal(next.Coolant >= AirflowProfile.Interpolate(profile.Coolant, values.Coolant), true);
            Equal(next.Psu >= AirflowProfile.Interpolate(profile.Psu, values.Psu), true);
            Equal(next.Fan >= Math.Max(profile.FanFloor, values.FanTarget!.Value), true);
            Equal(next.Coolant <= 100 && next.Psu <= 100 && next.Fan <= 100, true);
            if (values.Emergency) Equal(next, Requests.Full);
        }
    }

    private static async Task DemandExpiry()
    {
        long tick = 0;
        using var feed = new Feed(_ => throw new Exception(), () => tick);
        var valid = Message(3, Fans());
        using var pipe = new Pipe([.. Greeting, .. Enumerable.Repeat(valid, 30).SelectMany(frame => frame)], hold: true);
        pipe.BeforeRead = () =>
        {
            if (pipe.Position >= Greeting.Length && pipe.Position < pipe.Length &&
                (pipe.Position - Greeting.Length) % valid.Length == 0) tick += 1000;
        };
        using var stop = new CancellationTokenSource();
        var reader = feed.Listen(pipe, stop.Token);
        await pipe.Waiting.Task.WaitAsync(TimeSpan.FromSeconds(2));
        Equal(feed.Demand(r => r.Coolant), 45f);
        Equal(feed.Demand(r => r.Psu), 63f);
        Equal(feed.Demand(r => r.Fan), 77f);
        Equal(feed.Automatic(), 77f);
        tick += Feed.LifetimeMs;
        Equal(feed.Demand(r => r.Fan), 100f);
        Equal(feed.Automatic(), 100f);
        Equal(feed.Diagnostic().Contains("three seconds"), true);
        stop.Cancel();
        await Reject<OperationCanceledException>(() => reader);
        using var next = new Pipe([.. Greeting, .. valid]);
        next.BeforeRead = () =>
        {
            if (next.Position == next.Length) Equal(feed.Demand(r => r.Coolant), 100f);
        };
        await Reject<EndOfStreamException>(() => feed.Listen(next, default));
    }

    private static async Task Discovery()
    {
        var requests = new Requests(45, 63, 77);
        for (int mask = 0; mask < 8; ++mask)
        {
            var detected = new Detected((mask & 1) != 0, (mask & 2) != 0, (mask & 4) != 0);
            Equal(detected.Maximum(requests), mask >= 4 ? 77 : mask >= 2 ? 63 : mask == 1 ? 45 : 100);
            Equal(detected.Maximum(Requests.Full), 100);
        }
        long tick = 0;
        using var feed = new Feed(_ => throw new Exception(), () => tick);
        Equal(feed.Automatic(), 100f);
        // Simulate repeated frames until all ramps settle. Keep the same
        // plugin session, even when each fake connection closes.
        async Task Observe(byte[] state, int expected, string diagnostic)
        {
            var frame = Message(3, state);
            using var pipe = new Pipe([.. Greeting, .. Enumerable.Repeat(frame, 30).SelectMany(item => item)]);
            pipe.BeforeRead = () =>
            {
                if (pipe.Position == pipe.Length)
                {
                    Equal(feed.Automatic(), (float?)expected);
                    Equal(feed.Diagnostic().Contains(diagnostic), true);
                    Equal(feed.Diagnostic().Contains("private"), false);
                }
                else if (pipe.Position >= Greeting.Length && (pipe.Position - Greeting.Length) % frame.Length == 0)
                    tick += 1000;
            };
            await Reject<EndOfStreamException>(() => feed.Listen(pipe, default));
            Equal(feed.Automatic(), 100f);
        }

        var empty = Sample(x => { x["devices"] = new JsonArray(); x["sensors"] = new JsonArray(); });
        var coolant = Sample(x => x["devices"]!.AsArray().RemoveAt(1));
        await Observe(empty, 100, "No sources");
        await Observe(coolant, 45, "PSU not detected");
        await Observe(Sample(), 63, "PSU ready");
        await Observe(coolant, 100, "PSU missing");
        await Observe(Fans(), 77, "fan targets ready");
        await Observe(Fans(x => x["values"]!["commander-core:private/coolant"] = 44), 95, "Coolant ready");
        await Observe(Fans(x => x["values"]!["psu-hid:private/temperature.case"] = 69), 98, "PSU ready");
        await Observe(Sample(), 100, "fan targets missing");
        await Observe(Fans(x => x["cooling"] = "blocked"), 100, "Cooling is blocked");
        await Observe(Fans(x => x["cooling"] = "unexpected"), 100, "Unknown cooling");
        await Observe(Fans(x => x["alerts"]!.AsArray().Add(new { level = "critical" })), 100, "emergency");
        await Observe(Fans(), 77, "fan targets ready");
        feed.Dispose();
        Equal(feed.Automatic(), null);

        // Even an invalid first reading is evidence that this source exists.
        var discovery = new Sources();
        var partial = discovery.Read(Sample(x => x["values"]!.AsObject().Remove("psu-hid:private/temperature.vrm")));
        Equal(partial.Psu, null);
        Equal(discovery.Detected, new Detected(true, true, false));
    }

    private static async Task Framing()
    {
        Equal(ServicePipe.Matches(55, 55, 0x10, 4), true);
        foreach (var bad in new[] { (0u, 0u, 16u, 4u), (1u, 2u, 16u, 4u), (1u, 1u, 32u, 4u), (1u, 1u, 16u, 3u) })
            Equal(ServicePipe.Matches(bad.Item1, bad.Item2, bad.Item3, bad.Item4), false);
        using var stream = new Pipe([.. Greeting, .. Message(4, new byte[8193]), .. Message(3, Sample()), .. Message(3, Sample())]);
        await Wire.Greet(stream, default);
        for (int i = 0; i < 2; i++) Equal((await Wire.ReadState(stream, default)).SequenceEqual(Sample()), true);
        Equal(stream.Sent.ToArray().SequenceEqual(Greeting), true);
        await Reject<EndOfStreamException>(() => Wire.ReadState(stream, default));
        for (int i = 0; i < Greeting.Length; i++)
        {
            var mismatch = Greeting.ToArray();
            mismatch[i]++;
            await Reject<InvalidDataException>(() => Wire.Greet(new Pipe(mismatch), default));
        }
        foreach (int size in new[] { -1, 0, 1_048_577, int.MaxValue })
            await Reject<InvalidDataException>(() => Wire.ReadState(new Pipe(Message(3, [], size)), default));
        foreach (int type in new[] { -1, 0, 1, 2, 5, 6 })
            await Reject<InvalidDataException>(() => Wire.ReadState(new Pipe(Message(type, [0])), default));
        await Reject<InvalidDataException>(() => Wire.ReadState(new Pipe(Message(3, [0], media: 1)), default));
        var config = Message(4, [0]);
        await Reject<InvalidDataException>(() => Wire.ReadState(new Pipe([.. config, .. config]), default));
        var frame = Message(3, [99, 10]);
        for (int i = 0; i < frame.Length; i++)
            await Reject<EndOfStreamException>(() => Wire.ReadState(new Pipe(frame[..i]), default));
        await Reject<EndOfStreamException>(() => Wire.ReadState(new Pipe(Message(4, [0], 100)), default));
    }

    private static async Task LiveDiscoveryChanges()
    {
        long tick = 0;
        using var feed = new Feed(_ => throw new Exception(), () => tick);
        var startup = Sample(x => x["devices"]!.AsArray().RemoveAt(1));
        var added = Sample();
        var frames = Enumerable.Repeat(startup, 30)
            .Concat(Enumerable.Repeat(added, 30))
            .Concat([startup, added, Fans(), Fans(x => x["channels"]![2]!["target"] = null)])
            .Select(state => Message(3, state)).ToArray();
        using var pipe = new Pipe([.. Greeting, .. frames.SelectMany(frame => frame)]);
        long boundary = Greeting.Length;
        int completed = 0;
        var automatic = new List<float?>();
        pipe.BeforeRead = () =>
        {
            if (pipe.Position != boundary) return;
            automatic.Add(feed.Automatic());
            if (completed < frames.Length) boundary += frames[completed++].Length;
            tick += 1000;
        };
        await Reject<EndOfStreamException>(() => feed.Listen(pipe, default));
        Equal(automatic.Count, 65);
        Equal(automatic[30], 45f);
        Equal(automatic[31], 100f); // A newly detected PSU starts at full demand.
        Equal(automatic[60], 63f);
        Equal(automatic[61], 100f); // Removed while coolant is still healthy.
        Equal(automatic[62], 100f); // Recovered, still in the hold interval.
        Equal(automatic[64], 100f);
        Equal(pipe.Sent.ToArray().SequenceEqual(Greeting), true);
    }

    private static async Task ConnectionDiagnostics()
    {
        foreach (var (error, reason) in new (Exception, string)[] {
            (new IOException("private"), "Connection unavailable"),
            (new UnauthorizedAccessException("private"), "permissions"),
            (new InvalidDataException("private"), "protocol"),
            (new JsonException("private"), "Invalid noCUE report"),
            (new OperationCanceledException("private"), "three seconds") })
        {
            using var feed = new Feed(_ => throw error, () => 0);
            feed.Start();
            using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(3));
            while (feed.Diagnostic().StartsWith("Waiting", StringComparison.Ordinal))
                await Task.Delay(5, timeout.Token);
            Equal(feed.Diagnostic().Contains(reason), true);
            Equal(feed.Diagnostic().Contains("private"), false);
            Equal(feed.Automatic(), 100f);
            feed.Dispose();
            await feed.Worker!.WaitAsync(TimeSpan.FromSeconds(2));
        }
    }

    private static async Task BadState()
    {
        foreach (byte[] invalid in new byte[][] {
            [0xff], "{}"u8.ToArray(), "null"u8.ToArray(),
            Encoding.UTF8.GetBytes(State.Replace("\"cooling\":", "\"cooling\":\"blocked\",\"cooling\":")),
            Encoding.UTF8.GetBytes(State.Replace("\"values\":{", "\"values\":{\"commander-core:private/coolant\":82,")),
            Sample(x => x["values"]!["cooler.coolant"] = "32"), Sample(x => x["devices"] = null),
            Sample(x => x["sensors"]!.AsArray().Add(x["sensors"]![0]!.DeepClone())),
            Sample(x => x["devices"]!.AsArray().Add(x["devices"]![1]!.DeepClone())),
            Fans(x => x["channels"]!.AsArray().Add(x["channels"]![2]!.DeepClone())),
            Fans(x => x["channels"]![2]!["kind"] = "unknown"),
            Fans(x => x["channels"]![2]!["key"] = ""),
            Sample(x => x["sensors"]![0]!["id"] = new string('a', 513) + "/coolant")
        })
        {
            using var feed = new Feed(_ => throw new Exception(), () => 0);
            using var pipe = new Pipe([.. Greeting, .. Message(3, Sample()), .. Message(3, invalid)]);
            await Reject<JsonException>(() => feed.Listen(pipe, default));
            Equal(feed.Current, default);
            Equal(feed.Curve(true), 100f);
        }
    }

    private static async Task StaleAndUrgent()
    {
        long tick = 10;
        using var feed = new Feed(_ => throw new Exception(), () => tick);
        foreach (int at in new[] { 0, Greeting.Length, Greeting.Length + 12 })
        {
            using var late = new Pipe([.. Greeting, .. Message(3, Sample())]);
            late.BeforeRead = () => { if (late.Position == at) tick += 3000; };
            await Reject<TimeoutException>(() => feed.Listen(late, default));
            Equal(feed.Current, default);
        }

        var emergency = Sample(x =>
        {
            x["cooling"] = "critical";
            x["values"]!["psu-hid:private/temperature.vrm"] = 115;
        });
        using var pipe = new Pipe([.. Greeting, .. Message(3, emergency)], hold: true);
        using var stop = new CancellationTokenSource();
        var reader = feed.Listen(pipe, stop.Token);
        await pipe.Waiting.Task.WaitAsync(TimeSpan.FromSeconds(2));
        Equal(feed.Current, new Temperatures(32.25f, 115, true));
        Equal(feed.Curve(true), 100f);
        Equal(feed.Curve(false), 115f);
        tick += 2999;
        Equal(feed.Current.Coolant, 32.25f);
        tick++;
        Equal(feed.Current, default);
        Equal(feed.Curve(false), 100f);
        stop.Cancel();
        await Reject<OperationCanceledException>(() => reader);
    }

    private static async Task Handoff()
    {
        using var feed = new Feed(_ => throw new Exception(), () => 0);
        var valid = Message(3, Sample());
        var missing = Message(3, Sample(x => x["values"]!.AsObject().Remove("psu-hid:private/temperature.vrm")));
        using var pipe = new Pipe([.. Greeting, .. valid, .. missing, .. valid]);
        var observed = new List<(float? Raw, float? Curve, float? Other)>();
        pipe.BeforeRead = () =>
        {
            if (pipe.Position == Greeting.Length + valid.Length || pipe.Position == Greeting.Length + valid.Length + missing.Length
                || pipe.Position == pipe.Length)
                observed.Add((feed.Current.Psu, feed.Curve(false), feed.Curve(true)));
        };
        await Reject<EndOfStreamException>(() => feed.Listen(pipe, default));
        Equal(observed.Count, 3);
        Equal(observed[0], (51.75f, 51.75f, 32.25f));
        Equal(observed[1], (null, 100f, 32.25f));
        Equal(observed[2], observed[0]);
        Equal(feed.Current, default);
        Equal(feed.Curve(true), 100f);
        Equal(feed.Curve(false), 100f);
    }

    private static async Task Lifecycle()
    {
        var pipe = new Pipe([.. Greeting, .. Message(3, Sample())], hold: true);
        int tries = 0;
        var feed = new Feed(_ => ++tries == 1 ? throw new IOException() : Task.FromResult<Stream>(pipe), () => 0);
        var logger = new Logger();
        var plugin = new NoCuePlugin(() => feed, logger);
        var host = new Container();
        plugin.Initialize();
        plugin.Load(host);
        plugin.Load(host);
        Equal(host.TempSensors.Count, 8);
        var byId = host.TempSensors.ToDictionary(s => s.Id);
        foreach (var sensor in host.TempSensors)
        {
            Equal(sensor.Name.Contains("private"), false);
            sensor.Update();
        }
        await pipe.Waiting.Task.WaitAsync(TimeSpan.FromSeconds(5));
        Equal(tries, 2);
        Equal(byId["coolant"].Value, 32.25f);
        Equal(byId["coolant-curve"].Value, 32.25f);
        Equal(byId["psu"].Value, 51.75f);
        Equal(byId["psu-curve"].Value, 51.75f);
        Equal(byId["coolant-demand"].Value, 100f);
        Equal(byId["psu-demand"].Value, 100f);
        Equal(byId["fan-demand"].Value, 100f);
        var automatic = byId["auto-demand"];
        Equal(automatic.Value, 100f);
        automatic.Update();
        automatic.Update();
        Equal(logger.Messages.Count(m => m.Contains("PSU ready")), 1);
        Equal(logger.Messages.Any(m => m.Contains("private")), false);
        var first = feed.Worker!;
        feed = new Feed(_ => throw new IOException(), () => 0, null);
        plugin.Initialize();
        Equal(host.TempSensors.All(s => s.Value == null), true);
        await first.WaitAsync(TimeSpan.FromSeconds(2));
        Equal(pipe.CanRead, false);
        host = new();
        plugin.Load(host);
        Equal(host.TempSensors.Select(s => s.Id).SequenceEqual(byId.Keys), true);
        Equal(host.TempSensors[0].Value, null);
        Equal(host.TempSensors[2].Value, 100f);
        Equal(host.TempSensors.Count(s => s.Name.Contains("invalid profile") && s.Value == 100f), 4);
        logger.Fail = true;
        host.TempSensors.Single(s => s.Id == "auto-demand").Update();
        plugin.Close();
        plugin.Close();
        Equal(host.TempSensors.All(s => s.Value == null), true);
        await feed.Worker!.WaitAsync(TimeSpan.FromSeconds(2));
    }

    public static async Task Main()
    {
        TemperaturesAndLoss();
        MoreDevices();
        FanTargets();
        Profiles();
        Ramps();
        await DemandExpiry();
        await Discovery();
        await LiveDiscoveryChanges();
        await ConnectionDiagnostics();
        await Framing();
        await BadState();
        await StaleAndUrgent();
        await Handoff();
        await Lifecycle();
        Console.WriteLine("Passed discovery, diagnostics, sensor, fan target, curve profile, ramp, framing, malformed input, emergency, expiry and lifecycle simulations.");
    }
}
