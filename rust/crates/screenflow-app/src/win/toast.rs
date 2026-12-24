//! Os avisos do Windows (a central de ações), para quando a janela está em segundo plano (`NativeToast.cs`). Qualquer
//! falha devolve `false`, e quem chamou usa o balão do ícone: o aviso nunca se perde.

use super::APP_USER_MODEL_ID;
use crate::desk::NativeNotice;
use screenflow_room::log;
use std::sync::{Arc, Mutex};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::{DateTime, IReference, PropertyValue, TypedEventHandler};
use windows::UI::Notifications::{NotificationSetting, ToastDismissedEventArgs, ToastFailedEventArgs, ToastNotification, ToastNotificationManager};
use windows::core::{HSTRING, IInspectable, Interface};

const KEEP_ALIVE: usize = 24;
const GROUP: &str = "screenflow";

/// Os avisos do Windows deste programa.
pub struct Toasts {
    /// Sem uma referência, o Windows pode soltar os eventos antes do clique.
    live: Arc<Mutex<Vec<(i32, ToastNotification)>>>,
    next: i32,
}

impl Default for Toasts {
    fn default() -> Self {
        Toasts { live: Arc::default(), next: 1 }
    }
}

impl Toasts {
    /// Mostra o aviso. `clicked` roda no clique e `failed` se o Windows recusar depois de aceitar (os dois numa thread do
    /// sistema). Devolve `false` quando nem deu para tentar.
    pub fn show(&mut self, notice: &NativeNotice, clicked: impl Fn(String) + Send + 'static, failed: impl Fn() + Send + 'static) -> bool {
        match self.try_show(notice, clicked, failed) {
            Ok(shown) => shown,
            Err(error) => {
                log::warn(&format!("Notificação do Windows indisponível: {error}"));
                false
            }
        }
    }

    fn try_show(&mut self, notice: &NativeNotice, clicked: impl Fn(String) + Send + 'static, failed: impl Fn() + Send + 'static) -> windows::core::Result<bool> {
        let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_USER_MODEL_ID))?;
        // Num programa como este, o Windows responde erro ("elemento não encontrado") a essa pergunta enquanto nenhum aviso
        // dele tiver sido mostrado. Desistir aqui fazia o primeiro nunca sair: só o "desligado" de verdade segura o envio.
        match notifier.Setting() {
            Ok(setting) if setting != NotificationSetting::Enabled => {
                log::info(&format!("Notificações do Windows desligadas para o ScreenFlow ({}): usando o balão da bandeja.", setting.0));
                return Ok(false);
            }
            Ok(_) => {}
            Err(error) => log::debug(&format!("O Windows ainda não sabe dizer se as notificações estão ligadas: {error}")),
        }
        let xml = XmlDocument::new()?;
        xml.LoadXml(&HSTRING::from(build_xml(notice)))?;
        let toast = ToastNotification::CreateToastNotification(&xml)?;
        toast.SetTag(&HSTRING::from(tag(&notice.id)))?;
        toast.SetGroup(&HSTRING::from(GROUP))?;
        toast.SetExpirationTime(&hours_from_now(if notice.critical { 1 } else { 12 })?)?;
        let id = notice.id.clone();
        toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(move |_, _| {
            clicked(id.clone());
            Ok(())
        }))?;
        toast.Failed(&TypedEventHandler::<ToastNotification, ToastFailedEventArgs>::new(move |_, args| {
            let code = args.as_ref().and_then(|a| a.ErrorCode().ok()).map(|c| c.0).unwrap_or_default();
            log::warn(&format!("A notificação do Windows falhou (0x{code:X}): usando o balão da bandeja."));
            failed();
            Ok(())
        }))?;
        let number = self.next;
        self.next += 1;
        let live = self.live.clone();
        toast.Dismissed(&TypedEventHandler::<ToastNotification, ToastDismissedEventArgs>::new(move |_, _| {
            live.lock().unwrap().retain(|(n, _)| *n != number);
            Ok(())
        }))?;
        {
            let mut live = self.live.lock().unwrap();
            live.push((number, toast.clone()));
            if live.len() > KEEP_ALIVE {
                live.remove(0);
            }
        }
        notifier.Show(&toast)?;
        Ok(true)
    }

    /// Tira da central de ações o aviso que já foi lido no app.
    pub fn withdraw(&self, id: &str) {
        let removed = ToastNotificationManager::History()
            .and_then(|h| h.RemoveGroupedTagWithId(&HSTRING::from(tag(id)), &HSTRING::from(GROUP), &HSTRING::from(APP_USER_MODEL_ID)));
        if let Err(error) = removed {
            log::debug(&format!("Notificação não retirada: {error}"));
        }
    }
}

/// Daqui a tantas horas, no relógio do Windows (100 ns desde 1601).
fn hours_from_now(hours: i64) -> windows::core::Result<IReference<DateTime>> {
    const TICKS_PER_SECOND: i64 = 10_000_000;
    const UNIX_EPOCH: i64 = 116_444_736_000_000_000;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or_default();
    let time = DateTime { UniversalTime: UNIX_EPOCH + (now + hours * 3600) * TICKS_PER_SECOND };
    PropertyValue::CreateDateTime(time)?.cast()
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // O XML não aceita os outros caracteres de controle.
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

/// O XML do aviso. O som é sempre o do app, então o do Windows vai mudo.
fn build_xml(notice: &NativeNotice) -> String {
    let mut xml = format!("<toast launch=\"{}\"", escape(&notice.id));
    if notice.critical {
        xml.push_str(" duration=\"long\"");
    }
    xml.push_str("><visual><binding template=\"ToastGeneric\">");
    xml.push_str(&format!("<text>{}</text>", escape(&crate::i18n::tr(&notice.title))));
    if !notice.body.is_empty() {
        xml.push_str(&format!("<text>{}</text>", escape(&crate::i18n::tr(&notice.body))));
    }
    if notice.count > 1 {
        let count = format!("{} notificações", notice.count);
        xml.push_str(&format!("<text placement=\"attribution\">{}</text>", escape(&crate::i18n::tr(&count))));
    }
    xml.push_str("</binding></visual><audio silent=\"true\"/></toast>");
    xml
}

/// Um nome curto e sempre igual para o mesmo aviso (o Windows limita o tamanho): dois FNV-1a de 64 bits.
fn tag(id: &str) -> String {
    let hash = |seed: u64| id.bytes().fold(seed, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3));
    format!("{:016x}{:016x}", hash(0xCBF2_9CE4_8422_2325), hash(0x9E37_79B9_7F4A_7C15))
}
