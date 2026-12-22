using System.Buffers.Binary;

namespace ScreenFlow.Core.Room;

/// <summary>
/// (1.5.0) Os campos dos anexos de uma mensagem, na sala e no privado: [tipo][tamanho (2 bytes)][valor]. Quem lê pula os
/// tipos que não conhece, então uma versão antiga continua lendo o texto de uma mensagem com um anexo novo.
/// </summary>
internal static class RoomFields
{
    /// <summary>O cabeçalho de cada campo: o tipo (1 byte) e o tamanho do valor (2 bytes).</summary>
    public const int HeaderBytes = 3;

    /// <summary>Escreve um campo inteiro (cabeçalho e valor).</summary>
    public static void Write(Stream stream, byte type, ReadOnlySpan<byte> value)
    {
        if (value.Length > ushort.MaxValue) throw new ArgumentException("O campo passou do tamanho máximo.", nameof(value));
        Span<byte> head = [type, 0, 0];
        BinaryPrimitives.WriteUInt16BigEndian(head[1..], (ushort)value.Length);
        stream.Write(head);
        stream.Write(value);
    }
}
