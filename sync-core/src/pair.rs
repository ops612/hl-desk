//! Allow: how a new computer (N) gets the keys from one that is in (O), with a dishonest service in
//! between. N first binds itself to its key and nonce (commit); O answers with its own only after a
//! person pressed Continue; both can then work out the same 6 digits, and nobody could steer them.
//! The person types N's digits into O. N in turn waits for the person to say that O was happy.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::crypto::{b64, derive, hash, lock, open, random, unb64, unb64_32, Key, Pair};
use crate::keys::{Computer, Member, Roster};
use crate::Result;

/// Wrong numbers before a try ends.
const TRIES: u32 = 3;

/// Who asks: hashed into everything.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Asker {
    /// The person (staff ID), so a request cannot be moved to somebody else.
    pub person: String,
    pub computer: String,
    pub name: String,
}

fn commit(a: &Asker, public: &Key, nonce: &Key) -> Key {
    hash(&[b"commit", a.person.as_bytes(), a.computer.as_bytes(), a.name.as_bytes(), public, nonce])
}

/// O's answer, as both sides see it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    pub computer: String,
    #[serde(rename = "pub")]
    pub public: String,
    pub nonce: String,
}

/// Everything both sides said, in one hash.
fn talk(commit: &Key, o: &Answer, n_public: &Key, n_nonce: &Key) -> Result<Key> {
    Ok(hash(&[b"talk", commit, o.computer.as_bytes(), &unb64_32(&o.public)?, &unb64_32(&o.nonce)?, n_public, n_nonce]))
}

fn digits(talk: &Key) -> String {
    let h = hash(&[b"digits", talk]);
    format!("{:06}", u64::from_be_bytes(h[..8].try_into().expect("8 bytes")) % 1_000_000)
}

#[derive(Serialize, Deserialize)]
struct Gift {
    ring: BTreeMap<String, String>,
    roster: Roster,
}

// ---- the new computer ----

pub struct Asking {
    pub asker: Asker,
    pair: Pair,
    nonce: Key,
    talk: Option<(Answer, Key)>,
}

impl Asking {
    /// A new try has a new pair and nonce.
    pub fn new(asker: Asker) -> Self {
        Asking { asker, pair: Pair::new(), nonce: random(), talk: None }
    }

    pub fn commit(&self) -> String {
        b64(&commit(&self.asker, &self.pair.public, &self.nonce))
    }

    /// O answered. Only the first answer counts. Returns what to reveal (public key, nonce).
    pub fn answered(&mut self, answer: &Answer) -> Result<(String, String)> {
        match &self.talk {
            Some((first, _)) if first != answer => return Err("a second answer for the same request".into()),
            Some(_) => {}
            None => {
                self.pair.agree(&unb64_32(&answer.public)?)?;
                let commit = commit(&self.asker, &self.pair.public, &self.nonce);
                self.talk = Some((answer.clone(), talk(&commit, answer, &self.pair.public, &self.nonce)?));
            }
        }
        Ok((b64(&self.pair.public), b64(&self.nonce)))
    }

    /// The number to show.
    pub fn number(&self) -> Option<String> {
        self.talk.as_ref().map(|(_, t)| digits(t))
    }

    /// Opens what O sent. The app uses it only after the person says that O shows "connected".
    pub fn allowed(&self, sealed: &str) -> Result<Member> {
        let (answer, talk) = self.talk.as_ref().ok_or("nothing was answered yet")?;
        let key = derive(&self.pair.agree(&unb64_32(&answer.public)?)?, talk, &[b"gift"]);
        let gift: Gift = serde_json::from_slice(&open(&key, &[b"gift", talk], &unb64(sealed)?)?).map_err(|e| e.to_string())?;
        let me = gift.roster.computers.iter().find(|c| c.id == self.asker.computer);
        let helper = gift.roster.computers.iter().find(|c| c.id == answer.computer);
        if me.is_none_or(|c| c.public != b64(&self.pair.public)) || helper.is_none_or(|c| c.public != answer.public) {
            return Err("the list of computers does not have both of us".into());
        }
        let last = gift.roster.keys.last().ok_or("a roster without a key")?;
        if !gift.ring.contains_key(&last.id) {
            return Err("the key in use is missing".into());
        }
        Ok(Member::joined(self.asker.computer.clone(), self.asker.name.clone(), &self.pair, gift.ring, gift.roster))
    }
}

