//! Os pacotes recentes de uma faixa de vídeo de uma transmissão, guardados no servidor (1.4.1). Com eles o servidor
//! atende o NACK de quem assiste na hora, sem pedir de novo a quem transmite, e não repassa duas vezes um pacote que
//! chegou repetido. Guarda também a paridade (FEC), então um pacote que nunca chegou ao servidor mas que a paridade
//! recupera também é atendido. Porta de `Server/RelayTrackCache.cs`.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use screenflow_protocol::media::{flags, packetizer, MediaHeader, MediaPacketType};

/// Frames muito grandes são ignorados (protege a memória do servidor).
pub const MAX_PACKETS_PER_FRAME: u16 = 8192;

/// Um pacote de vídeo guardado pelo servidor: o cabeçalho (sem número de pacote) e o conteúdo já aberto.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayPacket {
    pub header: MediaHeader,
    pub payload: Vec<u8>,
}

/// O que o servidor tem de um frame pedido num NACK: os pacotes que achou (inclusive os que a paridade recuperou), os
/// que faltam e se ele não viu nada do frame (aí o pedido vai inteiro para quem transmite).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RelayLookup {
    pub found: Vec<RelayPacket>,
    pub missing: Vec<u16>,
    pub unknown: bool,
}

pub struct RelayTrackCache {
    capacity: usize,
    data_type: MediaPacketType,
    fec_type: MediaPacketType,
    inner: Mutex<(HashMap<u32, Frame>, VecDeque<u32>)>,
}

impl RelayTrackCache {
    /// `capacity_frames` ≥ 1, e só faixas de vídeo (com paridade).
    pub fn new(capacity_frames: usize, data_type: MediaPacketType) -> Self {
        assert!(capacity_frames >= 1, "capacity_frames");
        let fec_type = data_type.fec_type().expect("Só faixas de vídeo são guardadas.");
        Self { capacity: capacity_frames, data_type, fec_type, inner: Mutex::new((HashMap::new(), VecDeque::new())) }
    }

    pub fn frames(&self) -> usize {
        self.inner.lock().unwrap().0.len()
    }

    /// Guarda um pacote de dados ou de paridade desta faixa. Retorna `false` se ele já estava guardado (um repetido, que
    /// não precisa ser repassado de novo) ou se não é desta faixa.
    pub fn store(&self, header: &MediaHeader, payload: &[u8]) -> bool {
        if header.kind != self.data_type && header.kind != self.fec_type {
            return false;
        }
        if header.count == 0 || header.count > MAX_PACKETS_PER_FRAME {
            return false;
        }
        let mut guard = self.inner.lock().unwrap();
        let (frames, order) = &mut *guard;
        if let Entry::Vacant(slot) = frames.entry(header.frame_id) {
            slot.insert(Frame::new(header, self.data_type));
            order.push_back(header.frame_id);
            while order.len() > self.capacity {
                if let Some(old) = order.pop_front() {
                    frames.remove(&old);
                }
            }
        }
        // Com capacidade 1 o frame novo pode ter saído na hora (outro com o mesmo número já estava na fila).
        let Some(frame) = frames.get_mut(&header.frame_id) else { return false };
        if frame.count != header.count as usize {
            return false; // outro frame com o mesmo número (quem transmite recomeçou)
        }
        if header.kind == self.data_type {
            frame.add_data(header.index as usize, payload)
        } else {
            frame.add_parity(header.index as usize, payload, header.flags & flags::SPREAD_FEC != 0)
        }
    }

    /// Tem o pacote de dados `index` do frame (sem tentar recuperar).
    pub fn has(&self, frame_id: u32, index: i32) -> bool {
        let guard = self.inner.lock().unwrap();
        guard.0.get(&frame_id).is_some_and(|f| index >= 0 && f.data.get(index as usize).is_some_and(Option::is_some))
    }

