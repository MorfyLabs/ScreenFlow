//! Uma mensagem do chat como a versão em C# a guarda no histórico de cada servidor ("servers/<id>.history": o JSON do
//! `System.Text.Json` do `RoomChatMessage`, cifrado linha a linha). O Rust lê o que ela gravou e grava igual.

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value, json};

use crate::archive::read_reply;
use crate::attachments::{ChatFile, ChatSticker, ChatVoice};
use crate::net_time::NetTime;
use crate::packet::{ChatImage, RoomChatMessage};
use crate::stj::{self, Bad, Read};

impl Serialize for RoomChatMessage {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut value = json!({
            "AuthorId": self.author_id.hyphenated().to_string(),
            "AuthorName": self.author_name,
            "MessageId": self.message_id,
            "Time": NetTime::from_unix_ms(self.time_ms).to_json(),
            "Text": self.text,
            "History": self.history,
            "Image": self.image.as_ref().map(|i| json!({ "Id": i.id, "Size": i.size, "Width": i.width, "Height": i.height })),
            "Channel": self.channel,
            "File": self.file.as_ref().map(file),
            "Voice": self.voice.as_ref().map(voice),
            "Sticker": self.sticker.as_ref().map(sticker),
            "Reply": self.reply.as_ref().map(|r| json!({
                "AuthorId": r.author_id.hyphenated().to_string(),
                "MessageId": r.message_id,
                "AuthorName": r.author_name,
                "Snippet": r.snippet,
            })),
        });
        // Só quando é: o resto continua byte a byte como sempre.
        if self.forwarded {
            value["Forwarded"] = true.into();
        }
        if self.edited {
            value["Edited"] = true.into();
        }
        value.serialize(serializer)
    }
}

fn bytes(data: Option<&Vec<u8>>) -> Value {
    data.map_or(Value::Null, |data| screenflow_security::b64::encode(data).into())
}

fn file(f: &ChatFile) -> Value {
    json!({
        "Share": f.share, "Name": f.name, "Size": f.size, "Hash": f.hash, "Key": f.key, "Port": f.port, "Kind": f.kind,
        "Duration": f.duration, "Addresses": f.addresses,
    })
}

fn voice(v: &ChatVoice) -> Value {
    json!({ "Id": v.id, "Size": v.size, "DurationMs": v.duration_ms, "Waveform": bytes(Some(&v.waveform)), "Key": bytes(v.key.as_ref()) })
}

fn sticker(s: &ChatSticker) -> Value {
    json!({
        "Id": s.id, "Size": s.size, "Width": s.width, "Height": s.height, "Animated": s.animated, "AudioMs": s.audio_ms,
        "Name": s.name, "Key": bytes(s.key.as_ref()),
    })
}

impl<'de> Deserialize<'de> for RoomChatMessage {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        read(&Map::deserialize(deserializer)?).map_err(|_| D::Error::custom("mensagem guardada inválida"))
    }
}

fn read(object: &Map<String, Value>) -> Read<RoomChatMessage> {
    let author = stj::guid_field(object, "AuthorId")?;
    let name = stj::string_field(object, "AuthorName")?.ok_or(Bad)?;
    let time = stj::string_field(object, "Time")?.as_deref().and_then(NetTime::parse_json).ok_or(Bad)?;
    let text = stj::string_field(object, "Text")?.ok_or(Bad)?;
    let mut message = RoomChatMessage::new(author, name, stj::u64_field(object, "MessageId")?, time.to_unix_ms(), text);
    message.history = stj::bool_field(object, "History")?;
    message.channel = stj::string_field(object, "Channel")?;
    if let Some(image) = stj::object_field(object, "Image")? {
        message.image = stj::string_field(image, "Id")?.map(|id| -> Read<ChatImage> {
            Ok(ChatImage { id, size: stj::int_field(image, "Size")?, width: stj::int_field(image, "Width")?, height: stj::int_field(image, "Height")? })
        }).transpose()?;
    }
    if let Some(file) = stj::object_field(object, "File")? {
        message.file = stj::read_file(file)?.filter(ChatFile::is_valid);
    }
    if let Some(voice) = stj::object_field(object, "Voice")? {
        message.voice = stj::read_voice(voice)?.filter(ChatVoice::is_valid);
    }
    if let Some(sticker) = stj::object_field(object, "Sticker")? {
        message.sticker = stj::read_sticker(sticker)?.filter(ChatSticker::is_valid);
    }
    if let Some(reply) = stj::object_field(object, "Reply")? {
        message.reply = read_reply(reply)?.filter(|r| r.is_valid());
    }
    message.forwarded = object.get("Forwarded").and_then(Value::as_bool).unwrap_or(false);
    message.edited = object.get("Edited").and_then(Value::as_bool).unwrap_or(false);
    Ok(message)
}