// ---- the computer that is in ----

pub struct Helping {
    asker: Asker,
    commit: Key,
    pub answer: Answer,
    talk: Option<(Key, Key)>,
    wrong: u32,
}

/// What Allow sends (service: POST /v1/pair/allow), and this computer's side after it.
pub struct Allowed {
    pub seal: String,
    pub roster: String,
    pub version: u64,
    pub member: Member,
}

#[derive(Debug, PartialEq)]
pub enum Typed {
    Right,
    Wrong,
    /// Too many wrong numbers: this try is over.
    Over,
}

impl Helping {
    /// The person pressed Continue: only now does our nonce exist.
    pub fn new(me: &Member, asker: Asker, commit: &str) -> Result<Self> {
        if asker.computer == me.computer {
            return Err("a computer cannot let itself in".into());
        }
        let answer = Answer { computer: me.computer.clone(), public: b64(&me.own_pair()?.public), nonce: b64(&random::<32>()) };
        Ok(Helping { asker, commit: unb64_32(commit)?, answer, talk: None, wrong: 0 })
    }

    /// N showed its key: it must be the one it was bound to.
    pub fn revealed(&mut self, public: &str, nonce: &str) -> Result<()> {
        let (public, nonce) = (unb64_32(public)?, unb64_32(nonce)?);
        if commit(&self.asker, &public, &nonce) != self.commit {
            return Err("the new computer changed its key".into());
        }
        if self.talk.is_none() {
            self.talk = Some((talk(&self.commit, &self.answer, &public, &nonce)?, public));
        }
        Ok(())
    }

    /// Whether the number can be typed already.
    pub fn ready(&self) -> bool {
        self.talk.is_some()
    }

    pub fn typed(&mut self, number: &str) -> Typed {
        let number: String = number.chars().filter(char::is_ascii_digit).collect();
        match &self.talk {
            Some((talk, _)) if self.wrong < TRIES && number == digits(talk) => Typed::Right,
            _ => {
                self.wrong += 1;
                if self.wrong < TRIES { Typed::Wrong } else { Typed::Over }
            }
        }
    }

