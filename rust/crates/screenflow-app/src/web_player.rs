//! Um pedaço da janela que mostra uma página: o player oficial de um link do chat (YouTube, TikTok…) ou um vídeo que já
//! está neste PC (`EmbedPlayerView.cs` e `ChatVideoWindow.cs`). Quem desenha é o WebView2 do Windows (`win/web_view.rs`).

use screenflow_room::klipy::escape_data_string;
use screenflow_room::links::{self, EmbedInfo};
use std::path::{Path, PathBuf};

/// O nome do site virtual que serve a página de um link (https; não existe na internet).
pub const HOST_NAME: &str = "screenflow-player.example";

#[derive(Clone, Debug)]
pub enum WebContent {
    Embed(EmbedInfo),
    Video(PathBuf),
}

/// De qual janela o pedaço é.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebParent {
    App,
    /// Uma janela deste programa com este título.
    Titled(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum WebState {
    #[default]
    Opening,
    Ready,
    /// Não abriu, com o motivo para mostrar.
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebEvent {
    /// Abrir um endereço https no navegador.
    Open(String),
    FullScreen(bool),
    Close,
}

/// Uma página aberta. Ao soltar, ela para e some.
pub trait WebView {
    /// Onde ela fica na janela, em pixels (nada: escondida, com o som seguindo).
    fn place(&mut self, rect: Option<[i32; 4]>);
    fn state(&self) -> WebState;
    fn events(&mut self) -> Vec<WebEvent>;
}

/// A página de um conteúdo.
pub fn page(content: &WebContent) -> String {
    match content {
        WebContent::Embed(info) => links::build_host_page(info),
        WebContent::Video(path) => VIDEO_PAGE.replace("{VIDEO}", &file_url(path)),
    }
}

/// O endereço `file://` de um arquivo do Windows (`C:\pasta\a.mp4` ou `\\servidor\pasta\a.mp4`).
pub fn file_url(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    let path = path.strip_prefix("//?/").unwrap_or(&path);
    let (start, rest) = match path.strip_prefix("//") {
        Some(rest) => ("file://", rest),
        None => ("file:///", path.trim_start_matches('/')),
    };
    let parts: Vec<String> = rest.split('/').enumerate().map(|(i, part)| if i == 0 && part.ends_with(':') { part.to_owned() } else { escape_data_string(part) }).collect();
    format!("{start}{}", parts.join("/"))
}

/// O player de um vídeo do chat: tocar e pausar (espaço), a barra, ±5 s pelas setas, velocidade, volume e tela cheia.
const VIDEO_PAGE: &str = r##"<!doctype html><html lang="pt-BR"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; media-src file:; style-src 'unsafe-inline'; script-src 'unsafe-inline'">
<style>
*{box-sizing:border-box}
html,body{margin:0;height:100%;background:#000;color:#fff;overflow:hidden;font:14px "Segoe UI Variable Text","Segoe UI",sans-serif;user-select:none}
body{display:flex;flex-direction:column}
#area{flex:1;min-height:0;position:relative}
video{position:absolute;inset:0;width:100%;height:100%;object-fit:contain}
#status{position:absolute;inset:0;display:flex;align-items:center;justify-content:center;text-align:center;padding:0 16px;pointer-events:none}
#status span{max-width:460px}
#bar{display:flex;align-items:center;gap:12px;padding:10px 16px 12px;background:#0B1224}
button{border:0;border-radius:10px;background:transparent;color:#fff;cursor:pointer;font:inherit}
button:hover{background:rgba(255,255,255,.12)}
.icon{width:38px;height:38px;font:15px "Segoe Fluent Icons","Segoe MDL2 Assets"}
#speed{min-width:52px;height:34px;background:rgba(255,255,255,.08)}
#time{font:12px "Cascadia Mono",Consolas,monospace;white-space:nowrap}
#sound{font:14px "Segoe Fluent Icons","Segoe MDL2 Assets"}
input{accent-color:#8B6CFF;margin:0;cursor:pointer}
#seek{flex:1;min-width:40px}
#volume{width:110px}
</style></head><body>
<div id="area"><video id="v" src="{VIDEO}" autoplay></video><div id="status"><span id="text">Abrindo o vídeo…</span></div></div>
<div id="bar"><button id="play" class="icon" title="Tocar ou pausar (espaço)">&#xE768;</button>
<input id="seek" type="range" min="0" max="1" step="any" value="0">
<span id="time">0:00 / 0:00</span><button id="speed" title="Velocidade">1×</button>
<span id="sound">&#xE767;</span><input id="volume" type="range" min="0" max="1" step="0.01" value="0.8" title="Volume do vídeo">
<button id="full" class="icon" title="Tela cheia (F)">&#xE740;</button></div>
<script>
const $=id=>document.getElementById(id),v=$('v'),speeds=[1,1.25,1.5,2];let speed=0,dragging=false;
v.volume=.8;
const two=n=>String(n).padStart(2,'0');
const clock=s=>{s=Math.floor(isFinite(s)?s:0);const h=Math.floor(s/3600),m=Math.floor(s/60)%60;return h?h+':'+two(m)+':'+two(s%60):m+':'+two(s%60)};
const say=t=>{$('text').textContent=t};
const show=()=>{const d=isFinite(v.duration)?v.duration:0;$('seek').max=Math.max(.1,d);if(!dragging)$('seek').value=v.currentTime;$('time').textContent=clock(v.currentTime)+' / '+clock(d)};
const toggle=()=>{v.paused?v.play().catch(()=>{}):v.pause()};
const move=s=>{v.currentTime=Math.min(Math.max(v.currentTime+s,0),isFinite(v.duration)?v.duration:0);show()};
const full=()=>{document.fullscreenElement?document.exitFullscreen():document.documentElement.requestFullscreen().catch(()=>{})};
const mark=()=>{$('play').textContent=v.paused?'\uE768':'\uE769'};
v.onloadedmetadata=()=>{say(v.videoWidth?'':'Só tem som neste arquivo.');show()};
v.ontimeupdate=show;v.onplay=mark;v.onpause=mark;
v.onended=()=>{v.pause();v.currentTime=0;mark()};
v.onerror=()=>{say('O Windows não tocou este vídeo (formato sem suporte neste PC). Use "Mostrar na pasta" no cartão e abra no seu player.');mark()};
$('area').onclick=e=>{if(e.detail===1)toggle()};
$('area').ondblclick=()=>{toggle();full()};
$('play').onclick=toggle;$('full').onclick=full;
$('seek').oninput=()=>{dragging=true;v.currentTime=+$('seek').value};
$('seek').onchange=()=>{dragging=false;show()};
$('volume').oninput=()=>{v.volume=+$('volume').value};
$('speed').onclick=()=>{speed=(speed+1)%speeds.length;v.playbackRate=speeds[speed];$('speed').textContent=String(speeds[speed]).replace('.',',')+'×'};
document.onkeydown=e=>{switch(e.key){case ' ':toggle();break;case 'ArrowLeft':move(-5);break;case 'ArrowRight':move(5);break;case 'f':case 'F':case 'F11':full();break;case 'Escape':document.fullscreenElement?document.exitFullscreen():window.close();break;default:return}e.preventDefault()};
document.querySelectorAll('button,input').forEach(b=>b.addEventListener('pointerup',()=>b.blur()));
</script></body></html>"##;
