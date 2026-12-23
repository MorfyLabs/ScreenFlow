//! Põe o ícone, a versão e o manifesto do Windows dentro do ScreenFlow.exe. Precisa do compilador de recursos do Windows:
//! conferindo o código em outro sistema, o programa sai sem eles.

fn main() {
    println!("cargo:rerun-if-changed=windows");
    default_server();
    #[cfg(windows)]
    resources();
}

/// O servidor com que uma instalação nova já vem conectada: só o instalador oficial recebe (dos segredos do GitHub), e
/// vai embaralhado para não aparecer como texto no .exe. Embaralhar não é proteger: a chave vai junto.
fn default_server() {
    let read = |name: &str| {
        println!("cargo:rerun-if-env-changed={name}");
        std::env::var(name).unwrap_or_default().trim().to_owned()
    };
    let (address, password) = (read("SCREENFLOW_SERVIDOR"), read("SCREENFLOW_SENHA"));
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |t| t.as_nanos() as u64);
    let mut state = seed | 1;
    let key: Vec<u8> = (0..32)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 32) as u8
        })
        .collect();
    let scramble = |text: &str| text.bytes().enumerate().map(|(i, b)| b ^ key[i % key.len()]).collect::<Vec<u8>>();
    let code = format!("const KEY: &[u8] = &{:?};\nconst ADDRESS: &[u8] = &{:?};\nconst PASSWORD: &[u8] = &{:?};\n", key, scramble(&address), scramble(&password));
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    std::fs::write(out.join("default_server.rs"), code).expect("default_server.rs");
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
