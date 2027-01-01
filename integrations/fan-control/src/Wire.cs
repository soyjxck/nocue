// SPDX-License-Identifier: GPL-3.0-or-later
using System.Buffers.Binary;

namespace FanControl.NoCue;

// crates/ipc/src/wire.rs v4. The greeting is the only outgoing data. The
// service pushes state about once a second, optionally preceded by settings.
internal static class Wire
{
    private static readonly byte[] Hello = "noCUE\0\u0004\0"u8.ToArray();
    private const int MaxText = 1024 * 1024;

    public static async Task Greet(Stream pipe, CancellationToken stop)
    {
        await pipe.WriteAsync(Hello, stop).ConfigureAwait(false);
        var reply = new byte[Hello.Length];
        await pipe.ReadExactlyAsync(reply, stop).ConfigureAwait(false);
        if (!reply.AsSpan().SequenceEqual(Hello))
            throw new InvalidDataException("Incompatible noCUE service.");
    }

    public static async Task<byte[]> ReadState(Stream pipe, CancellationToken stop)
    {
        var header = new byte[12];
        for (int message = 0; ; message++)
        {
            await pipe.ReadExactlyAsync(header, stop).ConfigureAwait(false);
            int kind = BinaryPrimitives.ReadInt32LittleEndian(header);
            int length = BinaryPrimitives.ReadInt32LittleEndian(header.AsSpan(4));
            int media = BinaryPrimitives.ReadInt32LittleEndian(header.AsSpan(8));
            if (length is <= 0 or > MaxText || media != 0 || !(kind == 3 || (kind == 4 && message == 0)))
                throw new InvalidDataException("Unexpected noCUE message.");

            if (kind == 3)
            {
                var json = new byte[length];
                await pipe.ReadExactlyAsync(json, stop).ConfigureAwait(false);
                return json;
            }

            // Consume the config without parsing it or keeping a copy.
            var skip = new byte[Math.Min(8192, length)];
            while (length > 0)
            {
                int count = Math.Min(skip.Length, length);
                await pipe.ReadExactlyAsync(skip.AsMemory(0, count), stop).ConfigureAwait(false);
                length -= count;
            }
        }
    }
}
