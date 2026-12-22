//! Cabeçalho dos datagramas de mídia, áudio redundante e divisão de frames com paridade XOR (FEC).
//! Porta de `ScreenFlow.Core/Protocol/MediaPacket.cs`: os bytes precisam ser idênticos aos da versão em C#.

/// Tipos de datagrama (o byte 3 do cabeçalho).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum MediaPacketType {
    Video = 1,
    Audio = 2,
    VideoFec = 3,
    Probe = 4,
    AudioPair = 5,
    CameraVideo = 6,
    CameraFec = 7,
}

impl MediaPacketType {
    pub fn from_u8(value: u8) -> Option<Self> {
        Some(match value {
            1 => Self::Video,
            2 => Self::Audio,
            3 => Self::VideoFec,
            4 => Self::Probe,
            5 => Self::AudioPair,
            6 => Self::CameraVideo,
            7 => Self::CameraFec,
            _ => return None,
        })
    }

    /// Tipo da paridade (FEC) de um tipo de dados de vídeo; `None` para tipos sem FEC.
    pub fn fec_type(self) -> Option<Self> {
        match self {
            Self::Video => Some(Self::VideoFec),
            Self::CameraVideo => Some(Self::CameraFec),
            _ => None,
        }
    }
}

/// Faixas de vídeo de uma transmissão: a principal e a câmera que vai junto com a tela.
pub mod video_track {
    use super::MediaPacketType;
    pub const MAIN: i32 = 0;
    pub const CAMERA: i32 = 1;

    pub fn data_type(track: i32) -> MediaPacketType {
        if track == CAMERA { MediaPacketType::CameraVideo } else { MediaPacketType::Video }
    }
}

/// Flags do cabeçalho (byte 21).
pub mod flags {
    pub const NONE: u8 = 0;
    pub const KEYFRAME: u8 = 1;
    pub const RETRANSMIT: u8 = 2;
    pub const SPREAD_FEC: u8 = 4;
}

/// Cabeçalho de 32 bytes de cada datagrama UDP (porta 47800), em big-endian. Vai em claro, autenticado como AAD do AES-GCM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediaHeader {
    pub kind: MediaPacketType,
    pub packet_number: u64,
    pub frame_id: u32,
    pub index: u16,
    pub count: u16,
    pub fec_group_size: u8,
    pub flags: u8,
    pub timestamp_us: i64,
    pub payload_length: u16,
}

impl MediaHeader {
    pub const SIZE: usize = 32;
    pub const MAGIC: u16 = 0x5346; // "SF"
    pub const VERSION: u8 = 1;

    pub fn write(&self, destination: &mut [u8]) {
        let d = &mut destination[..Self::SIZE];
        d[0..2].copy_from_slice(&Self::MAGIC.to_be_bytes());
        d[2] = Self::VERSION;
        d[3] = self.kind as u8;
        d[4..12].copy_from_slice(&self.packet_number.to_be_bytes());
        d[12..16].copy_from_slice(&self.frame_id.to_be_bytes());
        d[16..18].copy_from_slice(&self.index.to_be_bytes());
        d[18..20].copy_from_slice(&self.count.to_be_bytes());
        d[20] = self.fec_group_size;
        d[21] = self.flags;
        d[22..30].copy_from_slice(&self.timestamp_us.to_be_bytes());
        d[30..32].copy_from_slice(&self.payload_length.to_be_bytes());
    }

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut bytes = [0u8; Self::SIZE];
        self.write(&mut bytes);
        bytes
    }

    pub fn read(source: &[u8]) -> Option<Self> {
        if source.len() < Self::SIZE || u16::from_be_bytes([source[0], source[1]]) != Self::MAGIC || source[2] != Self::VERSION {
            return None;
        }
        let be64 = |at: usize| u64::from_be_bytes(source[at..at + 8].try_into().unwrap());
        let be16 = |at: usize| u16::from_be_bytes([source[at], source[at + 1]]);
        Some(Self {
            kind: MediaPacketType::from_u8(source[3])?,
            packet_number: be64(4),
            frame_id: u32::from_be_bytes(source[12..16].try_into().unwrap()),
            index: be16(16),
            count: be16(18),
            fec_group_size: source[20],
            flags: source[21],
            timestamp_us: be64(22) as i64,
            payload_length: be16(30),
        })
    }
}

/// Áudio com redundância: `[tamanho do atual (2)][quadro atual][quadro anterior]`.
pub mod audio_pair {
    pub fn pack(current: &[u8], previous: &[u8]) -> Vec<u8> {
        assert!(current.len() <= u16::MAX as usize, "quadro de áudio grande demais");
        let mut payload = Vec::with_capacity(2 + current.len() + previous.len());
        payload.extend_from_slice(&(current.len() as u16).to_be_bytes());
        payload.extend_from_slice(current);
        payload.extend_from_slice(previous);
        payload
    }

    pub fn unpack(payload: &[u8]) -> Option<(&[u8], &[u8])> {
        if payload.len() < 2 {
            return None;
        }
        let length = u16::from_be_bytes([payload[0], payload[1]]) as usize;
        if length == 0 || 2 + length > payload.len() {
            return None;
        }
        Some((&payload[2..2 + length], &payload[2 + length..]))
    }
}

