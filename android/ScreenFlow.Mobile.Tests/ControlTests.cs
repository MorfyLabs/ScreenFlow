using ScreenFlow.Core.Protocol;
using ScreenFlow.Mobile;

namespace ScreenFlow.Mobile.Tests;

/// <summary>Controlar o PC pelo celular: cada bloqueio e cada resposta do PC vira um aviso claro.</summary>
public class ControlTests
{
    [Fact]
    public void Direct_connection_to_a_host_that_supports_it_can_be_controlled()
        => Assert.Null(PlayerController.ControlBlockFor(viaServer: false, selfView: false, hostSupports: true, connected: true));

    [Fact]
    public void Through_the_server_an_old_computer_or_server_is_named_as_the_reason()
    {
        Assert.Null(PlayerController.ControlBlockFor(viaServer: true, selfView: false, hostSupports: true, connected: true));
        Assert.Contains("2.0.3", PlayerController.ControlBlockFor(viaServer: true, selfView: false, hostSupports: false, connected: true));
    }

    [Theory]
    [InlineData(false, true, true, true)]   // vendo a própria tela
    [InlineData(false, false, true, false)] // ainda não conectou
    [InlineData(false, false, false, true)] // PC sem controle remoto
    public void Other_blockers_explain_themselves(bool viaServer, bool selfView, bool hostSupports, bool connected)
        => Assert.False(string.IsNullOrWhiteSpace(PlayerController.ControlBlockFor(viaServer, selfView, hostSupports, connected)));

    [Fact]
    public void Host_answers_are_translated_and_never_shown_as_raw_codes()
    {
        Assert.Null(PlayerController.ControlNoteText(null));
        Assert.Contains("recusou", PlayerController.ControlNoteText(ControlGrantMessage.NoteDenied));
        Assert.DoesNotContain("not-allowed", PlayerController.ControlNoteText(ControlGrantMessage.NoteNotAllowed));
        Assert.Contains("driver", PlayerController.ControlNoteText(ControlGrantMessage.NoteNoGamepadDriver));
    }
}
