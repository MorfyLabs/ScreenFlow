using System.Buffers;
using System.Buffers.Binary;

namespace ScreenFlow.Core.Protocol;

public sealed record AssembledFrame(uint FrameId, byte[] Data, bool Keyframe, long TimestampUs, bool AfterGap)
{
    /// <summary>
    /// Os bytes do frame em <see cref="Data"/> (que, com <see cref="Pooled"/>, é um buffer alugado e pode ser maior).
    /// </summary>
    public int Length { get; init; } = Data.Length;

    /// <summary>(1.8.0) <see cref="Data"/> veio do <see cref="System.Buffers.ArrayPool{T}"/>: quem consome chama <see cref="Return"/>.</summary>
    public bool Pooled { get; init; }

    private int _returned;

    /// <summary>
    /// Devolve o buffer ao pool (só se ele veio de lá; seguro chamar mais de uma vez). Depois disso <see cref="Data"/> não
    /// pode mais ser lido.
    /// </summary>
    public void Return()
    {
        if (Pooled && Interlocked.Exchange(ref _returned, 1) == 0) System.Buffers.ArrayPool<byte>.Shared.Return(Data);
    }
}

/// <summary>Pedido de retransmissão. <see cref="Missing"/> vazio pede o frame inteiro (1.1.1: o frame sumiu todo).</summary>
public sealed record NackRequest(uint FrameId, ushort[] Missing);

/// <summary>
/// Remonta frames de vídeo a partir dos pacotes UDP, recupera perdas com FEC, pede retransmissão (NACK)
/// e descarta frames que não completam a tempo. Entrega sempre em ordem de frameId.
/// </summary>
/// <remarks>
/// O NACK sai quando o frame fica parado (nenhum pacote dele por <c>nackDelay</c>): com o ritmo de envio do host um frame
/// grande chega aos poucos, e pedir antes disso pediria pacotes que ainda estão a caminho. Se a retransmissão também se
/// perde, o pedido se repete (até <see cref="MaxNacksPerFrame"/> vezes, espaçado pelo RTT) enquanto houver prazo.
/// </remarks>
public sealed class FrameReassembler
{
    private const int MaxMissingFramesPerTick = 8;

    /// <summary>
    /// Maior distância entre o FrameId que chegou e o esperado. Passou disso (para a frente ou para trás), o host reiniciou
    /// ou a rede ficou muda por uns 6 s a 165 FPS: o estado é descartado e a remontagem recomeça no id novo, em vez de
    /// percorrer id por id (um id de 2^31 de distância travaria a thread de recebimento).
    /// </summary>
    public const int MaxFrameJump = 1024;

    private readonly SortedDictionary<uint, Assembly> _frames = new();
    private readonly Dictionary<uint, (TimeSpan Last, int Count)> _wholeFrameNacks = new();
    private readonly TimeSpan _nackDelay;
    private readonly MediaPacketType _dataType;
    private readonly MediaPacketType _fecType;
    private TimeSpan _deadline;
    private uint _nextFrame;
    private bool _started;
    private bool _gapPending;

    /// <param name="dataType">Faixa remontada: <see cref="MediaPacketType.Video"/> (a tela) ou <see cref="MediaPacketType.CameraVideo"/>
    /// (a câmera que vai junto). Pacotes da outra faixa são ignorados.</param>
    /// <summary>
    /// (1.8.0) Os frames prontos vêm em buffers alugados do <see cref="System.Buffers.ArrayPool{T}"/> (ver
    /// <see cref="AssembledFrame.Return"/>): quem consome devolve depois de decodificar. Desligado, cada frame tem um array
    /// próprio do tamanho exato (o padrão, para quem guarda o frame).
    /// </summary>
    public bool PooledFrames { get; init; }

    public FrameReassembler(TimeSpan? nackDelay = null, TimeSpan? deadline = null, MediaPacketType dataType = MediaPacketType.Video)
    {
        _nackDelay = nackDelay ?? TimeSpan.FromMilliseconds(8);
        _deadline = deadline ?? TimeSpan.FromMilliseconds(120);
        _dataType = dataType;
        _fecType = VideoTrack.FecType(dataType) ?? throw new ArgumentException("Só faixas de vídeo são remontadas.", nameof(dataType));
    }