/// Um pedaço de frame pronto para ser cifrado e enviado.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaChunk {
    pub header: MediaHeader,
    pub payload: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PacketizeError {
    PayloadSize,
    FecGroupSize,
    FrameTooLarge,
}

/// Divide frames em pacotes e põe uma paridade XOR depois de cada grupo de N pacotes.
pub mod packetizer {
    use super::*;

    pub const DEFAULT_PAYLOAD_SIZE: usize = 1150;
    pub const MAXIMUM_PACKETS_PER_FRAME: usize = u16::MAX as usize;
    pub const MAXIMUM_RECEIVED_PACKETS_PER_FRAME: usize = 8192;

    #[allow(clippy::too_many_arguments)]
    pub fn packetize(
        kind: MediaPacketType, frame_id: u32, frame: &[u8], timestamp_us: i64, keyframe: bool,
        payload_size: usize, fec_group_size: usize, spread_fec: bool,
    ) -> Result<Vec<MediaChunk>, PacketizeError> {
        let data = split(kind, frame_id, frame, timestamp_us, keyframe, payload_size, fec_group_size)?;
        Ok(with_fec(&data, fec_group_size, spread_fec))
    }

    pub fn split(
        kind: MediaPacketType, frame_id: u32, frame: &[u8], timestamp_us: i64, keyframe: bool,
        payload_size: usize, fec_group_size: usize,
    ) -> Result<Vec<MediaChunk>, PacketizeError> {
        if !(64..=8000).contains(&payload_size) {
            return Err(PacketizeError::PayloadSize);
        }
        if fec_group_size > 64 {
            return Err(PacketizeError::FecGroupSize);
        }
        let count = frame.len().div_ceil(payload_size).max(1);
        if count > MAXIMUM_PACKETS_PER_FRAME {
            return Err(PacketizeError::FrameTooLarge);
        }
        let flags = if keyframe { flags::KEYFRAME } else { flags::NONE };
        Ok((0..count)
            .map(|i| {
                let offset = i * payload_size;
                let end = (offset + payload_size).min(frame.len());
                let payload = frame[offset.min(frame.len())..end].to_vec();
                MediaChunk {
                    header: MediaHeader {
                        kind, packet_number: 0, frame_id, index: i as u16, count: count as u16,
                        fec_group_size: fec_group_size as u8, flags, timestamp_us, payload_length: payload.len() as u16,
                    },
                    payload,
                }
            })
            .collect())
    }

    pub fn with_fec(data: &[MediaChunk], fec_group_size: usize, spread: bool) -> Vec<MediaChunk> {
        let Some(first) = data.first() else { return Vec::new() };
        let Some(fec_type) = first.header.kind.fec_type() else { return data.to_vec() };
        if fec_group_size <= 1 {
            return data.to_vec();
        }
        let count = data.len();
        let groups = fec_groups(count, fec_group_size);
        let header = first.header;
        let mut result = Vec::with_capacity(count + groups);
        for g in 0..groups {
            let start = g * fec_group_size;
            let end = count.min(start + fec_group_size);
            result.extend_from_slice(&data[start..end]);
            let (first, step, last) = group_range(g, count, fec_group_size, spread);
            if first + step >= last {
                continue; // grupo de 1 pacote: retransmissão é mais barata
            }
            let parity = build_parity(data, first, step, last);
            result.push(MediaChunk {
                header: MediaHeader {
                    kind: fec_type, packet_number: 0, frame_id: header.frame_id, index: g as u16, count: count as u16,
                    fec_group_size: fec_group_size as u8,
                    flags: (header.flags & flags::KEYFRAME) | if spread { flags::SPREAD_FEC } else { flags::NONE },
                    timestamp_us: header.timestamp_us, payload_length: parity.len() as u16,
                },
                payload: parity,
            });
        }
        result
    }

    pub fn fec_groups(count: usize, fec_group_size: usize) -> usize {
        count.div_ceil(fec_group_size.max(1))
    }

    /// Membros do grupo como progressão (início, passo, fim exclusivo).
    pub fn group_range(group: usize, count: usize, fec_group_size: usize, spread: bool) -> (usize, usize, usize) {
        if spread {
            (group, fec_groups(count, fec_group_size).max(1), count)
        } else {
            (group * fec_group_size, 1, count.min((group + 1) * fec_group_size))
        }
    }

    pub fn group_members(group: usize, count: usize, fec_group_size: usize, spread: bool) -> Vec<usize> {
        let (start, step, end) = group_range(group, count, fec_group_size, spread);
        (start..end).step_by(step).collect()
    }

    /// Paridade = `[XOR dos tamanhos (2)]` + XOR dos payloads com padding até o maior.
    pub fn build_parity(chunks: &[MediaChunk], start: usize, step: usize, end: usize) -> Vec<u8> {
        let max = (start..end).step_by(step).map(|i| chunks[i].payload.len()).max().unwrap_or(0);
        let mut parity = vec![0u8; 2 + max];
        let mut lengths = 0u16;
        for i in (start..end).step_by(step) {
            let payload = &chunks[i].payload;
            lengths ^= payload.len() as u16;
            xor(&mut parity[2..], payload);
        }
        parity[0..2].copy_from_slice(&lengths.to_be_bytes());
        parity
    }

    pub fn xor(destination: &mut [u8], source: &[u8]) {
        for (d, s) in destination.iter_mut().zip(source) {
            *d ^= s;
        }
    }
}
