//! Fixed-width wire format. Reject oversized frames before allocating, and
//! authenticate the server fingerprint, timestamp and exact ordered IDs together.
use super::*;
use ring::signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519};
pub(super) const MAX_FRAME: usize = 2 * 1024 * 1024;
const MAGIC: &[u8; 8] = b"DZORDER1";
const HEADER: usize = 8 + 32 + 8;
const AUTH: usize = 32 + 64;
pub(super) fn fresh(launch: u64, at: u64) -> bool {
    at.checked_sub(launch).is_some_and(|age| age < 86400)
}

pub(super) fn sign(seed: &Key, server: &Key, launch: u64, mods: &[u64]) -> Result<Vec<u8>> {
    ensure!(
        valid_ids(mods) && mods.len() <= (MAX_FRAME - HEADER - AUTH) / 8,
        "Invalid or oversized peer list"
    );
    let signer = Ed25519KeyPair::from_seed_unchecked(seed)
        .map_err(|_| anyhow!("Cannot create peer identity"))?;
    let mut bytes = Vec::with_capacity(HEADER + AUTH + mods.len() * 8);
    bytes.extend(MAGIC);
    bytes.extend(server);
    bytes.extend(launch.to_be_bytes());
    for id in mods {
        bytes.extend(id.to_be_bytes());
    }
    let sig = signer.sign(&bytes);
    bytes.extend(signer.public_key().as_ref());
    bytes.extend(sig.as_ref());
    Ok(bytes)
}

#[derive(Debug)]
pub(super) struct Report {
    pub signer: Key,
    pub mods: Vec<u64>,
    pub raw: Vec<u8>,
}
pub(super) fn verify(server: &Key, raw: Vec<u8>, at: u64) -> Option<Report> {
    if !(HEADER + AUTH + 8..=MAX_FRAME).contains(&raw.len())
        || !raw.len().is_multiple_of(8)
        || &raw[..8] != MAGIC
        || raw[8..40] != *server
    {
        return None;
    }
    let launch = u64::from_be_bytes(raw[40..HEADER].try_into().ok()?);
    if !fresh(launch, at) {
        return None;
    }
    let (body, auth) = raw.split_at(raw.len() - AUTH);
    let signer: Key = auth[..32].try_into().ok()?;
    UnparsedPublicKey::new(&ED25519, signer)
        .verify(body, &auth[32..])
        .ok()?;
    let mods = body[HEADER..]
        .as_chunks::<8>()
        .0
        .iter()
        .map(|&b| u64::from_be_bytes(b))
        .collect::<Vec<_>>();
    valid_ids(&mods).then_some(Report { signer, mods, raw })
}

// Count distinct keys, never multiple packets from one launcher. A single
// conflicting valid observation vetoes recovery, including a cached pair.
#[derive(Default)]
pub(super) struct Votes {
    pair: Vec<Report>,
    pub conflict: bool,
}
impl Votes {
    pub fn add(&mut self, report: Report) {
        if self.pair.first().is_some_and(|r| r.mods != report.mods) {
            self.conflict = true;
        } else if self.pair.len() < 2 && !self.pair.iter().any(|r| r.signer == report.signer) {
            self.pair.push(report);
        }
    }
    pub fn agreed(&self) -> Option<&[u64]> {
        if self.pair.len() == 2 && !self.conflict {
            Some(&self.pair[0].mods)
        } else {
            None
        }
    }
    pub fn merge(&mut self, other: Self) {
        for report in other.pair {
            self.add(report);
        }
    }
    pub fn encode(&self) -> Option<Vec<u8>> {
        self.agreed()?;
        Some([self.pair[0].raw.as_slice(), self.pair[1].raw.as_slice()].concat())
    }
    pub fn decode(server: &Key, bytes: &[u8], at: u64) -> Option<Self> {
        // An agreeing pair always has two equally sized messages.
        if bytes.len() > MAX_FRAME * 2 || !bytes.len().is_multiple_of(2) {
            return None;
        }
        let (a, b) = bytes.split_at(bytes.len() / 2);
        let mut v = Self::default();
        for raw in [a, b] {
            v.add(verify(server, raw.to_vec(), at)?);
        }
        v.agreed()?;
        Some(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_modified_stale_wrong_server_and_malformed_frames() {
        let raw = sign(&[7; 32], &[1; 32], 100, &[1, 2, 3]).unwrap();
        assert!(verify(&[1; 32], raw.clone(), 100).is_some());
        for at in [99, 86500] {
            assert!(verify(&[1; 32], raw.clone(), at).is_none());
        }
        assert!(verify(&[2; 32], raw.clone(), 101).is_none());
        for index in [0, 10, 47, 51, raw.len() - 1] {
            let mut changed = raw.clone();
            changed[index] ^= 1;
            assert!(verify(&[1; 32], changed, 101).is_none());
        }
        assert!(verify(&[1; 32], vec![0; MAX_FRAME + 1], 101).is_none());
        assert!(sign(&[7; 32], &[1; 32], 100, &[1, 1]).is_err());
    }
    #[test]
    fn replay_conflict_and_cache_expiry() {
        let server = [4; 32];
        let report = |id, mods: &[u64]| {
            verify(&server, sign(&[id; 32], &server, 100, mods).unwrap(), 110).unwrap()
        };
        let mut votes = Votes::default();
        for _ in 0..3 {
            votes.add(report(1, &[1, 2]));
        }
        assert!(votes.agreed().is_none());
        votes.add(report(2, &[1, 2]));
        let data = votes.encode().unwrap();
        assert_eq!(
            Votes::decode(&server, &data, 101)
                .unwrap()
                .agreed()
                .unwrap(),
            [1, 2]
        );
        assert!(Votes::decode(&server, &data, 86500).is_none());
        votes.add(report(3, &[2, 1]));
        assert!(votes.conflict && votes.agreed().is_none());
    }
}