    /// <summary>Quanto um frame incompleto pode segurar os seguintes antes de ser descartado.</summary>
    public TimeSpan Deadline
    {
        get => _deadline;
        set => _deadline = TimeSpan.FromTicks(Math.Clamp(value.Ticks, TimeSpan.FromMilliseconds(40).Ticks, TimeSpan.FromSeconds(1).Ticks));
    }

    /// <summary>Espera mínima entre dois NACKs do mesmo frame (o viewer ajusta pelo RTT).</summary>
    public TimeSpan NackRetryInterval { get; set; } = TimeSpan.FromMilliseconds(25);

    public int MaxNacksPerFrame { get; set; } = 3;

    /// <summary>
    /// O host atende NACK de frame inteiro (1.1.1). Sem isso, um frame que sumiu todo é pulado na metade do prazo, como
    /// antes; com isso ele é pedido de novo e só é pulado no fim do prazo.
    /// </summary>
    public bool WholeFrameNack { get; set; }

    public long FramesCompleted { get; private set; }

    /// <summary>Todos os frames que não foram entregues: <see cref="FramesExpired"/> + <see cref="FramesMissing"/> + <see cref="FramesSuperseded"/>.</summary>
    public long FramesDropped => FramesExpired + FramesMissing + FramesSuperseded;

    /// <summary>Frames que chegaram em parte e venceram o prazo sem completar.</summary>
    public long FramesExpired { get; private set; }

    /// <summary>Frames dos quais nenhum pacote chegou.</summary>
    public long FramesMissing { get; private set; }

    /// <summary>Frames incompletos pulados porque um keyframe mais novo já estava completo.</summary>
    public long FramesSuperseded { get; private set; }

    public long PacketsRecoveredByFec { get; private set; }

    /// <summary>Buracos preenchidos por pacotes retransmitidos (depois de um NACK).</summary>
    public long PacketsRecoveredByNack { get; private set; }

    public long NacksSent { get; private set; }

    /// <summary>Vezes que o estado foi descartado por um salto de FrameId (host reiniciado ou rede muda por muito tempo).</summary>
    public long Resyncs { get; private set; }

    /// <summary>Pacotes recusados por cabeçalho impossível (Count acima do que o host produz, frame grande demais).</summary>
    public long PacketsRejected { get; private set; }

    /// <summary>Adiciona um pacote de vídeo ou FEC da faixa. Retorna os frames que ficaram prontos, em ordem.</summary>
    public List<AssembledFrame> Add(in MediaHeader header, ReadOnlySpan<byte> payload, TimeSpan now)
    {
        var ready = new List<AssembledFrame>();
        Add(header, payload, now, ready);
        return ready;
    }

    /// <summary>
    /// O mesmo que <see cref="Add(in MediaHeader, ReadOnlySpan{byte}, TimeSpan)"/>, mas acrescenta os frames prontos em
    /// <paramref name="ready"/> (a lista que quem chama reaproveita), sem alocar uma lista por pacote.
    /// </summary>
    public void Add(in MediaHeader header, ReadOnlySpan<byte> payload, TimeSpan now, List<AssembledFrame> ready)
    {
        if (header.Type != _dataType && header.Type != _fecType) return;
        if (header.Count == 0) return;
        if (header.Count > Packetizer.MaximumReceivedPacketsPerFrame)
        {
            PacketsRejected++; // o host nunca produz isso: pacote forjado ou corrompido
            return;
        }
        if (!_started)
        {
            _started = true;
            _nextFrame = header.FrameId;
        }
        var distance = (int)(header.FrameId - _nextFrame);
        if (distance is > MaxFrameJump or < -MaxFrameJump) Resync(header.FrameId);
        else if (distance < 0) return; // atrasado demais, já foi entregue ou descartado

        if (!_frames.TryGetValue(header.FrameId, out var frame))
        {
            if (_frames.Count > 512) return; // proteção de memória
            frame = new Assembly(header, now);
            _frames[header.FrameId] = frame;
            _wholeFrameNacks.Remove(header.FrameId);
        }
        frame.LastSeen = now;

        if (header.Type == _dataType)
        {
            var added = frame.AddData(header.Index, payload, out var rejected);
            if (rejected) PacketsRejected++;
            if (added && header.Flags.HasFlag(MediaPacketFlags.Retransmit)) PacketsRecoveredByNack++;
        }
        else frame.AddParity(header.Index, payload, header.Flags.HasFlag(MediaPacketFlags.SpreadFec));

        PacketsRecoveredByFec += frame.TryRecover();
        Drain(ready);
        if (frame.Complete && frame.Keyframe && _frames.ContainsKey(header.FrameId))
        {
            SkipToKeyframe(header.FrameId);
            Drain(ready);
        }
    }

