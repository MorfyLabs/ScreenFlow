//! A cifra do áudio de uma chamada (porta de `CallMediaCipher`, 1.8.0). Cada quadro de voz (o atual e o anterior, que vai
//! de reforço) é lacrado com AES-256-GCM, com uma chave por remetente derivada (HKDF) do segredo da chamada, que só quem
//! foi convidado tem. O número do quadro e o remetente entram na conferência da cifra; o nonce vem de uma época aleatória
//! (muda a cada entrada na voz) e do número do quadro. Quadros que não abrem, repetidos ou de uma época antiga são
//! descartados. O nível de voz continua em claro no pacote. Pode ser usada de várias threads.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use aes_gcm::aead::AeadInPlace;
use aes_gcm::{Aes256Gcm, Key, KeyInit, Nonce, Tag};
use hkdf::Hkdf;
use rand_core::{OsRng, RngCore};
use sha2::Sha256;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::call::SECRET_BYTES;
use crate::packet::MAX_VOICE_FRAME_BYTES;

pub const EPOCH_BYTES: usize = 4;
pub const TAG_BYTES: usize = 16;
/// O que a cifra acrescenta a cada quadro.
pub const OVERHEAD: usize = EPOCH_BYTES + 2 + TAG_BYTES;
const WINDOW: u32 = 64;
const OLD_EPOCHS: usize = 8;
const SALT: &[u8] = b"ScreenFlow chamada midia v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SealError {
    EmptyFrame,
    /// O quadro cifrado não cabe no pacote.
    TooBig,
}

type EpochSource = Box<dyn FnMut() -> u32 + Send>;

fn os_epoch() -> u32 {
    OsRng.next_u32()
}

struct State {
    epoch: u32,
    // A sequência vem da voz e volta a 0 quando ela é religada. Com a mesma chave, repetir (época, sequência) repetiria
    // o nonce do AES-GCM: a cifra guarda a última sequência lacrada e troca de época quando a sequência não anda.
    last_sealed: u32,
    sealed_any: bool,
    keys: HashMap<Uuid, Zeroizing<[u8; 32]>>,
    tracks: HashMap<Uuid, Track>,
    epochs: EpochSource,
}

pub struct CallMediaCipher {
    secret: Zeroizing<Vec<u8>>,
    call_id: Uuid,
    self_id: Uuid,
    state: Mutex<State>,
}

impl CallMediaCipher {
    /// `None` se o segredo não tem 32 bytes.
    pub fn new(secret: &[u8], call_id: Uuid, self_id: Uuid) -> Option<Self> {
        Self::with_epochs(secret, call_id, self_id, os_epoch)
    }

    /// Como [`Self::new`], com as épocas vindas de `epochs` (os testes repetem as da versão em C#).
    pub fn with_epochs(
        secret: &[u8],
        call_id: Uuid,
        self_id: Uuid,
        epochs: impl FnMut() -> u32 + Send + 'static,
    ) -> Option<Self> {
        if secret.len() != SECRET_BYTES {
            return None;
        }
        let mut epochs: EpochSource = Box::new(epochs);
        let epoch = epochs();
        let state =
            State { epoch, last_sealed: 0, sealed_any: false, keys: HashMap::new(), tracks: HashMap::new(), epochs };
        Some(Self { secret: Zeroizing::new(secret.to_vec()), call_id, self_id, state: Mutex::new(state) })
    }

    /// Lacra um quadro. Se com o reforço passar do tamanho máximo de um quadro, vai só o atual.
    pub fn seal(&self, sequence: u32, current: &[u8], previous: &[u8]) -> Result<Vec<u8>, SealError> {
        if current.is_empty() {
            return Err(SealError::EmptyFrame);
        }
        let previous = if OVERHEAD + current.len() + previous.len() > MAX_VOICE_FRAME_BYTES { &[][..] } else { previous };
        if OVERHEAD + current.len() > MAX_VOICE_FRAME_BYTES {
            return Err(SealError::TooBig);
        }
        let mut body = Vec::with_capacity(2 + current.len() + previous.len());
        body.extend_from_slice(&(current.len() as u16).to_be_bytes());
        body.extend_from_slice(current);
        body.extend_from_slice(previous);
        let (epoch, key) = {
            let mut state = self.state.lock().unwrap();
            if state.sealed_any && sequence <= state.last_sealed {
                let mut fresh = (state.epochs)();
                while fresh == state.epoch {
                    fresh = (state.epochs)();
                }
                state.epoch = fresh;
            }
            state.sealed_any = true;
            state.last_sealed = sequence;
            (state.epoch, self.key_of(&mut state, self.self_id))
        };
        let tag = aes(&key)
            .encrypt_in_place_detached(&Nonce::from(nonce(epoch, sequence)), &self.associated(self.self_id, sequence), &mut body)
            .expect("AES-GCM cifra");
        let mut out = Vec::with_capacity(EPOCH_BYTES + body.len() + TAG_BYTES);
        out.extend_from_slice(&epoch.to_be_bytes());
        out.extend_from_slice(&body);
        out.extend_from_slice(&tag);
        Ok(out)
    }

