//! Remonta frames de vídeo a partir dos pacotes UDP: recupera perdas com FEC, pede retransmissão (NACK), descarta frames
//! que não completam a tempo e entrega sempre em ordem de frameId. Porta de `Protocol/FrameReassembler.cs`.

use crate::media::{flags, packetizer, MediaHeader, MediaPacketType};
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssembledFrame {
    pub frame_id: u32,
    pub data: Vec<u8>,
    pub keyframe: bool,
    pub timestamp_us: i64,
    /// Um frame anterior se perdeu: o decoder pode precisar de um keyframe.
    pub after_gap: bool,
}

/// Pedido de retransmissão. `missing` vazio pede o frame inteiro.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NackRequest {
    pub frame_id: u32,
    pub missing: Vec<u16>,
}

#[derive(Debug, Default)]
pub struct TickResult {
    pub nacks: Vec<NackRequest>,
    pub ready: Vec<AssembledFrame>,
    pub dropped: i64,
}

const MAX_MISSING_FRAMES_PER_TICK: u32 = 8;
/// Salto de frameId (para a frente ou para trás) a partir do qual o estado é descartado e a remontagem recomeça.
pub const MAX_FRAME_JUMP: i32 = 1024;
/// Teto de bytes de um frame: 8 MiB.
const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;

pub struct FrameReassembler {
    frames: BTreeMap<u32, Assembly>,
    whole_frame_nacks: HashMap<u32, (Duration, i32)>,
    nack_delay: Duration,
    deadline: Duration,
    data_type: MediaPacketType,
    fec_type: MediaPacketType,
    next_frame: u32,
    started: bool,
    gap_pending: bool,
    pub nack_retry_interval: Duration,
    pub max_nacks_per_frame: i32,
    /// O host atende NACK de frame inteiro (1.1.1).
    pub whole_frame_nack: bool,
    pub frames_completed: i64,
    pub frames_expired: i64,
    pub frames_missing: i64,
    pub frames_superseded: i64,
    pub packets_recovered_by_fec: i64,
    pub packets_recovered_by_nack: i64,
    pub nacks_sent: i64,
    pub resyncs: i64,
    pub packets_rejected: i64,
}

impl FrameReassembler {
    /// `data_type`: `Video` (a tela) ou `CameraVideo` (a câmera junto). Pacotes da outra faixa são ignorados.
    pub fn new(nack_delay: Option<Duration>, deadline: Option<Duration>, data_type: MediaPacketType) -> Self {
        let fec_type = data_type.fec_type().expect("só faixas de vídeo são remontadas");
        Self {
            frames: BTreeMap::new(),
            whole_frame_nacks: HashMap::new(),
            nack_delay: nack_delay.unwrap_or(Duration::from_millis(8)),
            deadline: deadline.unwrap_or(Duration::from_millis(120)),
            data_type,
            fec_type,
            next_frame: 0,
            started: false,
            gap_pending: false,
            nack_retry_interval: Duration::from_millis(25),
            max_nacks_per_frame: 3,
            whole_frame_nack: false,
            frames_completed: 0,
            frames_expired: 0,
            frames_missing: 0,
            frames_superseded: 0,
            packets_recovered_by_fec: 0,
            packets_recovered_by_nack: 0,
            nacks_sent: 0,
            resyncs: 0,
            packets_rejected: 0,
        }
    }

    pub fn deadline(&self) -> Duration {
        self.deadline
    }

    /// Entre 40 ms e 1 s.
    pub fn set_deadline(&mut self, value: Duration) {
        self.deadline = value.clamp(Duration::from_millis(40), Duration::from_secs(1));
    }

    pub fn frames_dropped(&self) -> i64 {
        self.frames_expired + self.frames_missing + self.frames_superseded
    }

    /// Adiciona um pacote de vídeo ou FEC da faixa e devolve os frames que ficaram prontos, em ordem.
    pub fn add(&mut self, header: &MediaHeader, payload: &[u8], now: Duration) -> Vec<AssembledFrame> {
        let mut ready = Vec::new();
        self.add_into(header, payload, now, &mut ready);
        ready
    }

