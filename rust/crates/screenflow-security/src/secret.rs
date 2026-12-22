//! Senhas, PIN e convites nunca vão em texto puro para as configurações: são gravados como "esquema:base64" cifrado
//! pelo protetor registrado (no Windows, o DPAPI da conta: só esta conta, neste PC, abre). Porta de `SecretProtection.cs`.
//! Sem protetor (Linux, testes), o segredo simplesmente não é gravado.

use crate::b64;
use std::sync::{Arc, RwLock};

pub trait SecretProtector: Send + Sync {
    /// O prefixo gravado antes do segredo cifrado ("dpapi").
    fn scheme(&self) -> &str;
    fn protect(&self, data: &[u8]) -> Result<Vec<u8>, String>;
    fn unprotect(&self, data: &[u8]) -> Result<Vec<u8>, String>;
}

static PROTECTOR: RwLock<Option<Arc<dyn SecretProtector>>> = RwLock::new(None);

/// Registra quem cifra (o app faz isso antes de abrir as configurações). `None` tira o protetor.
pub fn register(protector: Option<Arc<dyn SecretProtector>>) {
    *PROTECTOR.write().unwrap_or_else(|e| e.into_inner()) = protector;
}

fn current() -> Option<Arc<dyn SecretProtector>> {
    PROTECTOR.read().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn available() -> bool {
    current().is_some()
}

/// O segredo cifrado para gravar, ou `None` (sem segredo, ou sem como cifrar).
pub fn protect(secret: Option<&str>) -> Option<String> {
    let secret = secret.filter(|s| !s.is_empty())?;
    let protector = current()?;
    let sealed = protector.protect(secret.as_bytes()).ok()?;
    Some(format!("{}:{}", protector.scheme(), b64::encode(sealed)))
}

/// Abre um segredo gravado por [`protect`]. `None` quando não abre (configurações de outro PC ou de outra conta).
pub fn unprotect(stored: Option<&str>) -> Option<String> {
    let stored = stored.filter(|s| !s.is_empty())?;
    let protector = current()?;
    let (scheme, data) = stored.split_once(':')?;
    if scheme.is_empty() || scheme != protector.scheme() {
        return None;
    }
    let plain = protector.unprotect(&b64::decode(data)?).ok()?;
    String::from_utf8(plain).ok()
}

/// O DPAPI do Windows na conta atual (`CryptProtectData` sem entropia extra, como o `ProtectedData` do .NET com
/// `DataProtectionScope.CurrentUser`), para abrir os segredos que a versão em C# gravou.
#[cfg(windows)]
pub struct Dpapi;

#[cfg(windows)]
impl SecretProtector for Dpapi {
    fn scheme(&self) -> &str {
        "dpapi"
    }

    fn protect(&self, data: &[u8]) -> Result<Vec<u8>, String> {
        dpapi::run(data, true)
    }

    fn unprotect(&self, data: &[u8]) -> Result<Vec<u8>, String> {
        dpapi::run(data, false)
    }
}

#[cfg(windows)]
mod dpapi {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};

    pub fn run(data: &[u8], protect: bool) -> Result<Vec<u8>, String> {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        // SAFETY: os ponteiros apontam para buffers válidos durante a chamada; a saída é liberada com LocalFree.
        let ok = unsafe {
            if protect {
                CryptProtectData(&input, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output)
            } else {
                CryptUnprotectData(&input, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output)
            }
        };
        if ok == 0 {
            return Err(format!("DPAPI falhou ({})", std::io::Error::last_os_error()));
        }
        // SAFETY: o DPAPI devolveu `cbData` bytes em `pbData`.
        let result = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
        unsafe { LocalFree(output.pbData as _) };
        Ok(result)
    }
}