    /// <summary>Descarta tudo o que estava sendo remontado e recomeça em <paramref name="frameId"/> (o próximo keyframe refaz a imagem).</summary>
    private void Resync(uint frameId)
    {
        FramesSuperseded += _frames.Count;
        foreach (var frame in _frames.Values) frame.Release();
        _frames.Clear();
        _wholeFrameNacks.Clear();
        _nextFrame = frameId;
        _gapPending = true;
        Resyncs++;
    }

    /// <summary>
    /// Chamado periodicamente: gera NACKs para buracos e descarta frames vencidos. <paramref name="inputPending"/> diz que
    /// ainda há pacotes esperando para serem lidos (o PC ficou ocupado): o prazo dobra, porque os pacotes que faltam
    /// podem estar ali.
    /// </summary>
    public (List<NackRequest> Nacks, List<AssembledFrame> Ready, int Dropped) Tick(TimeSpan now, bool inputPending = false)
    {
        var nacks = new List<NackRequest>();
        var ready = new List<AssembledFrame>();
        var droppedBefore = FramesDropped;
        var deadline = inputPending ? _deadline * 2 : _deadline;

        uint? keyframe = null;
        foreach (var (id, frame) in _frames)
        {
            if (frame.Complete || frame.Nacks >= MaxNacksPerFrame) continue;
            if (now - frame.LastSeen < _nackDelay || now - frame.FirstSeen >= deadline) continue;
            if (frame.Nacks > 0 && now - frame.LastNack < NackRetryInterval) continue;
            // Parado: tudo que vinha já devia ter chegado, então o FEC pode usar qualquer paridade que chegou.
            frame.MarkAllDue();
            PacketsRecoveredByFec += frame.TryRecover();
            if (frame.Complete)
            {
                if (frame.Keyframe) keyframe = id;
                continue;
            }
            var missing = frame.MissingIndices();
            if (missing.Length is 0 or > 512) continue;
            nacks.Add(new NackRequest(id, missing));
            frame.Nacks++;
            frame.LastNack = now;
            NacksSent++;
        }

        if (keyframe is { } completed) SkipToKeyframe(completed);

        // Descarta o frame esperado se venceu.
        while (_frames.TryGetValue(_nextFrame, out var head) && !head.Complete && now - head.FirstSeen > deadline)
        {
            head.Release();
            _frames.Remove(_nextFrame);
            _nextFrame++;
            FramesExpired++;
            _gapPending = true;
        }

        // O frame esperado não chegou nada, mas um mais novo já chegou: pede o frame inteiro e, no fim do prazo, pula.
        if (!_frames.ContainsKey(_nextFrame) && _frames.Count > 0)
        {
            var first = _frames.First();
            var waited = now - first.Value.FirstSeen;
            if (WholeFrameNack && waited >= _nackDelay) NackMissingFrames(first.Key, now, nacks);
            if (waited > (WholeFrameNack ? deadline : deadline / 2))
            {
                for (var id = _nextFrame; id != first.Key; id++) _wholeFrameNacks.Remove(id);
                FramesMissing += first.Key - _nextFrame;
                _nextFrame = first.Key;
                _gapPending = true;
            }
        }
        Drain(ready);
        return (nacks, ready, (int)(FramesDropped - droppedBefore));
    }

    private void NackMissingFrames(uint firstPresent, TimeSpan now, List<NackRequest> nacks)
    {
        var asked = 0;
        for (var id = _nextFrame; id != firstPresent && asked < MaxMissingFramesPerTick; id++, asked++)
        {
            _wholeFrameNacks.TryGetValue(id, out var state);
            if (state.Count >= MaxNacksPerFrame || (state.Count > 0 && now - state.Last < NackRetryInterval)) continue;
            nacks.Add(new NackRequest(id, []));
            _wholeFrameNacks[id] = (now, state.Count + 1);
            NacksSent++;
        }
    }

