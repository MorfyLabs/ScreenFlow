//! Assinatura digital (Authenticode) de um arquivo, conferida pelo Windows (WinVerifyTrust), como o `Authenticode` da
//! versão em C#.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Security::Cryptography::{
    CERT_FIND_SUBJECT_CERT, CERT_NAME_SIMPLE_DISPLAY_TYPE, CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED, CERT_QUERY_FORMAT_FLAG_BINARY,
    CERT_QUERY_OBJECT_FILE, CMSG_SIGNER_CERT_INFO_PARAM, CertCloseStore, CertFindCertificateInStore, CertFreeCertificateContext,
    CertGetNameStringW, CryptMsgClose, CryptMsgGetParam, CryptQueryObject, HCERTSTORE, PKCS_7_ASN_ENCODING, X509_ASN_ENCODING,
};
use windows_sys::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO, WTD_CHOICE_FILE, WTD_REVOKE_NONE,
    WTD_STATEACTION_IGNORE, WTD_UI_NONE, WinVerifyTrust,
};

/// TRUST_E_NOSIGNATURE: o arquivo não tem assinatura.
pub const NO_SIGNATURE: i32 = 0x800B0100u32 as i32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Valid,
    Unsigned,
    Invalid,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub kind: Kind,
    pub code: i32,
    pub signer: Option<String>,
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

/// 0 quando a assinatura é válida e confiável para o Windows; senão o código do erro (HRESULT).
pub fn trust_code(path: &Path) -> i32 {
    let name = wide(path);
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: name.as_ptr(),
        hFile: null_mut(),
        pgKnownSubject: null_mut(),
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        pPolicyCallbackData: null_mut(),
        pSIPClientData: null_mut(),
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
        dwStateAction: WTD_STATEACTION_IGNORE,
        hWVTStateData: null_mut(),
        pwszURLReference: null_mut(),
        dwProvFlags: 0,
        dwUIContext: 0,
        pSignatureSettings: null_mut(),
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // INVALID_HANDLE_VALUE como janela: sem nenhuma interface.
    unsafe { WinVerifyTrust(-1isize as _, &mut action, (&mut data as *mut WINTRUST_DATA).cast()) }
}

/// O nome de quem assinou (o "nome simples" do certificado), lido da assinatura embutida no arquivo.
fn signer(path: &Path) -> Option<String> {
    let name = wide(path);
    let mut store: HCERTSTORE = null_mut();
    let mut message: *mut core::ffi::c_void = null_mut();
    let (mut encoding, mut content, mut format) = (0, 0, 0);
    let ok = unsafe {
        CryptQueryObject(
            CERT_QUERY_OBJECT_FILE,
            name.as_ptr().cast(),
            CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED,
            CERT_QUERY_FORMAT_FLAG_BINARY,
            0,
            &mut encoding,
            &mut content,
            &mut format,
            &mut store,
            &mut message,
            null_mut(),
        )
    };
    if ok == 0 {
        return None;
    }
    let result = (|| {
        let mut size = 0u32;
        if unsafe { CryptMsgGetParam(message, CMSG_SIGNER_CERT_INFO_PARAM, 0, null_mut(), &mut size) } == 0 || size == 0 {
            return None;
        }
        let mut info = vec![0u64; (size as usize).div_ceil(8)];
        if unsafe { CryptMsgGetParam(message, CMSG_SIGNER_CERT_INFO_PARAM, 0, info.as_mut_ptr().cast(), &mut size) } == 0 {
            return None;
        }
        let certificate = unsafe {
            CertFindCertificateInStore(store, X509_ASN_ENCODING | PKCS_7_ASN_ENCODING, 0, CERT_FIND_SUBJECT_CERT, info.as_ptr().cast(), null())
        };
        if certificate.is_null() {
            return None;
        }
        let length = unsafe { CertGetNameStringW(certificate, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, null(), null_mut(), 0) };
        let mut buffer = vec![0u16; length.max(1) as usize];
        let written = unsafe { CertGetNameStringW(certificate, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, null(), buffer.as_mut_ptr(), length) };
        unsafe { CertFreeCertificateContext(certificate) };
        let text = String::from_utf16_lossy(&buffer[..written.saturating_sub(1) as usize]);
        Some(text)
    })();
    unsafe {
        if !message.is_null() {
            CryptMsgClose(message);
        }
        if !store.is_null() {
            CertCloseStore(store, 0);
        }
    }
    result
}

/// Válida (com quem assinou), sem assinatura, ou inválida (adulterado, certificado não confiável).
pub fn verify(path: &Path) -> Status {
    let code = trust_code(path);
    if code == NO_SIGNATURE {
        return Status { kind: Kind::Unsigned, code, signer: None };
    }
    if code != 0 {
        return Status { kind: Kind::Invalid, code, signer: None };
    }
    match signer(path) {
        Some(name) => Status { kind: Kind::Valid, code: 0, signer: Some(name) },
        None => Status { kind: Kind::Invalid, code, signer: None },
    }
}
