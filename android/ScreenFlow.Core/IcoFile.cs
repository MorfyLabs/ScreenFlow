namespace ScreenFlow.Core;

/// <summary>
/// (1.7.3) Monta um arquivo .ico com imagens PNG dentro (o formato que o Windows aceita desde o Vista). Serve para o
/// ícone do ScreenFlow fixado na barra de tarefas ficar na cor do tema.
/// </summary>
public static class IcoFile
{
    private static readonly byte[] PngSignature = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

    /// <param name="images">Cada tamanho (1 a 256 pixels, sem repetir) e o PNG dele.</param>
    public static byte[] Build(IReadOnlyList<(int Size, byte[] Png)> images)
    {
        if (images.Count is 0 or > 16) throw new ArgumentException("O .ico precisa de 1 a 16 imagens.", nameof(images));
        if (images.Any(i => i.Size is < 1 or > 256)) throw new ArgumentException("Cada imagem do .ico tem de 1 a 256 pixels.", nameof(images));
        if (images.Select(i => i.Size).Distinct().Count() != images.Count) throw new ArgumentException("Tamanhos repetidos no .ico.", nameof(images));
        if (images.Any(i => i.Png is null || i.Png.Length < PngSignature.Length || !i.Png.AsSpan(0, PngSignature.Length).SequenceEqual(PngSignature)))
            throw new ArgumentException("Cada imagem do .ico precisa ser um PNG.", nameof(images));

        using var stream = new MemoryStream();
        using var writer = new BinaryWriter(stream);
        writer.Write((ushort)0); // reservado
        writer.Write((ushort)1); // 1 = ícone
        writer.Write((ushort)images.Count);
        var offset = 6 + 16 * images.Count;
        foreach (var (size, png) in images)
        {
            writer.Write((byte)(size >= 256 ? 0 : size)); // 0 quer dizer 256
            writer.Write((byte)(size >= 256 ? 0 : size));
            writer.Write((byte)0); // sem paleta
            writer.Write((byte)0);
            writer.Write((ushort)1); // planos
            writer.Write((ushort)32); // bits por pixel
            writer.Write(png.Length);
            writer.Write(offset);
            offset += png.Length;
        }
        foreach (var (_, png) in images) writer.Write(png);
        writer.Flush();
        return stream.ToArray();
    }

    /// <summary>O nome do arquivo para uma cor ("screenflow-22c55e.ico"): cor nova, arquivo novo (o Windows guarda ícones por caminho).</summary>
    public static string NameFor(byte r, byte g, byte b) => $"screenflow-{r:x2}{g:x2}{b:x2}.ico";
}