    /// The right number was typed: the keys for N and the list with N on it.
    pub fn allow(&self, me: &Member) -> Result<Allowed> {
        let (talk, public) = self.talk.as_ref().ok_or("the new computer has not answered yet")?;
        let mut member = me.clone();
        member.roster = me.with(Computer { id: self.asker.computer.clone(), name: self.asker.name.clone(), public: b64(public) })?;
        let key = derive(&me.own_pair()?.agree(public)?, talk, &[b"gift"]);
        let gift = serde_json::to_vec(&Gift { ring: me.ring().clone(), roster: member.roster.clone() }).map_err(|e| e.to_string())?;
        Ok(Allowed {
            seal: b64(&lock(&key, &[b"gift", talk], &gift)),
            roster: member.locked_roster(&member.roster)?,
            version: member.roster.version,
            member,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asker(name: &str) -> Asker {
        Asker { person: "staff-1".into(), computer: format!("id-{name}"), name: name.into() }
    }

    fn first() -> Member {
        Member::first("id-a".into(), "Mac A".into(), &Pair::new())
    }

    #[test]
    fn a_new_computer_gets_in() {
        let a = first();
        let mut n = Asking::new(asker("b"));
        let mut o = Helping::new(&a, asker("b"), &n.commit()).unwrap();
        assert_eq!((n.number(), o.ready()), (None, false));
        let (public, nonce) = n.answered(&o.answer).unwrap();
        o.revealed(&public, &nonce).unwrap();
        let number = n.number().unwrap();
        assert_eq!(number.len(), 6);
        assert_eq!(o.typed(&format!(" {} {} ", &number[..3], &number[3..])), Typed::Right);
        let done = o.allow(&a).unwrap();
        let b = n.allowed(&done.seal).unwrap();
        assert_eq!(b.roster, done.member.roster);
        assert_eq!(b.key(a.key_id(), "items"), a.key(a.key_id(), "items"));
        assert_eq!(b.roster.computers.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["id-a", "id-b"]);
    }

    #[test]
    fn a_service_in_the_middle_gives_two_numbers_and_opens_nothing() {
        let a = first();
        let mut n = Asking::new(asker("b"));
        // Towards O it plays N with its own key, towards N it plays O.
        let mut false_n = Asking::new(asker("b"));
        let mut o = Helping::new(&a, asker("b"), &false_n.commit()).unwrap();
        let fake = Member::first("id-a".into(), "Mac A".into(), &Pair::new());
        let false_o = Helping::new(&fake, asker("b"), &n.commit()).unwrap();
        n.answered(&false_o.answer).unwrap();
        let (public, nonce) = false_n.answered(&o.answer).unwrap();
        o.revealed(&public, &nonce).unwrap();
        assert_ne!(n.number(), false_n.number());
        assert_eq!(o.typed(&n.number().unwrap()), Typed::Wrong);
    }

    #[test]
    fn keys_cannot_change_after_the_commit() {
        let a = first();
        let mut n = Asking::new(asker("b"));
        let mut o = Helping::new(&a, asker("b"), &n.commit()).unwrap();
        let mut other = Asking::new(asker("b"));
        let (public, nonce) = other.answered(&o.answer).unwrap();
        assert!(o.revealed(&public, &nonce).is_err() && !o.ready());
        // Another name or person is another request.
        for wrong in [asker("c"), Asker { person: "staff-2".into(), ..asker("b") }, Asker { name: "Mac Z".into(), ..asker("b") }] {
            let mut o = Helping::new(&a, wrong, &n.commit()).unwrap();
            let (public, nonce) = Asking::new(asker("b")).answered(&o.answer).unwrap();
            assert!(o.revealed(&public, &nonce).is_err());
        }
        n.answered(&o.answer).unwrap();
        assert!(n.answered(&Helping::new(&a, asker("b"), &n.commit()).unwrap().answer).is_err());
    }

    #[test]
    fn three_wrong_numbers_end_it_even_if_the_next_is_right() {
        let a = first();
        let mut n = Asking::new(asker("b"));
        let mut o = Helping::new(&a, asker("b"), &n.commit()).unwrap();
        assert_eq!(o.typed("000000"), Typed::Wrong);
        let (public, nonce) = n.answered(&o.answer).unwrap();
        o.revealed(&public, &nonce).unwrap();
        assert_eq!((o.typed("1"), o.typed("")), (Typed::Wrong, Typed::Over));
        assert_eq!(o.typed(&n.number().unwrap()), Typed::Over);
    }

    #[test]
    fn a_gift_from_somebody_else_or_for_somebody_else_is_refused() {
        let a = first();
        let mut n = Asking::new(asker("b"));
        let mut o = Helping::new(&a, asker("b"), &n.commit()).unwrap();
        let (public, nonce) = n.answered(&o.answer).unwrap();
        o.revealed(&public, &nonce).unwrap();
        let seal = o.allow(&a).unwrap().seal;
        let mut m = Asking::new(asker("b"));
        assert!(m.allowed(&seal).is_err());
        m.answered(&o.answer).unwrap();
        assert!(m.allowed(&seal).is_err());
        let mut bent = unb64(&seal).unwrap();
        *bent.last_mut().unwrap() ^= 1;
        assert!(n.allowed(&b64(&bent)).is_err());
    }

    #[test]
    fn a_computer_cannot_let_itself_in() {
        let a = first();
        let me = Asker { person: "staff-1".into(), computer: "id-a".into(), name: "Mac A".into() };
        assert!(Helping::new(&a, me, &b64(&[0; 32])).is_err());
    }
}