    /// Os pacotes de dados pedidos. Sem índices, o frame inteiro. O que falta e a paridade recupera é recuperado (e
    /// fica guardado). Se o servidor não viu nada do frame, `unknown` vem `true`.
    pub fn find(&self, frame_id: u32, indices: &[u16]) -> RelayLookup {
        let mut guard = self.inner.lock().unwrap();
        let Some(frame) = guard.0.get_mut(&frame_id) else {
            return RelayLookup { found: Vec::new(), missing: indices.to_vec(), unknown: true };
        };
        let wanted: Vec<u16> = if indices.is_empty() {
            (0..frame.count as u16).collect()
        } else {
            let mut distinct = Vec::new();
            for index in indices {
                if !distinct.contains(index) {
                    distinct.push(*index);
                }
            }
            distinct
        };
        let mut lookup = RelayLookup::default();
        for index in wanted {
            if index as usize >= frame.count {
                continue;
            }
            let data = match frame.data[index as usize].clone() {
                Some(data) => Some(data),
                None => frame.recover(index as usize),
            };
            match data {
                Some(data) => lookup.found.push(RelayPacket { header: frame.header_for(index, data.len()), payload: data }),
                None => lookup.missing.push(index),
            }
        }
        lookup
    }
}

struct Frame {
    count: usize,
    data: Vec<Option<Vec<u8>>>,
    parity: Vec<Option<Vec<u8>>>,
    group_size: usize,
    template: MediaHeader,
    spread: bool,
}

impl Frame {
    fn new(header: &MediaHeader, data_type: MediaPacketType) -> Self {
        let count = header.count as usize;
        let group_size = (header.fec_group_size as usize).max(1);
        let groups = if header.fec_group_size > 1 { packetizer::fec_groups(count, group_size) } else { 0 };
        Self {
            count,
            data: vec![None; count],
            parity: vec![None; groups],
            group_size,
            template: MediaHeader {
                kind: data_type,
                packet_number: 0,
                frame_id: header.frame_id,
                index: 0,
                count: header.count,
                fec_group_size: header.fec_group_size,
                flags: header.flags & flags::KEYFRAME,
                timestamp_us: header.timestamp_us,
                payload_length: 0,
            },
            spread: false,
        }
    }

    fn add_data(&mut self, index: usize, payload: &[u8]) -> bool {
        match self.data.get_mut(index) {
            Some(slot @ None) => {
                *slot = Some(payload.to_vec());
                true
            }
            _ => false,
        }
    }

    fn add_parity(&mut self, group: usize, payload: &[u8], spread: bool) -> bool {
        if payload.len() < 2 {
            return false;
        }
        match self.parity.get_mut(group) {
            Some(slot @ None) => {
                *slot = Some(payload.to_vec());
                self.spread = spread;
                true
            }
            _ => false,
        }
    }

    /// Recupera um pacote de dados pela paridade do grupo dele, se só ele falta no grupo.
    fn recover(&mut self, index: usize) -> Option<Vec<u8>> {
        let groups = self.parity.len();
        if groups == 0 {
            return None;
        }
        let group = if self.spread { index % groups } else { index / self.group_size };
        let parity = self.parity.get(group)?.as_ref()?;
        let members = packetizer::group_members(group, self.count, self.group_size, self.spread);
        if !members.contains(&index) {
            return None;
        }
        let mut buffer = parity[2..].to_vec();
        let mut length = u16::from_be_bytes([parity[0], parity[1]]);
        for member in members {
            if member == index {
                continue;
            }
            let other = self.data[member].as_ref()?; // falta mais de um no grupo
            packetizer::xor(&mut buffer, other);
            length ^= other.len() as u16;
        }
        if length as usize > buffer.len() {
            return None;
        }
        buffer.truncate(length as usize);
        self.data[index] = Some(buffer.clone());
        Some(buffer)
    }

    fn header_for(&self, index: u16, length: usize) -> MediaHeader {
        MediaHeader { index, payload_length: length as u16, ..self.template }
    }
}
