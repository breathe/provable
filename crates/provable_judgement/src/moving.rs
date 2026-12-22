//! Whether a channel moves to an admitted commit: what is judged before it does. The rule
//! is `proofs/channel.lean`'s: it moves only to a commit that was admitted, and only
//! forward.

use crate::MayLand;

/// What a channel names now.
#[derive(Debug, Clone, Copy)]
pub struct Named<'a> {
    /// The channel's own commit, and the admitted commit it names.
    pub at: &'a str,
    pub commit: &'a str,
    /// Whether that commit is before the one admitted now, in its history.
    pub before: bool,
    /// Whether it says all of that commit that it would say now.
    pub same: bool,
    /// Whether it has each signature the target asks for.
    pub signed: bool,
}

/// What becomes of a channel.
#[derive(Debug, PartialEq, Eq)]
pub enum Move {
    Moves(MayMove),
    /// It says this already, signed.
    Stands,
    /// It names a commit that the admitted one is not after.
    NotAfter,
}

/// That a channel may be moved to one admitted commit, once, from what it was judged at.
/// Only this module makes one, and the move uses it up.
#[derive(Debug, PartialEq, Eq)]
pub struct MayMove {
    commit: String,
    from: Option<String>,
}

impl MayMove {
    /// The admitted commit it may name.
    pub fn commit(&self) -> &str {
        &self.commit
    }

    /// The channel's own commit it may be moved from; none when it named nothing. One
    /// that another gate has moved since is not what was judged.
    pub fn from(&self) -> Option<&str> {
        self.from.as_deref()
    }
}

/// Whether a channel that names `named` now moves to the commit that `may` land. One that
/// names the commit already moves too when it does not say all of it, or lacks a signature.
pub fn judge_move(may: MayLand, named: Option<Named>) -> Move {
    match named {
        Some(named) if named.same && named.signed => Move::Stands,
        Some(named) if named.commit != may.commit() && !named.before => Move::NotAfter,
        named => Move::Moves(MayMove {
            commit: may.commit().to_owned(),
            from: named.map(|named| named.at.to_owned()),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::judge_landing;

    /// Commit 0, then 1 and 2 on lines of their own, 3 after both, and 4 after 1 alone:
    /// whether `old` is before `new`.
    fn before(old: usize, new: usize) -> bool {
        matches!((old, new), (0, 1..=4) | (1, 3 | 4) | (2, 3))
    }

    /// Over every order in which gates can offer five commits of a history that forks: what
    /// a channel names only ever goes forward, a commit is passed over only when it is not
    /// after the one named, and each move is from what was judged.
    #[test]
    fn a_channel_moves_only_forward_whatever_is_offered() {
        let (mut moves, mut left) = (0, 0);
        for offers in 0..5_usize.pow(4) {
            let mut named: Option<usize> = None;
            for turn in 0..4 {
                let offered = offers / 5_usize.pow(turn) % 5;
                let may = judge_landing(&offered.to_string(), &[]).unwrap();
                let words = named.map(|named| (format!("at {named}"), named.to_string()));
                let judged = judge_move(
                    may,
                    named.zip(words.as_ref()).map(|(named, (at, commit))| Named {
                        at,
                        commit,
                        before: before(named, offered),
                        same: named == offered,
                        signed: true,
                    }),
                );
                match judged {
                    Move::Moves(may) => {
                        assert_eq!(may.commit(), offered.to_string());
                        assert_eq!(may.from(), words.as_ref().map(|(at, _)| at.as_str()));
                        assert!(named.is_none_or(|named| before(named, offered)));
                        named = Some(offered);
                        moves += 1;
                    }
                    Move::Stands => assert_eq!(named, Some(offered)),
                    Move::NotAfter => {
                        let named = named.expect("a channel that names nothing takes any");
                        assert!(named != offered && !before(named, offered));
                        left += 1;
                    }
                }
            }
        }
        assert!(moves > 0 && left > 0);
    }

    /// A channel that names the commit already is written again only when it says less of
    /// it than it would now, or lacks a signature.
    #[test]
    fn a_channel_is_left_only_when_it_says_all_of_it_signed() {
        for (same, signed) in [(false, false), (false, true), (true, false), (true, true)] {
            let named = Named {
                at: "a",
                commit: "c",
                before: false,
                same,
                signed,
            };
            let judged = judge_move(judge_landing("c", &[]).unwrap(), Some(named));
            assert_eq!(judged == Move::Stands, same && signed, "{named:?}");
            assert_ne!(judged, Move::NotAfter, "{named:?}");
        }
    }
}
