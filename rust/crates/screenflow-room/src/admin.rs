//! Ações de administrador decididas por enquete (1.6.0): qual ação, em quem, por quanto tempo e o argumento.
//! Porta de `AdminActionSpec` em `AdminPoll.cs` (a enquete em si vem com a governança).

use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum AdminAction {
    TransferOwner = 1,
    MuteVoice = 2,
    BanChat = 3,
    MuteChat = 4,
    Kick = 5,
    VoiceTimeout = 6,
    Deafen = 7,
    SlowChat = 8,
    PinMessage = 9,
    ClearChat = 10,
    LockChannel = 11,
    RenameServer = 12,
    GiveRole = 13,
}

impl AdminAction {
    pub fn from_byte(value: u8) -> Option<Self> {
        use AdminAction::*;
        const ALL: [AdminAction; 13] =
            [TransferOwner, MuteVoice, BanChat, MuteChat, Kick, VoiceTimeout, Deafen, SlowChat, PinMessage, ClearChat, LockChannel, RenameServer, GiveRole];
        ALL.get((value as usize).checked_sub(1)?).copied()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AdminActionSpec {
    pub action: AdminAction,
    pub target: Uuid,
    pub duration_seconds: i32,
    pub arg: Uuid,
}

impl AdminActionSpec {
    pub const WIRE_BYTES: usize = 1 + 16 + 4 + 16;

    pub fn new(action: AdminAction, target: Uuid, duration_seconds: i32) -> Self {
        Self { action, target, duration_seconds, arg: Uuid::nil() }
    }

    /// De quem (ou do quê) é a decisão: o alvo, o argumento, ou os dois juntos num id só. Usa a ordem de bytes do
    /// `Guid.ToByteArray()` do .NET, como a versão em C#.
    pub fn subject(&self) -> Uuid {
        if self.arg.is_nil() {
            return self.target;
        }
        if self.target.is_nil() {
            return self.arg;
        }
        let mut hasher = Sha256::new();
        hasher.update(self.target.to_bytes_le());
        hasher.update(self.arg.to_bytes_le());
        let hash = hasher.finalize();
        Uuid::from_bytes_le(hash[..16].try_into().unwrap())
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        out.push(self.action as u8);
        out.extend_from_slice(self.target.as_bytes());
        out.extend_from_slice(&self.duration_seconds.to_be_bytes());
        out.extend_from_slice(self.arg.as_bytes());
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(Self::WIRE_BYTES);
        self.write(&mut out);
        out
    }

    pub fn read(data: &[u8]) -> Option<Self> {
        if data.len() != Self::WIRE_BYTES {
            return None;
        }
        Some(Self {
            action: AdminAction::from_byte(data[0])?,
            target: Uuid::from_bytes(data[1..17].try_into().unwrap()),
            duration_seconds: i32::from_be_bytes(data[17..21].try_into().unwrap()),
            arg: Uuid::from_bytes(data[21..37].try_into().unwrap()),
        })
    }
}
