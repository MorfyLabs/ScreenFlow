using System.Buffers.Binary;

namespace ScreenFlow.Core.Control;

public enum RemoteInputKind : byte
{
    MouseMove = 1,
    MouseButton = 2,
    Wheel = 3,
    Key = 4,
    Gamepad = 5,
    ReleaseAll = 6,
}

/// <summary>O estado do controle virtual (mesmo formato do XUSB do Xbox 360): botões, gatilhos e analógicos.</summary>
public readonly record struct GamepadState(ushort Buttons, byte LeftTrigger, byte RightTrigger, short LeftX, short LeftY, short RightX, short RightY)
{
    public static GamepadState Neutral => default;
    public bool IsNeutral => this == default;
}

/// <summary>
/// Um evento de entrada que quem assiste manda para o PC de quem transmite (1.6.0). O mouse vai em coordenadas
/// normalizadas (0 a 65535 sobre a tela), então não depende da resolução de nenhum dos dois PCs.
/// </summary>
public readonly record struct RemoteInputEvent(
    RemoteInputKind Kind,
    ushort X = 0,
    ushort Y = 0,
    byte Button = 0,
    bool Down = false,
    short Delta = 0,
    bool Horizontal = false,
    ushort VirtualKey = 0,
    ushort ScanCode = 0,
    bool Extended = false,
    GamepadState Pad = default,
    bool VirtualDesk = false)
{
    // VirtualDesk: (só no host, nunca vem da rede) X e Y já são a posição na área de trabalho inteira do Windows
    // (RemoteInputArea.Map), e não a posição sobre o vídeo.

    public const int MouseButtonLeft = 0, MouseButtonRight = 1, MouseButtonMiddle = 2, MouseButtonX1 = 3, MouseButtonX2 = 4;

    public static RemoteInputEvent Move(ushort x, ushort y) => new(RemoteInputKind.MouseMove, X: x, Y: y);
    public static RemoteInputEvent MouseButtonEvent(int button, bool down) => new(RemoteInputKind.MouseButton, Button: (byte)button, Down: down);
    public static RemoteInputEvent WheelEvent(short delta, bool horizontal) => new(RemoteInputKind.Wheel, Delta: delta, Horizontal: horizontal);
    public static RemoteInputEvent KeyEvent(ushort vk, ushort scan, bool down, bool extended) => new(RemoteInputKind.Key, Down: down, VirtualKey: vk, ScanCode: scan, Extended: extended);
    public static RemoteInputEvent PadEvent(GamepadState state) => new(RemoteInputKind.Gamepad, Pad: state);
    public static RemoteInputEvent ReleaseAll => new(RemoteInputKind.ReleaseAll);
}

/// <summary>
/// Formato binário dos eventos (vai selado em <see cref="InputSealer"/>). A leitura é rígida: tipo desconhecido, tamanho
/// errado ou sobra de bytes derrubam o pacote inteiro (quem manda lixo não executa nada).
/// </summary>
public static class RemoteInputCodec
{
    /// <summary>Eventos por pacote (um pacote cabe sempre em <see cref="MaxPacketBytes"/>).</summary>
    public const int MaxEventsPerPacket = 64;
    public const int MaxPacketBytes = 1 + MaxEventsPerPacket * 16;

