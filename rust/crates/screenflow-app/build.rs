//! Põe o ícone, a versão e o manifesto do Windows dentro do ScreenFlow.exe. Precisa do compilador de recursos do Windows:
//! conferindo o código em outro sistema, o programa sai sem eles.

fn main() {
    println!("cargo:rerun-if-changed=windows");
    #[cfg(windows)]
    resources();
}

#[cfg(windows)]
fn resources() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("windows/screenflow.ico")
        .set_manifest_file("windows/ScreenFlow.manifest")
        .set_language(0x0416)
        .set("ProductName", "ScreenFlow")
        .set("FileDescription", "ScreenFlow")
        .set("InternalName", "ScreenFlow")
        .set("OriginalFilename", "ScreenFlow.exe");
    if let Err(error) = resource.compile() {
        panic!("o ícone e o manifesto não entraram no ScreenFlow.exe: {error}");
    }
}