    /// <summary>
    /// Um keyframe completo recomeça a imagem: os frames presos antes dele (um incompleto e os que dependem dele) não
    /// precisam mais esperar o prazo.
    /// </summary>
    private void SkipToKeyframe(uint keyframeId)
    {
        if (keyframeId == _nextFrame || IsOlder(keyframeId, _nextFrame)) return;
        while (_nextFrame != keyframeId)
        {
            if (_frames.Remove(_nextFrame, out var skipped))
            {
                skipped.Release();
                FramesSuperseded++;
            }
            else FramesMissing++;
            _wholeFrameNacks.Remove(_nextFrame);
            _nextFrame++;
        }
        _gapPending = false; // o keyframe recomeça a imagem: não precisa pedir outro
    }

    private void Drain(List<AssembledFrame> ready)
    {
        while (_frames.TryGetValue(_nextFrame, out var frame) && frame.Complete)
        {
            _frames.Remove(_nextFrame);
            var (data, length) = frame.Build(PooledFrames);
            ready.Add(new AssembledFrame(_nextFrame, data, frame.Keyframe, frame.TimestampUs, _gapPending && !frame.Keyframe) { Length = length, Pooled = PooledFrames });
            frame.Release(); // os pedaços voltam ao pool: Build já copiou tudo para o frame entregue
            _gapPending = false;
            FramesCompleted++;
            _nextFrame++;
        }
    }

    private static bool IsOlder(uint a, uint b) => (int)(a - b) < 0;

    /// <summary>
    /// Um frame em remontagem. Os pedaços ficam em arrays emprestados do <see cref="ArrayPool{T}"/> (o payload recebido
    /// mora num buffer que o viewer reaproveita a cada pacote, então precisa ser copiado), com o tamanho real à parte; ao
    /// entregar, descartar ou ressincronizar o frame, <see cref="Release"/> devolve tudo.
    /// </summary>
    private sealed class Assembly
    {
        /// <summary>Teto de bytes de um frame: 8 MiB, quase o dobro de um keyframe 4K de 150 Mbps (~4,7 MB).</summary>
        private const int MaxFrameBytes = 8 * 1024 * 1024;

        private readonly byte[]?[] _data;
        private readonly int[] _dataLength;
        private readonly byte[]?[] _parity;
        private readonly int[] _parityLength;
        private readonly int _groupSize;
        private bool _spread;
        private int _received;
        private long _bytes;
        private int _due = -1;

        public Assembly(in MediaHeader header, TimeSpan now)
        {
            _data = new byte[header.Count][];
            _dataLength = new int[header.Count];
            _groupSize = Math.Max(1, (int)header.FecGroupSize);
            var groups = Packetizer.FecGroups(header.Count, _groupSize);
            _parity = new byte[groups][];
            _parityLength = new int[groups];
            Keyframe = header.Flags.HasFlag(MediaPacketFlags.Keyframe);
            TimestampUs = header.TimestampUs;
            FirstSeen = now;
            LastSeen = now;
        }

        public bool Keyframe { get; }
        public long TimestampUs { get; }
        public TimeSpan FirstSeen { get; }
        public TimeSpan LastSeen { get; set; }
        public TimeSpan LastNack { get; set; }
        public int Nacks { get; set; }
        public bool Complete => _received == _data.Length;

        private static byte[] Borrow(ReadOnlySpan<byte> payload)
        {
            var buffer = ArrayPool<byte>.Shared.Rent(payload.Length);
            payload.CopyTo(buffer);
            return buffer;
        }

        /// <summary>Guarda um pacote de dados. Retorna true se ele preencheu um buraco (não era repetido).</summary>
        /// <param name="rejected">O frame passaria do teto de bytes: o pacote foi recusado.</param>
        public bool AddData(int index, ReadOnlySpan<byte> payload, out bool rejected)
        {
            rejected = false;
            if ((uint)index >= _data.Length) return false;
            _due = Math.Max(_due, index - 1); // os dados saem em ordem: os anteriores já foram enviados
            if (_data[index] is not null) return false;
            if (_bytes + payload.Length > MaxFrameBytes)
            {
                rejected = true;
                return false;
            }
            _data[index] = Borrow(payload);
            _dataLength[index] = payload.Length;
            _bytes += payload.Length;
            _received++;
            return true;
        }

