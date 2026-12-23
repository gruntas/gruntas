//! What an admin's device seals to a person joining the workspace's people
//! list (the clusters spec, R-CLU-2): the reply of a workspace member
//! pairing (`pairing::PeerKind::WorkspaceMember`), opaque to the pairing
//! itself. It hands the joiner the pin it reads the list by: entry 0 is
//! trusted on first use only by the device that starts a list, and every
//! other reader is given its pin by an admin's device or its own person's.
//!
//! ```text
//! version  u8        1
//! inviter  [32]      the admin's device list root, who signed the add
//! seq      u64       the people list's head after the add entry
//! hash     [32]      that head's hash
//! ```
//!
//! Projects (PJ09) adds the workspace key, wrapped to the person, as
//! version 2; this version refuses any other.

use crate::device_chain::Head;

/// The format this gruntas writes and reads.
pub const WELCOME_V1: u8 = 1;
const LEN: usize = 1 + 32 + 8 + 32;

/// The sealed reply: who let the person in, and the head to pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Welcome {
    pub inviter: [u8; 32],
    pub head: Head,
}

impl Welcome {
    pub fn encode(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(LEN);
        b.push(WELCOME_V1);
        b.extend_from_slice(&self.inviter);
        b.extend_from_slice(&self.head.seq.to_be_bytes());
        b.extend_from_slice(&self.head.hash);
        b
    }

    /// Strictly: one version, no trailing bytes.
    pub fn decode(b: &[u8]) -> Option<Welcome> {
        if b.len() != LEN || b[0] != WELCOME_V1 {
            return None;
        }
        Some(Welcome {
            inviter: b[1..33].try_into().ok()?,
            head: Head {
                seq: u64::from_be_bytes(b[33..41].try_into().ok()?),
                hash: b[41..73].try_into().ok()?,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_welcome_round_trips_and_nothing_else_reads() {
        let w = Welcome {
            inviter: [1; 32],
            head: Head {
                seq: 3,
                hash: [2; 32],
            },
        };
        let b = w.encode();
        assert_eq!(Welcome::decode(&b), Some(w));
        assert_eq!(Welcome::decode(&b[..b.len() - 1]), None);
        let mut v2 = b.clone();
        v2[0] = 2;
        assert_eq!(Welcome::decode(&v2), None);
    }
}
