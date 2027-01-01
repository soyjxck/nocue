// SPDX-License-Identifier: GPL-3.0-or-later
// Small test doubles. No Fan Control installation, driver, network or service.
using System.Buffers.Binary;

namespace FanControl.Plugins;

public interface IPlugin
{
    string Name { get; }
    void Initialize();
    void Load(IPluginSensorsContainer container);
    void Close();
}

public interface IPluginSensor
{
    string Id { get; }
    string Name { get; }
    float? Value { get; }
    void Update();
}

public interface IPluginLogger
{
    void Log(string message);
}

internal sealed class Logger : IPluginLogger
{
    public List<string> Messages { get; } = [];
    public bool Fail;
    public void Log(string message)
    {
        if (Fail) throw new IOException();
        Messages.Add(message);
    }
}

public interface IPluginSensorsContainer
{
    List<IPluginSensor> TempSensors { get; }
}

internal sealed class Container : IPluginSensorsContainer
{
    public List<IPluginSensor> TempSensors { get; } = [];
}

internal sealed class Pipe(byte[] input, bool hold = false) : MemoryStream(input)
{
    public static readonly byte[] Greeting = [110, 111, 67, 85, 69, 0, 4, 0];
    public readonly MemoryStream Sent = new();
    public readonly TaskCompletionSource Waiting = new(TaskCreationOptions.RunContinuationsAsynchronously);
    public Action? BeforeRead;

    public static byte[] Message(int kind, byte[] body, int? length = null, int media = 0)
    {
        var header = new byte[12];
        BinaryPrimitives.WriteInt32LittleEndian(header, kind);
        BinaryPrimitives.WriteInt32LittleEndian(header.AsSpan(4), length ?? body.Length);
        BinaryPrimitives.WriteInt32LittleEndian(header.AsSpan(8), media);
        return [.. header, .. body];
    }

    public override ValueTask WriteAsync(ReadOnlyMemory<byte> buffer, CancellationToken token = default)
        => Sent.WriteAsync(buffer, token);

    public override async ValueTask<int> ReadAsync(Memory<byte> buffer, CancellationToken token = default)
    {
        BeforeRead?.Invoke();
        if (Position == Length && hold)
        {
            Waiting.TrySetResult();
            await Task.Delay(Timeout.Infinite, token);
        }
        return Read(buffer.Span[..Math.Min(3, buffer.Length)]);
    }
}
