using Android.App;
using Android.Content;
using Android.Widget;

namespace ScreenFlow.Phone;

[BroadcastReceiver(Name = "com.morfy3d.screenflow.InstallStatusReceiver", Enabled = true, Exported = false)]
public sealed class AndroidInstallStatusReceiver : BroadcastReceiver
{
    private const string ExtraStatus = "android.content.pm.extra.STATUS";
    private const string ExtraStatusMessage = "android.content.pm.extra.STATUS_MESSAGE";
    private const string ExtraConfirmationIntent = "android.intent.extra.INTENT";

    public override void OnReceive(Context? context, Intent? intent)
    {
        if (context is null || intent is null) return;

        var status = intent.GetIntExtra(ExtraStatus, int.MinValue);

        // PackageInstaller.STATUS_PENDING_USER_ACTION (-1): o sistema exige que a pessoa confirme a instalação.
        if (status == -1)
        {
            var confirmation = intent.GetParcelableExtra(ExtraConfirmationIntent) as Intent;
            if (confirmation is not null)
            {
                confirmation.AddFlags(ActivityFlags.NewTask);
                context.StartActivity(confirmation);
            }
            return;
        }

        if (status == 0)
        {
            Toast.MakeText(context, "ScreenFlow atualizado com sucesso.", ToastLength.Long)!.Show();
            return;
        }

        var detail = intent.GetStringExtra(ExtraStatusMessage);
        var message = string.IsNullOrWhiteSpace(detail)
            ? "O Android recusou a instalação. Verifique a assinatura e a versão do APK."
            : "Não foi possível instalar a atualização: " + detail;
        Toast.MakeText(context, message, ToastLength.Long)!.Show();
    }
}
