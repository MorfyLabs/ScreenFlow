namespace ScreenFlow.Infrastructure.Media;

/// <summary>
/// Transforma a saída do codificador do Android em quadros inteiros. Alguns codificadores entregam um quadro grande em
/// pedaços (BUFFER_FLAG_PARTIAL_FRAME): mandar cada pedaço como um quadro deixa a imagem de quem assiste quebrada.
/// Também guarda o SPS/PPS (config) e o coloca na frente de cada quadro-chave, para quem entra no meio conseguir abrir.
/// </summary>
public sealed class EncodedFrameAssembler
{
    private readonly List<byte[]> _parts = [];
    private byte[] _config = [];
    private bool _keyframe;

    /// <summary>Recebe um pedaço da saída; devolve o quadro quando ele fica completo.</summary>
    public (byte[] Data, bool Keyframe)? Add(byte[] data, bool keyframe, bool config, bool partial)
    {
        if (config)
        {
            _config = data;
            return null;
        }
        _parts.Add(data);
        _keyframe |= keyframe;
        if (partial) return null;
        var frame = _parts.Count == 1 ? _parts[0] : [.. _parts.SelectMany(p => p)];
        var key = _keyframe;
        _parts.Clear();
        _keyframe = false;
        if (frame.Length == 0) return null;
        if (key && _config.Length > 0 && !frame.AsSpan().StartsWith(_config)) frame = [.. _config, .. frame];
        return (frame, key);
    }
}