        public void AddParity(int group, ReadOnlySpan<byte> payload, bool spread)
        {
            if ((uint)group >= _parity.Length || payload.Length < 2) return;
            // A paridade do grupo g sai logo depois do pacote de dados (g + 1)·N - 1.
            _due = Math.Max(_due, Math.Min((group + 1) * _groupSize, _data.Length) - 1);
            if (_parity[group] is not null) return;
            _parity[group] = Borrow(payload);
            _parityLength[group] = payload.Length;
            _spread = spread;
        }

        /// <summary>O frame parou de chegar: qualquer pacote que falta já devia ter chegado.</summary>
        public void MarkAllDue() => _due = _data.Length - 1;

        public int TryRecover()
        {
            if (Complete) return 0;
            var recovered = 0;
            for (var g = 0; g < _parity.Length; g++)
            {
                var parity = _parity[g];
                if (parity is null) continue;
                Packetizer.GroupRange(g, _data.Length, _groupSize, _spread, out var start, out var step, out var end);
                var missing = -1;
                var missingCount = 0;
                for (var i = start; i < end; i += step)
                    if (_data[i] is null) { missing = i; if (++missingCount > 1) break; }
                // Só recupera o que já devia ter chegado: a paridade espalhada chega antes de parte do grupo, e
                // "recuperar" um pacote que ainda está a caminho só gastaria CPU (e enganaria a estatística).
                if (missingCount != 1 || missing > _due) continue;

                var parityBody = _parityLength[g] - 2;
                var buffer = ArrayPool<byte>.Shared.Rent(parityBody);
                parity.AsSpan(2, parityBody).CopyTo(buffer);
                var length = BinaryPrimitives.ReadUInt16BigEndian(parity);
                for (var i = start; i < end; i += step)
                {
                    if (i == missing) continue;
                    Packetizer.Xor(buffer.AsSpan(0, parityBody), _data[i].AsSpan(0, _dataLength[i]));
                    length ^= (ushort)_dataLength[i];
                }
                if (length > parityBody)
                {
                    ArrayPool<byte>.Shared.Return(buffer);
                    continue;
                }
                _data[missing] = buffer;
                _dataLength[missing] = length;
                _bytes += length;
                _received++;
                recovered++;
            }
            return recovered;
        }

        public ushort[] MissingIndices()
        {
            var list = new List<ushort>();
            for (var i = 0; i < _data.Length; i++) if (_data[i] is null) list.Add((ushort)i);
            return list.ToArray();
        }

        public (byte[] Data, int Length) Build(bool pooled)
        {
            var total = 0;
            foreach (var length in _dataLength) total += length;
            // (1.8.0) Um frame 4K tem ~125 KB: um array novo por frame vai para o LOH e cada coleta vira gen2 (medido: 138
            // coletas gen2 em 3.600 frames). Alugado do pool, o buffer volta depois que o decoder o consome.
            var result = pooled ? System.Buffers.ArrayPool<byte>.Shared.Rent(Math.Max(1, total)) : new byte[total];
            var offset = 0;
            for (var i = 0; i < _data.Length; i++)
            {
                _data[i].AsSpan(0, _dataLength[i]).CopyTo(result.AsSpan(offset));
                offset += _dataLength[i];
            }
            return (result, total);
        }

        /// <summary>Devolve os pedaços ao pool. Seguro chamar mais de uma vez; depois disso o frame não serve mais para montar.</summary>
        public void Release()
        {
            for (var i = 0; i < _data.Length; i++)
            {
                if (_data[i] is { } part) ArrayPool<byte>.Shared.Return(part);
                _data[i] = null;
            }
            for (var i = 0; i < _parity.Length; i++)
            {
                if (_parity[i] is { } part) ArrayPool<byte>.Shared.Return(part);
                _parity[i] = null;
            }
        }
    }
}
