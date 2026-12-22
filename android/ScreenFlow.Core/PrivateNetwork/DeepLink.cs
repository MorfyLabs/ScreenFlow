using System.IO.Pipes;
using System.Security.Cryptography;
using System.Text;
using ScreenFlow.Core.Diagnostics;

namespace ScreenFlow.Core.PrivateNetwork;

public enum DeepLinkKind { None, Invite, Rejected }

public sealed record DeepLinkRequest(DeepLinkKind Kind, string? Token = null, string? Reason = null)
{
    public static readonly DeepLinkRequest None = new(DeepLinkKind.None);
}

/// <summary>
/// O que fazer com os argumentos com que o app foi aberto quando um deles é um link <c>screenflow://</c>.
/// </summary>
/// <remarks>
/// Quando o Windows abre um link, o app recebe <b>um único argumento</b>: o link. Se vier mais alguma coisa junto, alguém pôs
/// aspas e opções dentro do endereço (<c>screenflow://x" --servidor ...</c>) para entregar opções ao app, que lê a linha de
/// comando para coisas como virar servidor. Nesse caso tudo é ignorado, inclusive as outras opções, e o app abre como se nada
/// tivesse sido passado. O link também precisa ser exatamente <c>screenflow://network/join/&lt;token&gt;</c>, sem nada antes nem depois.
/// </remarks>
public static class DeepLink
{
    public static DeepLinkRequest Parse(IReadOnlyList<string> arguments)
    {
        if (!arguments.Any(a => a.Contains("screenflow:", StringComparison.OrdinalIgnoreCase))) return DeepLinkRequest.None;
        if (arguments.Count != 1) return new DeepLinkRequest(DeepLinkKind.Rejected, Reason: "O link veio junto com outros argumentos.");
        var argument = arguments[0];
        var token = InviteLink.ExtractToken(argument);
        if (token is null || argument.Length != Invite.LinkPrefix.Length + token.Length || !argument.StartsWith(Invite.LinkPrefix, StringComparison.OrdinalIgnoreCase))
            return new DeepLinkRequest(DeepLinkKind.Rejected, Reason: "O link de convite não é válido.");
        return new DeepLinkRequest(DeepLinkKind.Invite, token);
    }
}

/// <summary>
/// Como uma segunda cópia do app entrega o link à primeira: um pipe com nome só desta sessão do Windows e só deste usuário
/// (<see cref="PipeOptions.CurrentUserOnly"/> nos dois lados: o cliente também confere quem é o dono do pipe, o que impede
/// outro usuário de criar um pipe igual antes). Só trafega o token já validado; quem recebe valida de novo e não executa nada.
/// </summary>
public sealed class DeepLinkChannel : IDisposable
{
    private const string Magic = "SFLINK1 ";
    private const int MaxMessage = 2048;
    private readonly string _name;
    private readonly CancellationTokenSource _cts = new();
    private Task? _loop;

    public DeepLinkChannel(string pipeName) => _name = pipeName;

    /// <summary>O token de um convite, já validado, chegou de outra cópia do app.</summary>
    public event Action<string>? InviteReceived;

    /// <summary>O nome do pipe: separa sessões do Windows (a conexão remota) e usuários.</summary>
    public static string PipeNameFor(int sessionId, string userName)
        => $"ScreenFlow.Link.{sessionId}.{Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(userName.ToUpperInvariant())), 0, 8)}";

    public void Start() => _loop ??= Task.Run(() => RunAsync(_cts.Token));

    private async Task RunAsync(CancellationToken cancellation)
    {
        while (!cancellation.IsCancellationRequested)
        {
            try
            {
                await using var server = new NamedPipeServerStream(_name, PipeDirection.In, 1, PipeTransmissionMode.Byte,
                    PipeOptions.Asynchronous | PipeOptions.CurrentUserOnly);
                await server.WaitForConnectionAsync(cancellation).ConfigureAwait(false);
                using var timeout = CancellationTokenSource.CreateLinkedTokenSource(cancellation);
                timeout.CancelAfter(TimeSpan.FromSeconds(2));
                var token = await ReadTokenAsync(server, timeout.Token).ConfigureAwait(false);
                if (token is not null) InviteReceived?.Invoke(token);
            }
            catch (OperationCanceledException) when (cancellation.IsCancellationRequested) { break; }
            catch (OperationCanceledException) { /* o cliente demorou: descarta */ }
            catch (IOException) { /* cliente caiu no meio */ }
            catch (Exception e) when (e is UnauthorizedAccessException or ObjectDisposedException)
            {
                // Outra cópia já é dona do pipe, ou nos fecharam. Espera um pouco antes de tentar de novo.
                try { await Task.Delay(500, cancellation).ConfigureAwait(false); }
                catch (OperationCanceledException) { break; }
                if (e is ObjectDisposedException) break;
            }
            catch (Exception e)
            {
                Log.Warn($"Canal de links do ScreenFlow: {e.Message}");
                try { await Task.Delay(500, cancellation).ConfigureAwait(false); }
                catch (OperationCanceledException) { break; }
            }
        }
    }

    private static async Task<string?> ReadTokenAsync(Stream stream, CancellationToken cancellation)
    {
        var buffer = new byte[MaxMessage];
        var length = 0;
        while (length < buffer.Length)
        {
            var read = await stream.ReadAsync(buffer.AsMemory(length), cancellation).ConfigureAwait(false);
            if (read == 0) break;
            length += read;
            if (Array.IndexOf(buffer, (byte)'\n', 0, length) >= 0) break;
        }
        var end = Array.IndexOf(buffer, (byte)'\n', 0, length);
        if (end < 0) return null;                                    // sem fim de linha (ou grande demais): lixo
        var text = Encoding.UTF8.GetString(buffer, 0, end).TrimEnd('\r');
        if (!text.StartsWith(Magic, StringComparison.Ordinal)) return null;
        var token = text[Magic.Length..];
        // Mesma validação do link inteiro: o canal não aceita nada que um link não aceitaria.
        return InviteLink.ExtractToken(Invite.LinkPrefix + token) == token ? token : null;
    }

    /// <summary>Entrega o token à cópia que já está aberta. false se ninguém ouviu (nenhuma cópia, ou outro dono do pipe).</summary>
    public static bool TrySend(string pipeName, string token, TimeSpan timeout)
    {
        if (InviteLink.ExtractToken(Invite.LinkPrefix + token) != token) return false;
        try
        {
            using var client = new NamedPipeClientStream(".", pipeName, PipeDirection.Out, PipeOptions.CurrentUserOnly);
            client.Connect((int)timeout.TotalMilliseconds);
            var bytes = Encoding.UTF8.GetBytes($"{Magic}{token}\n");
            client.Write(bytes, 0, bytes.Length);
            client.Flush();
            return true;
        }
        catch (Exception e) when (e is TimeoutException or IOException or UnauthorizedAccessException)
        {
            return false;
        }
    }

    public void Dispose()
    {
        _cts.Cancel();
        try { _loop?.Wait(TimeSpan.FromSeconds(1)); } catch (AggregateException) { }
        _cts.Dispose();
    }
}
