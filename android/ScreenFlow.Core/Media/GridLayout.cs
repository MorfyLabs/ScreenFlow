namespace ScreenFlow.Core.Media;

/// <summary>
/// (1.5.0) Divide uma área em células para ver várias transmissões lado a lado. Escolhe o número de colunas que deixa
/// cada célula o maior possível para um vídeo 16:9; a última linha, se incompleta, fica centralizada.
/// </summary>
public static class GridLayout
{
    private const double VideoRatio = 16.0 / 9.0;

    /// <summary>Quantas colunas e linhas usar para <paramref name="count"/> células numa área.</summary>
    public static (int Columns, int Rows) Shape(int count, int width, int height)
    {
        if (count <= 1) return (1, 1);
        var bestColumns = 1;
        var bestScore = -1.0;
        for (var columns = 1; columns <= count; columns++)
        {
            var rows = (count + columns - 1) / columns;
            var cellWidth = (double)width / columns;
            var cellHeight = (double)height / rows;
            // O que cabe de um vídeo 16:9 dentro da célula.
            var fitWidth = Math.Min(cellWidth, cellHeight * VideoRatio);
            var score = fitWidth * (fitWidth / VideoRatio);
            if (score > bestScore + 1e-6)
            {
                bestScore = score;
                bestColumns = columns;
            }
        }
        return (bestColumns, (count + bestColumns - 1) / bestColumns);
    }

    /// <summary>As células (em pixels, dentro de 0,0 até largura × altura) para <paramref name="count"/> janelas.</summary>
    public static IReadOnlyList<PixelRect> Cells(int count, int width, int height)
    {
        if (count <= 0 || width <= 0 || height <= 0) return [];
        var (columns, rows) = Shape(count, width, height);
        var result = new List<PixelRect>(count);
        for (var row = 0; row < rows; row++)
        {
            var inRow = Math.Min(columns, count - row * columns);
            var y0 = height * row / rows;
            var y1 = height * (row + 1) / rows;
            // Linha incompleta: as células ficam do mesmo tamanho das de cima e centralizadas.
            var cellWidth = width / columns;
            var offset = (width - cellWidth * inRow) / 2;
            for (var column = 0; column < inRow; column++)
                result.Add(new PixelRect(offset + cellWidth * column, y0, cellWidth, y1 - y0));
        }
        return result;
    }

    /// <summary>
    /// (1.7.6) Os quadros da chamada: cada um é um retângulo 16:9 do maior tamanho que cabe (como no Discord), com
    /// <paramref name="gap"/> entre eles, e o bloco inteiro fica centralizado na área. Antes cada quadro esticava até
    /// preencher a célula: numa janela larga e baixa dois quadros viravam duas colunas quase quadradas; assim o tamanho
    /// é sempre o mesmo formato, grande ou pequena a janela. A última linha, se incompleta, fica centralizada.
    /// </summary>
    public static IReadOnlyList<PixelRect> FitCells(int count, int width, int height, int gap)
    {
        if (count <= 0 || width <= 0 || height <= 0) return [];
        gap = Math.Max(0, gap);
        var bestColumns = 1;
        var bestWidth = -1.0;
        for (var columns = 1; columns <= count; columns++)
        {
            var rows = (count + columns - 1) / columns;
            var byWidth = (width - gap * (columns - 1)) / (double)columns;
            var byHeight = (height - gap * (rows - 1)) / (double)rows * VideoRatio;
            var fit = Math.Min(byWidth, byHeight);
            if (fit > bestWidth + 1e-6)
            {
                bestWidth = fit;
                bestColumns = columns;
            }
        }
        var tileWidth = Math.Max(1, (int)Math.Floor(bestWidth));
        var tileHeight = Math.Max(1, (int)Math.Floor(tileWidth / VideoRatio));
        var totalRows = (count + bestColumns - 1) / bestColumns;
        var blockHeight = totalRows * tileHeight + gap * (totalRows - 1);
        var top = Math.Max(0, (height - blockHeight) / 2);
        var result = new List<PixelRect>(count);
        for (var row = 0; row < totalRows; row++)
        {
            var inRow = Math.Min(bestColumns, count - row * bestColumns);
            var rowWidth = inRow * tileWidth + gap * (inRow - 1);
            var left = Math.Max(0, (width - rowWidth) / 2);
            for (var column = 0; column < inRow; column++)
                result.Add(new PixelRect(left + column * (tileWidth + gap), top + row * (tileHeight + gap), tileWidth, tileHeight));
        }
        return result;
    }
}
