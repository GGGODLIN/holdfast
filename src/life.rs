//! When a machine is told to hibernate, guarded, woken and let go: one decision, from what is so now.
//!
//! It keeps nothing of its own. What must outlive this process is on disk (`ours`) or in the kernel (`guarded`,
//! `news`), so a daemon that starts anew decides just as the one before it would have.

/// Where the control API says a machine is, and where it is going.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Phase {
    Running,
    Hibernated,
    /// Stopped or paused: not by us, and nothing here to do.
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cluster {
    /// It could not be asked, which says nothing of the machine.
    Unreachable,
    Gone,
    At {
        phase: Phase,
        wanted: Phase,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Facts {
    pub cluster: Cluster,
    /// We wrote down that we would tell it to hibernate, and have not let it go since.
    pub ours: bool,
    /// Whether an order to hibernate that we gave may still take effect without the cluster showing it yet.
    pub unsettled: bool,
    /// The packet program keeps its packets from virtax.
    pub guarded: bool,
    /// Something arrived for it that it has to deal with itself.
    pub news: bool,
    /// It has nothing to do.
    pub idle: bool,
    /// It may sleep: it carries its label, and Holdfast is not being removed.
    pub managed: bool,
}

/// To be done in the order given, stopping at the first that fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Act {
    /// Write down that it is ours.
    Record,
    Guard,
    /// Guard it, and take it that something arrived while nobody did.
    GuardLate,
    Hibernate,
    Wake,
    /// Put the packet program on its tap, which is a new one after each wake.
    Attach,
    /// Let its packets through again, and count what arrived as dealt with.
    Release,
    /// Strike it from the record.
    Forget,
}

/// What to do now.
#[must_use]
pub fn decide(facts: &Facts) -> &'static [Act] {
    use Act::{Attach, Forget, Guard, GuardLate, Hibernate, Record, Release, Wake};

    let Cluster::At { phase, wanted } = facts.cluster else {
        let gone = facts.cluster == Cluster::Gone && (facts.ours || facts.guarded);
        return if gone { &[Release, Forget] } else { &[] };
    };
    match (phase, wanted) {
        // It runs: it was woken, or never went.
        (Phase::Running, Phase::Running) if facts.unsettled => &[],
        (Phase::Running, Phase::Running) if facts.ours || facts.guarded => &[Attach, Release, Forget],
        (Phase::Running, Phase::Running) if facts.idle && facts.managed => &[Record, Guard, Hibernate],
        (Phase::Running, Phase::Running) => &[],
        // A user's own doing.
        _ if !facts.ours => &[],
        // It rests with nobody on guard, as after a restart of the host: what arrived meanwhile is not known.
        (Phase::Hibernated, Phase::Hibernated) if !facts.guarded => &[GuardLate, Wake],
        (Phase::Hibernated, Phase::Hibernated) if facts.news || !facts.managed => &[Wake],
        (Phase::Hibernated, _) | (Phase::Running, Phase::Hibernated) if !facts.guarded => &[Guard],
        // On its way. A wake now would be refused; what arrived is kept until it is there.
        (Phase::Hibernated, _) | (Phase::Running, Phase::Hibernated) => &[],
        // Someone stopped or paused it: it is theirs now.
        _ => &[Release, Forget],
    }
}

#[cfg(test)]
mod every_order;
