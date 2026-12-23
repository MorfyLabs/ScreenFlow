//! Uma ponta do canal do controle remoto por linhas de texto, para o teste do app de celular conferir que os dois lados
//! falam a mesma língua: `remote_link_stdio host <id>` ou `remote_link_stdio viewer <id>`.

use screenflow_security::remote_link::{Frame, Offer, Pending};
use screenflow_security::signer::{self, SpaceSigner};
use std::io::{BufRead, Write};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (role, stream) = (args[1].as_str(), args[2].as_str());
    let me = SpaceSigner::create();
    let mut lines = std::io::stdin().lock().lines().map(|l| l.expect("linha"));
    let mut read = move || lines.next().expect("acabou a entrada");
    let say = |text: &str| {
        println!("{text}");
        std::io::stdout().flush().expect("saída");
    };
    let frame = |text: String| Frame::decode(&text).expect("quadro");
    let mut channel = if role == "host" {
        let Frame::Open(open) = frame(read()) else { panic!("esperava open") };
        let (pending, accept) = Pending::accept(&open, stream, &me).expect("aceitar");
        say(&me.public_key_text());
        say(&Frame::Accept(accept).encode());
        let Frame::Confirm(confirm) = frame(read()) else { panic!("esperava confirm") };
        pending.confirm(&confirm).expect("confirmar").0
    } else {
        let (offer, open) = Offer::new(stream, &me);
        say(&Frame::Open(open).encode());
        let host = signer::decode_public_key(Some(&read())).expect("chave");
        let Frame::Accept(accept) = frame(read()) else { panic!("esperava accept") };
        let (channel, confirm) = offer.finish(&accept, &host, &me).expect("fechar");
        say(&Frame::Confirm(confirm).encode());
        channel
    };
    // Três voltas: o que chegar volta com "eco:" na frente.
    for _ in 0..3 {
        let Frame::Sealed { sequence, data } = frame(read()) else { panic!("esperava sealed") };
        let plain = channel.open(sequence, &data).expect("abrir");
        let reply = [b"eco:".as_slice(), &plain].concat();
        say(&channel.seal(&reply).expect("selar").encode());
    }
}