    public static byte[] Write(IReadOnlyList<RemoteInputEvent> events)
    {
        if (events.Count is 0 or > MaxEventsPerPacket) throw new ArgumentException("Quantidade de eventos inválida.", nameof(events));
        var buffer = new byte[MaxPacketBytes];
        buffer[0] = (byte)events.Count;
        var o = 1;
        foreach (var e in events)
        {
            buffer[o++] = (byte)e.Kind;
            var s = buffer.AsSpan(o);
            switch (e.Kind)
            {
                case RemoteInputKind.MouseMove:
                    BinaryPrimitives.WriteUInt16BigEndian(s, e.X); BinaryPrimitives.WriteUInt16BigEndian(s[2..], e.Y); o += 4; break;
                case RemoteInputKind.MouseButton:
                    s[0] = e.Button; s[1] = (byte)(e.Down ? 1 : 0); o += 2; break;
                case RemoteInputKind.Wheel:
                    BinaryPrimitives.WriteInt16BigEndian(s, e.Delta); s[2] = (byte)(e.Horizontal ? 1 : 0); o += 3; break;
                case RemoteInputKind.Key:
                    BinaryPrimitives.WriteUInt16BigEndian(s, e.VirtualKey); BinaryPrimitives.WriteUInt16BigEndian(s[2..], e.ScanCode);
                    s[4] = (byte)((e.Down ? 1 : 0) | (e.Extended ? 2 : 0)); o += 5; break;
                case RemoteInputKind.Gamepad:
                    BinaryPrimitives.WriteUInt16BigEndian(s, e.Pad.Buttons); s[2] = e.Pad.LeftTrigger; s[3] = e.Pad.RightTrigger;
                    BinaryPrimitives.WriteInt16BigEndian(s[4..], e.Pad.LeftX); BinaryPrimitives.WriteInt16BigEndian(s[6..], e.Pad.LeftY);
                    BinaryPrimitives.WriteInt16BigEndian(s[8..], e.Pad.RightX); BinaryPrimitives.WriteInt16BigEndian(s[10..], e.Pad.RightY); o += 12; break;
                case RemoteInputKind.ReleaseAll: break;
                default: throw new ArgumentException("Tipo de evento inválido.", nameof(events));
            }
        }
        return buffer[..o];
    }

    /// <summary>Lê o pacote inteiro ou devolve false (nada é aproveitado de um pacote com defeito).</summary>
    public static bool TryRead(ReadOnlySpan<byte> data, out List<RemoteInputEvent> events)
    {
        events = [];
        if (data.Length < 1 || data.Length > MaxPacketBytes) return false;
        var count = data[0];
        if (count is 0 or > MaxEventsPerPacket) return false;
        var o = 1;
        for (var i = 0; i < count; i++)
        {
            if (o >= data.Length) return false;
            var kind = (RemoteInputKind)data[o++];
            var size = kind switch
            {
                RemoteInputKind.MouseMove => 4, RemoteInputKind.MouseButton => 2, RemoteInputKind.Wheel => 3,
                RemoteInputKind.Key => 5, RemoteInputKind.Gamepad => 12, RemoteInputKind.ReleaseAll => 0, _ => -1,
            };
            if (size < 0 || o + size > data.Length) return false;
            var s = data.Slice(o, size);
            o += size;
            switch (kind)
            {
                case RemoteInputKind.MouseMove:
                    events.Add(RemoteInputEvent.Move(BinaryPrimitives.ReadUInt16BigEndian(s), BinaryPrimitives.ReadUInt16BigEndian(s[2..]))); break;
                case RemoteInputKind.MouseButton:
                    if (s[0] > RemoteInputEvent.MouseButtonX2 || s[1] > 1) return false;
                    events.Add(RemoteInputEvent.MouseButtonEvent(s[0], s[1] == 1)); break;
                case RemoteInputKind.Wheel:
                    if (s[2] > 1) return false;
                    events.Add(RemoteInputEvent.WheelEvent(BinaryPrimitives.ReadInt16BigEndian(s), s[2] == 1)); break;
                case RemoteInputKind.Key:
                    if ((s[4] & ~3) != 0) return false;
                    events.Add(RemoteInputEvent.KeyEvent(BinaryPrimitives.ReadUInt16BigEndian(s), BinaryPrimitives.ReadUInt16BigEndian(s[2..]), (s[4] & 1) != 0, (s[4] & 2) != 0)); break;
                case RemoteInputKind.Gamepad:
                    events.Add(RemoteInputEvent.PadEvent(new GamepadState(BinaryPrimitives.ReadUInt16BigEndian(s), s[2], s[3],
                        BinaryPrimitives.ReadInt16BigEndian(s[4..]), BinaryPrimitives.ReadInt16BigEndian(s[6..]),
                        BinaryPrimitives.ReadInt16BigEndian(s[8..]), BinaryPrimitives.ReadInt16BigEndian(s[10..])))); break;
                case RemoteInputKind.ReleaseAll: events.Add(RemoteInputEvent.ReleaseAll); break;
            }
        }
        if (o != data.Length) return false;
        return true;
    }
}