    pub fn add_into(&mut self, header: &MediaHeader, payload: &[u8], now: Duration, ready: &mut Vec<AssembledFrame>) {
        if header.kind != self.data_type && header.kind != self.fec_type {
            return;
        }
        if header.count == 0 {
            return;
        }
        if header.count as usize > packetizer::MAXIMUM_RECEIVED_PACKETS_PER_FRAME {
            self.packets_rejected += 1; // o host nunca produz isso
            return;
        }
        if !self.started {
            self.started = true;
            self.next_frame = header.frame_id;
        }
        let distance = header.frame_id.wrapping_sub(self.next_frame) as i32;
        if !(-MAX_FRAME_JUMP..=MAX_FRAME_JUMP).contains(&distance) {
            self.resync(header.frame_id);
        } else if distance < 0 {
            return; // atrasado demais
        }

        if !self.frames.contains_key(&header.frame_id) {
            if self.frames.len() > 512 {
                return; // proteção de memória
            }
            self.frames.insert(header.frame_id, Assembly::new(header, now));
            self.whole_frame_nacks.remove(&header.frame_id);
        }
        let frame = self.frames.get_mut(&header.frame_id).unwrap();
        frame.last_seen = now;
        if header.kind == self.data_type {
            let (added, rejected) = frame.add_data(header.index as usize, payload);
            if rejected {
                self.packets_rejected += 1;
            }
            if added && header.flags & flags::RETRANSMIT != 0 {
                self.packets_recovered_by_nack += 1;
            }
        } else {
            frame.add_parity(header.index as usize, payload, header.flags & flags::SPREAD_FEC != 0);
        }
        self.packets_recovered_by_fec += frame.try_recover() as i64;
        self.drain(ready);
        if let Some(frame) = self.frames.get(&header.frame_id)
            && frame.complete()
            && frame.keyframe
        {
            self.skip_to_keyframe(header.frame_id);
            self.drain(ready);
        }
    }

    fn resync(&mut self, frame_id: u32) {
        self.frames_superseded += self.frames.len() as i64;
        self.frames.clear();
        self.whole_frame_nacks.clear();
        self.next_frame = frame_id;
        self.gap_pending = true;
        self.resyncs += 1;
    }

    /// Chamado periodicamente: gera NACKs para buracos e descarta frames vencidos. Com `input_pending` (ainda há pacotes
    /// esperando para serem lidos) o prazo dobra.
    pub fn tick(&mut self, now: Duration, input_pending: bool) -> TickResult {
        let mut result = TickResult::default();
        let dropped_before = self.frames_dropped();
        let deadline = if input_pending { self.deadline * 2 } else { self.deadline };

        let mut keyframe = None;
        for (&id, frame) in self.frames.iter_mut() {
            if frame.complete() || frame.nacks >= self.max_nacks_per_frame {
                continue;
            }
            if now.saturating_sub(frame.last_seen) < self.nack_delay || now.saturating_sub(frame.first_seen) >= deadline {
                continue;
            }
            if frame.nacks > 0 && now.saturating_sub(frame.last_nack) < self.nack_retry_interval {
                continue;
            }
            frame.mark_all_due();
            self.packets_recovered_by_fec += frame.try_recover() as i64;
            if frame.complete() {
                if frame.keyframe {
                    keyframe = Some(id);
                }
                continue;
            }
            let missing = frame.missing_indices();
            if missing.is_empty() || missing.len() > 512 {
                continue;
            }
            result.nacks.push(NackRequest { frame_id: id, missing });
            frame.nacks += 1;
            frame.last_nack = now;
            self.nacks_sent += 1;
        }
        if let Some(id) = keyframe {
            self.skip_to_keyframe(id);
        }

        while let Some(head) = self.frames.get(&self.next_frame) {
            if head.complete() || now.saturating_sub(head.first_seen) <= deadline {
                break;
            }
            self.frames.remove(&self.next_frame);
            self.next_frame = self.next_frame.wrapping_add(1);
            self.frames_expired += 1;
            self.gap_pending = true;
        }

        if !self.frames.contains_key(&self.next_frame)
            && let Some((&first_id, first)) = self.first_in_order()
        {
            let waited = now.saturating_sub(first.first_seen);
            if self.whole_frame_nack && waited >= self.nack_delay {
                self.nack_missing_frames(first_id, now, &mut result.nacks);
            }
            let limit = if self.whole_frame_nack { deadline } else { deadline / 2 };
            if waited > limit {
                let mut id = self.next_frame;
                while id != first_id {
                    self.whole_frame_nacks.remove(&id);
                    id = id.wrapping_add(1);
                }
                self.frames_missing += first_id.wrapping_sub(self.next_frame) as i64;
                self.next_frame = first_id;
                self.gap_pending = true;
            }
        }
        self.drain(&mut result.ready);
        result.dropped = self.frames_dropped() - dropped_before;
        result
    }

    /// O primeiro frame guardado na ordem do C# (`SortedDictionary<uint>`): o menor id numérico.
    fn first_in_order(&self) -> Option<(&u32, &Assembly)> {
        self.frames.iter().next()
    }

    fn nack_missing_frames(&mut self, first_present: u32, now: Duration, nacks: &mut Vec<NackRequest>) {
        let mut id = self.next_frame;
        let mut asked = 0;
        while id != first_present && asked < MAX_MISSING_FRAMES_PER_TICK {
            let (last, count) = self.whole_frame_nacks.get(&id).copied().unwrap_or((Duration::ZERO, 0));
            if !(count >= self.max_nacks_per_frame || (count > 0 && now.saturating_sub(last) < self.nack_retry_interval)) {
                nacks.push(NackRequest { frame_id: id, missing: Vec::new() });
                self.whole_frame_nacks.insert(id, (now, count + 1));
                self.nacks_sent += 1;
            }
            id = id.wrapping_add(1);
            asked += 1;
        }
    }

