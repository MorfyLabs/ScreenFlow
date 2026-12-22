//! Arquivos da sala (foto do perfil e imagens do chat): o id é o começo do SHA-256 do conteúdo (16 bytes, em hexa).
//! Porta de `RoomBlob` (`Room/RoomProtocol.cs`).

use crate::text;

pub const ID_BYTES: usize = 16;
pub const CHUNK_BYTES: usize = 1200;
pub const MAX_AVATAR_BYTES: i32 = 96 * 1024;
pub const MAX_IMAGE_BYTES: i32 = 2 * 1024 * 1024;
pub const MAX_IMAGE_SIDE: i32 = 8192;
pub const MAX_MISSING_PER_REQUEST: usize = 600;

pub fn id_of(data: &[u8]) -> String {
    id_text(&screenflow_security::hash::sha256(data)[..ID_BYTES])
}

pub fn id_text(hash: &[u8]) -> String {
    text::hex(hash)
}

/// 32 caracteres hexadecimais em minúsculas (é também o nome do arquivo no disco).
pub fn is_valid_id(id: Option<&str>) -> bool {
    text::is_hex(id, ID_BYTES)
}

pub fn parse_id(id: Option<&str>) -> Option<[u8; ID_BYTES]> {
    if !is_valid_id(id) {
        return None;
    }
    text::unhex(id?)?.try_into().ok()
}

pub fn chunk_count(size: i32) -> i32 {
    if size <= 0 { 0 } else { (size + CHUNK_BYTES as i32 - 1) / CHUNK_BYTES as i32 }
}

pub fn chunk_length(size: i32, index: i32) -> i32 {
    (size - index * CHUNK_BYTES as i32).clamp(0, CHUNK_BYTES as i32)
}

/// Um arquivo da sala: o id e o tamanho em bytes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RoomBlobRef {
    pub id: String,
    pub size: i32,
}
