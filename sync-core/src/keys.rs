//! What a computer keeps to take part: who it is, the key ring and the last roster it has seen.
//! The app stores this as one locked file (its key is in Keychain / Credential Manager).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::crypto::{b64, derive, lock, new_id, open, random, unb64, unb64_32, Key, Pair};
use crate::Result;

/// The list of computers, locked with the newest key.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Roster {
    pub version: u64,
    pub account: String,
    pub computers: Vec<Computer>,
    /// Ids that may never come back.
    pub removed: Vec<String>,
    /// Every key, oldest first, with the last number it was used for (none: in use).
    pub keys: Vec<Span>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Computer {
    pub id: String,
    pub name: String,
    #[serde(rename = "pub")]
    pub public: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Span {
    pub id: String,
    pub until: Option<u64>,
}

/// One computer's side of the account.
#[derive(Clone, Serialize, Deserialize)]
pub struct Member {
    pub computer: String,
    pub name: String,
    secret: String,
    /// Key id to key. Old ones stay: older items are still locked with them.
    ring: BTreeMap<String, String>,
    pub roster: Roster,
}

/// What Remove sends (service: POST /v1/remove).
pub struct Removal {
    pub key: String,
    pub roster: String,
    pub version: u64,
    /// Computer id to the new key, sealed for it.
    pub seals: BTreeMap<String, String>,
}

/// What a newer roster changed: names, to tell the person.
#[derive(Debug, Default, PartialEq)]
pub struct News {
    pub removed: Vec<String>,
    pub added: Vec<String>,
}

/// Keys only ever get an end and a successor. A removed computer still has the old key and could
/// otherwise write a roster that puts it back in use.
fn continues(known: &[Span], next: &[Span]) -> bool {
    let Some((last, ended)) = known.split_last() else { return false };
    next.len() >= known.len()
        && next[..ended.len()] == *ended
        && next[ended.len()].id == last.id
        && next.split_last().is_some_and(|(l, before)| l.until.is_none() && before.iter().all(|k| k.until.is_some()))
        // No key a second time: an ended one stays ended.
        && next.iter().enumerate().all(|(i, k)| next[..i].iter().all(|o| o.id != k.id))
}

fn new_key_id() -> String {
    b64(&random::<8>())
}

impl Member {
    /// The person's first computer, or Start again. The person was asked before this.
    pub fn first(computer: String, name: String, pair: &Pair) -> Self {
        let key = new_key_id();
        Member {
            ring: BTreeMap::from([(key.clone(), b64(&random::<32>()))]),
            roster: Roster {
                version: 1,
                account: new_id(),
                computers: vec![Computer { id: computer.clone(), name: name.clone(), public: b64(&pair.public) }],
                removed: vec![],
                keys: vec![Span { id: key, until: None }],
            },
            secret: b64(&pair.secret()),
            computer,
            name,
        }
    }

    pub fn account(&self) -> &str {
        &self.roster.account
    }

    /// The key in use.
    pub fn key_id(&self) -> &str {
        &self.roster.keys.last().expect("a roster has a key").id
    }

    fn pair(&self) -> Result<Pair> {
        Ok(Pair::from_secret(unb64_32(&self.secret)?))
    }

    /// The key for one use ("items", "pictures", "roster") under `id`; None: this computer does not
    /// have that key (yet).
    pub fn key(&self, id: &str, for_use: &str) -> Option<Key> {
        let key = unb64_32(self.ring.get(id)?).ok()?;
        Some(derive(&key, b"", &[b"use", for_use.as_bytes(), self.account().as_bytes(), id.as_bytes()]))
    }

    /// Whether `key` may have been used for the item with number `seq`.
    pub fn key_fits(&self, key: &str, seq: u64) -> bool {
        self.roster.keys.iter().any(|k| k.id == key && k.until.is_none_or(|end| seq <= end))
    }

    fn roster_tie(account: &str, key: &str, version: u64) -> [Vec<u8>; 4] {
        [b"roster".to_vec(), account.into(), key.into(), version.to_be_bytes().to_vec()]
    }

    /// The roster as the service stores it.
    pub fn locked_roster(&self, roster: &Roster) -> Result<String> {
        let key_id = &roster.keys.last().ok_or("a roster without a key")?.id;
        let key = self.key(key_id, "roster").ok_or("no key for the roster")?;
        let tie = Self::roster_tie(self.account(), key_id, roster.version);
        let plain = serde_json::to_vec(roster).map_err(|e| e.to_string())?;
        Ok(b64(&lock(&key, &tie.each_ref().map(|t| t.as_slice()), &plain)))
    }

    /// Takes a newer roster from the service. `key` is the key the service says is in use.
    pub fn take_roster(&mut self, locked: &str, key: &str, version: u64) -> Result<News> {
        if version < self.roster.version {
            return Err(format!("the service offers an older list of computers ({version}, seen {})", self.roster.version));
        }
        if version == self.roster.version {
            return Ok(News::default());
        }
        let k = self.key(key, "roster").ok_or("no key for the roster")?;
        let tie = Self::roster_tie(self.account(), key, version);
        let plain = open(&k, &tie.each_ref().map(|t| t.as_slice()), &unb64(locked)?)?;
        let next: Roster = serde_json::from_slice(&plain).map_err(|e| e.to_string())?;
        let ok = next.version == version
            && next.account == self.roster.account
            && next.keys.last().is_some_and(|k| k.id == key)
            && continues(&self.roster.keys, &next.keys)
            && self.roster.removed.iter().all(|r| next.removed.contains(r))
            && next.computers.iter().all(|c| !next.removed.contains(&c.id))
            // A computer keeps the key it came in with.
            && next.computers.iter().all(|c| self.roster.computers.iter().all(|o| o.id != c.id || o.public == c.public))
            && next.computers.iter().any(|c| c.id == self.computer);
        if !ok {
            return Err("the list of computers does not follow from the one before".into());
        }
        let names = |from: &Roster, not_in: &Roster| -> Vec<String> {
            from.computers.iter().filter(|c| not_in.computers.iter().all(|o| o.id != c.id)).map(|c| c.name.clone()).collect()
        };
        let news = News { removed: names(&self.roster, &next), added: names(&next, &self.roster) };
        self.roster = next;
        self.drop_strays();
        Ok(news)
    }

    /// The roster with one more computer, made on the helper.
    pub(crate) fn with(&self, computer: Computer) -> Result<Roster> {
        if self.roster.removed.contains(&computer.id) {
            return Err("this computer was removed".into());
        }
        let mut next = self.roster.clone();
        next.version += 1;
        next.computers.retain(|c| c.id != computer.id);
        next.computers.push(computer);
        Ok(next)
    }

    /// Only keys the roster names stay. Another computer can seal us any key; one that was planted
    /// before its sender was removed must not open a roster later.
    fn drop_strays(&mut self) {
        let named = &self.roster.keys;
        self.ring.retain(|id, _| named.iter().any(|k| k.id == *id));
    }

    // ---- Remove ----

    fn seal_tie(account: &str, key: &str, from: &str, to: &str) -> [Vec<u8>; 5] {
        [b"new key".to_vec(), account.into(), key.into(), from.into(), to.into()]
    }

    fn seal_key(&self, pair: &Pair, other: &Key, salt: &[u8], tie: &[&[u8]]) -> Result<Key> {
        Ok(derive(&pair.agree(other)?, salt, tie))
    }

    /// Removes `gone`: a new key for everybody else. `head` is the last number under the old key.
    /// Nothing changes here until the service has taken it (`removed`).
    pub fn remove(&self, gone: &str, head: u64) -> Result<(Removal, Member)> {
        if gone == self.computer {
            return Err("a computer does not remove itself".into());
        }
        let (id, key) = (new_key_id(), random::<32>());
        let mut next = self.clone();
        next.ring.insert(id.clone(), b64(&key));
        next.roster.version += 1;
        next.roster.computers.retain(|c| c.id != gone);
        next.roster.removed.push(gone.into());
        if let Some(last) = next.roster.keys.last_mut() {
            last.until = Some(head);
        }
        next.roster.keys.push(Span { id: id.clone(), until: None });
        next.drop_strays();
        let pair = self.pair()?;
        let mut seals = BTreeMap::new();
        for c in next.roster.computers.iter().filter(|c| c.id != self.computer) {
            let tie = Self::seal_tie(self.account(), &id, &self.computer, &c.id);
            let tie = tie.each_ref().map(|t| t.as_slice());
            let salt = random::<16>();
            let box_key = self.seal_key(&pair, &unb64_32(&c.public)?, &salt, &tie)?;
            seals.insert(c.id.clone(), b64(&[salt.as_slice(), &lock(&box_key, &tie, &key)].concat()));
        }
        let roster = next.locked_roster(&next.roster)?;
        Ok((Removal { key: id, roster, version: next.roster.version, seals }, next))
    }

    /// Takes a new key another computer sealed for this one. Only from a computer in the roster.
    pub fn take_seal(&mut self, key: &str, from: &str, sealed: &str) -> Result<()> {
        if self.ring.contains_key(key) {
            return Ok(());
        }
        let sender = self.roster.computers.iter().find(|c| c.id == from).ok_or("a key from an unknown computer")?;
        let sealed = unb64(sealed)?;
        let (salt, body) = sealed.split_at_checked(16).ok_or("too short to open")?;
        let tie = Self::seal_tie(self.account(), key, from, &self.computer);
        let tie = tie.each_ref().map(|t| t.as_slice());
        let box_key = self.seal_key(&self.pair()?, &unb64_32(&sender.public)?, salt, &tie)?;
        let new: Key = open(&box_key, &tie, body)?.try_into().map_err(|_| "not a key")?;
        self.ring.insert(key.into(), b64(&new));
        Ok(())
    }

    // ---- Allow (pair.rs) ----

    pub(crate) fn own_pair(&self) -> Result<Pair> {
        self.pair()
    }

    pub(crate) fn ring(&self) -> &BTreeMap<String, String> {
        &self.ring
    }

    pub(crate) fn joined(computer: String, name: String, pair: &Pair, ring: BTreeMap<String, String>, roster: Roster) -> Self {
        Member { computer, name, secret: b64(&pair.secret()), ring, roster }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two members of one account, as after Allow.
    fn two() -> (Member, Member) {
        let (pa, pb) = (Pair::new(), Pair::new());
        let mut a = Member::first("a".into(), "Mac A".into(), &pa);
        a.roster = a.with(Computer { id: "b".into(), name: "Mac B".into(), public: b64(&pb.public) }).unwrap();
        let b = Member::joined("b".into(), "Mac B".into(), &pb, a.ring.clone(), a.roster.clone());
        (a, b)
    }

    #[test]
    fn a_removal_reaches_the_others_and_not_the_removed_one() {
        let (a, mut b) = two();
        let pc = Pair::new();
        let c = Computer { id: "c".into(), name: "Mac C".into(), public: b64(&pc.public) };
        let mut a3 = a.clone();
        a3.roster = a.with(c).unwrap();
        assert_eq!(b.take_roster(&a3.locked_roster(&a3.roster).unwrap(), a3.key_id(), 3).unwrap().added, ["Mac C"]);
        let mut c = Member::joined("c".into(), "Mac C".into(), &pc, a.ring.clone(), a3.roster.clone());
        let (r, a4) = a3.remove("c", 7).unwrap();
        assert_eq!(r.seals.keys().collect::<Vec<_>>(), ["b"]);
        b.take_seal(&r.key, "a", &r.seals["b"]).unwrap();
        assert_eq!(b.take_roster(&r.roster, &r.key, r.version).unwrap(), News { removed: vec!["Mac C".into()], added: vec![] });
        // The removed one writes a roster that puts its old key back in use.
        for keys in [a3.roster.keys.clone(), vec![Span { id: a.key_id().into(), until: Some(7) }, Span { id: r.key.clone(), until: Some(9) }, a3.roster.keys[0].clone()]] {
            let mut evil = c.clone();
            evil.roster = Roster { version: r.version + 1, keys, ..b.roster.clone() };
            assert!(b.take_roster(&evil.locked_roster(&evil.roster).unwrap(), a.key_id(), r.version + 1).is_err());
        }
        assert_eq!(a4.key(&r.key, "items"), b.key(&r.key, "items"));
        assert!(c.take_seal(&r.key, "a", &r.seals["b"]).is_err());
        assert!(c.take_roster(&r.roster, &r.key, r.version).is_err());
        let old = a.key_id();
        assert!(b.key_fits(old, 7) && !b.key_fits(old, 8) && b.key_fits(&r.key, 8) && !b.key_fits("other", 1));
        // And it cannot come back under the same id.
        let back = Computer { id: "c".into(), name: "Mac C".into(), public: b64(&pc.public) };
        assert!(a4.with(back).is_err());
    }

    #[test]
    fn a_key_planted_before_the_removal_is_worth_nothing_after_it() {
        let (a, mut b) = two();
        let pc = Pair::new();
        let mut a3 = a.clone();
        a3.roster = a.with(Computer { id: "c".into(), name: "Mac C".into(), public: b64(&pc.public) }).unwrap();
        b.take_roster(&a3.locked_roster(&a3.roster).unwrap(), a3.key_id(), 3).unwrap();
        let c = Member::joined("c".into(), "Mac C".into(), &pc, a.ring.clone(), a3.roster.clone());
        // C seals a key of its own to both (the roster it would need for it goes nowhere yet).
        let (plant, mut later) = c.remove("nobody", 7).unwrap();
        b.take_seal(&plant.key, "c", &plant.seals["b"]).unwrap();
        a3.take_seal(&plant.key, "c", &plant.seals["a"]).unwrap();
        let (r, mut a4) = a3.remove("c", 7).unwrap();
        b.take_seal(&r.key, "a", &r.seals["b"]).unwrap();
        b.take_roster(&r.roster, &r.key, r.version).unwrap();
        later.roster = Roster { version: r.version + 1, ..b.roster.clone() };
        later.roster.keys.last_mut().unwrap().until = Some(9);
        later.roster.keys.push(Span { id: plant.key.clone(), until: None });
        let evil = later.locked_roster(&later.roster).unwrap();
        for m in [&mut a4, &mut b] {
            assert!(m.take_seal(&plant.key, "c", &plant.seals[&m.computer]).is_err());
            assert!(m.take_roster(&evil, &plant.key, r.version + 1).is_err());
        }
    }

    #[test]
    fn an_older_changed_or_foreign_roster_is_refused() {
        let (a, mut b) = two();
        let old = b.roster.clone();
        let mut next = a.clone();
        next.roster.version = 3;
        let good = next.locked_roster(&next.roster).unwrap();
        b.take_roster(&good, a.key_id(), 3).unwrap();
        assert!(b.take_roster(&a.locked_roster(&old).unwrap(), a.key_id(), 2).is_err());
        assert!(b.take_roster(&good, a.key_id(), 4).is_err());
        // Same key, but it swaps another computer's public key.
        let mut bad = next.clone();
        bad.roster.version = 4;
        bad.roster.computers[0].public = b64(&Pair::new().public);
        assert!(b.take_roster(&bad.locked_roster(&bad.roster).unwrap(), a.key_id(), 4).is_err());
        // A roster of somebody else's account.
        let other = Member::first("a".into(), "Mac A".into(), &Pair::new());
        assert!(b.take_roster(&other.locked_roster(&other.roster).unwrap(), a.key_id(), 5).is_err());
        assert_eq!(b.roster, next.roster);
    }

    #[test]
    fn a_new_key_from_an_unknown_computer_is_refused() {
        let (a, mut b) = two();
        let (r, _) = a.remove("x", 0).unwrap();
        assert!(b.take_seal(&r.key, "x", &r.seals["b"]).is_err());
        assert!(b.take_seal("another-id", "a", &r.seals["b"]).is_err());
        b.take_seal(&r.key, "a", &r.seals["b"]).unwrap();
    }

    #[test]
    fn stored_and_read_back() {
        let (a, _) = two();
        let b: Member = serde_json::from_str(&serde_json::to_string(&a).unwrap()).unwrap();
        assert_eq!((b.key(a.key_id(), "items"), &b.roster), (a.key(a.key_id(), "items"), &a.roster));
    }
}