    /// Abre o quadro de `sender`: `(atual, anterior)`. `None` se não abre (outra chave ou foi mexido), se é repetido ou
    /// de época antiga.
    pub fn open(&self, sender: Uuid, sequence: u32, sealed: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
        if sender.is_nil() || sender == self.self_id || sealed.len() < OVERHEAD + 1 {
            return None;
        }
        let epoch = u32::from_be_bytes(sealed[..EPOCH_BYTES].try_into().unwrap());
        let mut body = sealed[EPOCH_BYTES..sealed.len() - TAG_BYTES].to_vec();
        let tag: [u8; TAG_BYTES] = sealed[sealed.len() - TAG_BYTES..].try_into().unwrap();
        let key = {
            let mut state = self.state.lock().unwrap();
            self.key_of(&mut state, sender)
        };
        aes(&key)
            .decrypt_in_place_detached(&Nonce::from(nonce(epoch, sequence)), &self.associated(sender, sequence), &mut body, &Tag::from(tag))
            .ok()?;
        let length = u16::from_be_bytes([body[0], body[1]]) as usize;
        if length == 0 || 2 + length > body.len() {
            return None;
        }
        // Só depois de abrir (autêntico) é que o quadro conta para a janela de repetição.
        {
            let mut state = self.state.lock().unwrap();
            let track = state.tracks.entry(sender).or_insert_with(|| Track::new(epoch));
            if !track.accept(epoch, sequence) {
                return None;
            }
        }
        Some((body[2..2 + length].to_vec(), body[2 + length..].to_vec()))
    }

    fn key_of(&self, state: &mut State, sender: Uuid) -> Zeroizing<[u8; 32]> {
        if let Some(key) = state.keys.get(&sender) {
            return key.clone();
        }
        let mut info = [0u8; 32];
        info[..16].copy_from_slice(self.call_id.as_bytes());
        info[16..].copy_from_slice(sender.as_bytes());
        let mut key = Zeroizing::new([0u8; 32]);
        Hkdf::<Sha256>::new(Some(SALT), &self.secret).expand(&info, &mut key[..]).expect("tamanho válido do HKDF");
        state.keys.insert(sender, key.clone());
        key
    }

    fn associated(&self, sender: Uuid, sequence: u32) -> [u8; 36] {
        let mut data = [0u8; 36];
        data[..16].copy_from_slice(self.call_id.as_bytes());
        data[16..32].copy_from_slice(sender.as_bytes());
        data[32..].copy_from_slice(&sequence.to_be_bytes());
        data
    }
}

fn aes(key: &[u8; 32]) -> Aes256Gcm {
    Aes256Gcm::new(&Key::<Aes256Gcm>::from(*key))
}

fn nonce(epoch: u32, sequence: u32) -> [u8; 12] {
    let mut nonce = [0u8; 12];
    nonce[..4].copy_from_slice(&epoch.to_be_bytes());
    nonce[4..8].copy_from_slice(&sequence.to_be_bytes());
    nonce
}

/// A janela de repetição de um remetente.
struct Track {
    old: VecDeque<u32>,
    mask: u64,
    highest: u32,
    started: bool,
    epoch: u32,
}

impl Track {
    fn new(epoch: u32) -> Self {
        Self { old: VecDeque::new(), mask: 0, highest: 0, started: false, epoch }
    }

    fn accept(&mut self, epoch: u32, sequence: u32) -> bool {
        if epoch != self.epoch {
            // A pessoa saiu e voltou (época nova): vale uma vez só; uma época que já passou é repetição.
            if self.old.contains(&epoch) {
                return false;
            }
            self.old.push_back(self.epoch);
            if self.old.len() > OLD_EPOCHS {
                self.old.pop_front();
            }
            self.epoch = epoch;
            self.started = false;
        }
        if !self.started {
            self.started = true;
            self.highest = sequence;
            self.mask = 1;
            return true;
        }
        if sequence > self.highest {
            let shift = sequence - self.highest;
            self.mask = if shift >= WINDOW { 1 } else { (self.mask << shift) | 1 };
            self.highest = sequence;
            return true;
        }
        let back = self.highest - sequence;
        if back >= WINDOW {
            return false;
        }
        let bit = 1u64 << back;
        if self.mask & bit != 0 {
            return false;
        }
        self.mask |= bit;
        true
    }
}