    fn skip_to_keyframe(&mut self, keyframe_id: u32) {
        if keyframe_id == self.next_frame || is_older(keyframe_id, self.next_frame) {
            return;
        }
        while self.next_frame != keyframe_id {
            if self.frames.remove(&self.next_frame).is_some() {
                self.frames_superseded += 1;
            } else {
                self.frames_missing += 1;
            }
            self.whole_frame_nacks.remove(&self.next_frame);
            self.next_frame = self.next_frame.wrapping_add(1);
        }
        self.gap_pending = false;
    }

    fn drain(&mut self, ready: &mut Vec<AssembledFrame>) {
        while self.frames.get(&self.next_frame).is_some_and(|f| f.complete()) {
            let frame = self.frames.remove(&self.next_frame).unwrap();
            ready.push(AssembledFrame {
                frame_id: self.next_frame,
                data: frame.build(),
                keyframe: frame.keyframe,
                timestamp_us: frame.timestamp_us,
                after_gap: self.gap_pending && !frame.keyframe,
            });
            self.gap_pending = false;
            self.frames_completed += 1;
            self.next_frame = self.next_frame.wrapping_add(1);
        }
    }
}

fn is_older(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) < 0
}

struct Assembly {
    data: Vec<Option<Vec<u8>>>,
    parity: Vec<Option<Vec<u8>>>,
    group_size: usize,
    spread: bool,
    received: usize,
    bytes: usize,
    due: isize,
    keyframe: bool,
    timestamp_us: i64,
    first_seen: Duration,
    last_seen: Duration,
    last_nack: Duration,
    nacks: i32,
}

impl Assembly {
    fn new(header: &MediaHeader, now: Duration) -> Self {
        let count = header.count as usize;
        let group_size = (header.fec_group_size as usize).max(1);
        Self {
            data: vec![None; count],
            parity: vec![None; packetizer::fec_groups(count, group_size)],
            group_size,
            spread: false,
            received: 0,
            bytes: 0,
            due: -1,
            keyframe: header.flags & flags::KEYFRAME != 0,
            timestamp_us: header.timestamp_us,
            first_seen: now,
            last_seen: now,
            last_nack: Duration::ZERO,
            nacks: 0,
        }
    }

    fn complete(&self) -> bool {
        self.received == self.data.len()
    }

    /// (preencheu um buraco, recusado por passar do teto de bytes)
    fn add_data(&mut self, index: usize, payload: &[u8]) -> (bool, bool) {
        if index >= self.data.len() {
            return (false, false);
        }
        self.due = self.due.max(index as isize - 1);
        if self.data[index].is_some() {
            return (false, false);
        }
        if self.bytes + payload.len() > MAX_FRAME_BYTES {
            return (false, true);
        }
        self.data[index] = Some(payload.to_vec());
        self.bytes += payload.len();
        self.received += 1;
        (true, false)
    }

    fn add_parity(&mut self, group: usize, payload: &[u8], spread: bool) {
        if group >= self.parity.len() || payload.len() < 2 {
            return;
        }
        self.due = self.due.max(((group + 1) * self.group_size).min(self.data.len()) as isize - 1);
        if self.parity[group].is_some() {
            return;
        }
        self.parity[group] = Some(payload.to_vec());
        self.spread = spread;
    }

    fn mark_all_due(&mut self) {
        self.due = self.data.len() as isize - 1;
    }

    fn try_recover(&mut self) -> usize {
        if self.complete() {
            return 0;
        }
        let mut recovered = 0;
        for g in 0..self.parity.len() {
            let Some(parity) = &self.parity[g] else { continue };
            let (start, step, end) = packetizer::group_range(g, self.data.len(), self.group_size, self.spread);
            let mut missing = None;
            let mut missing_count = 0;
            for i in (start..end).step_by(step) {
                if self.data[i].is_none() {
                    missing = Some(i);
                    missing_count += 1;
                    if missing_count > 1 {
                        break;
                    }
                }
            }
            let Some(missing) = missing else { continue };
            if missing_count != 1 || missing as isize > self.due {
                continue;
            }
            let mut buffer = parity[2..].to_vec();
            let mut length = u16::from_be_bytes([parity[0], parity[1]]);
            for i in (start..end).step_by(step) {
                if i == missing {
                    continue;
                }
                let part = self.data[i].as_ref().unwrap();
                packetizer::xor(&mut buffer, part);
                length ^= part.len() as u16;
            }
            if length as usize > buffer.len() {
                continue;
            }
            buffer.truncate(length as usize);
            self.bytes += buffer.len();
            self.data[missing] = Some(buffer);
            self.received += 1;
            recovered += 1;
        }
        recovered
    }

    fn missing_indices(&self) -> Vec<u16> {
        self.data.iter().enumerate().filter(|(_, d)| d.is_none()).map(|(i, _)| i as u16).collect()
    }

    fn build(&self) -> Vec<u8> {
        self.data.iter().flatten().flat_map(|d| d.iter().copied()).collect()
    }
}
