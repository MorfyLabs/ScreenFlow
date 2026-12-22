using Android.Views;
using Android.Widget;
using ScreenFlow.Mobile;

namespace ScreenFlow.Phone.Ui;

/// <summary>Uma tela. A lógica fica no <see cref="AppCore"/>; a tela só desenha e chama.</summary>
public abstract class Page
{
    public MainActivity Host { get; internal set; } = null!;
    protected Kit K => Host.Kit;
    protected AppCore Core => ScreenFlowApp.Instance.Core;
    public virtual string? Title => null;
    /// <summary>Ocupa a tela toda, sem barras (player).</summary>
    public virtual bool Immersive => false;
    /// <summary>Uma das cinco abas (a barra de baixo marca).</summary>
    public virtual int Tab => -1;
    protected virtual Topic Watches => Topic.All;

    public abstract View Create();
    protected virtual void Refresh() { }
    public void Changed(Topic topic) { if ((topic & Watches) != 0) Refresh(); }
    public virtual bool OnBack() => false;
    public virtual void Hidden() { }
    public virtual void Shown() { }
}

/// <summary>Uma tela que rola; redesenha o conteúdo sem perder a posição.</summary>
public abstract class ScrollPage : Page
{
    private LinearLayout? _column;

    public override View Create()
    {
        var scroll = new ScrollView(Host) { FillViewport = false };
        _column = K.Column();
        _column.SetPadding(K.Dp(18), K.Dp(8), K.Dp(18), K.Dp(28));
        // Em tablet e deitado, o conteúdo não estica: fica centralizado.
        var width = Host.Resources!.Configuration!.ScreenWidthDp;
        var frame = new FrameLayout(Host);
        frame.AddView(_column, new FrameLayout.LayoutParams(width > 720 ? K.Dp(720) : ViewGroup.LayoutParams.MatchParent, ViewGroup.LayoutParams.WrapContent, GravityFlags.CenterHorizontal));
        scroll.AddView(frame);
        Build(_column);
        return scroll;
    }

    protected override void Refresh()
    {
        if (_column is null) return;
        _column.RemoveAllViews();
        Build(_column);
    }

    protected abstract void Build(LinearLayout column);
}
