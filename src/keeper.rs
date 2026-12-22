//! Carries out, for one machine, what [`life::decide`] says, over and over.

use std::time::Duration;

use crate::life::{Act, Facts, decide};

/// How long after a failure it is tried again.
pub const RETRY: Duration = Duration::from_secs(1);

/// What the keeper sees and does: the cluster, the packet program and the record, or a stand-in in the tests.
#[allow(async_fn_in_trait)]
pub trait World {
    async fn facts(&mut self) -> Facts;
    async fn act(&mut self, act: Act) -> anyhow::Result<()>;
    /// Returns when something may have changed, or it is time to look again.
    async fn changed(&mut self);
    /// There is nothing left to keep: it is neither managed nor in our hands.
    fn done(&self) -> bool;
    /// An act failed and is tried again later.
    fn failed(&mut self, act: Act, why: &anyhow::Error);
}

/// Looks, does what follows from it, and waits for something to change, until there is nothing left to keep.
pub async fn keep(world: &mut impl World) {
    loop {
        let acts = decide(&world.facts().await);
        if world.done() {
            return;
        }
        if acts.is_empty() {
            world.changed().await;
        }
        for act in acts {
            if let Err(why) = world.act(*act).await {
                world.failed(*act, &why);
                tokio::time::sleep(RETRY).await;
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use tokio::time::Instant;

    use super::*;
    use crate::life::{Cluster, Phase};

    /// A machine that rests with news waiting, on a cluster that has no room for it three times over. The failures
    /// are the control API's: `exhausted` for want of room and `unavailable` when it cannot say (SDK `Error`).
    struct Full {
        refuses: usize,
        asked: Rc<RefCell<Vec<Duration>>>,
        told: Rc<RefCell<Vec<String>>>,
        start: Instant,
        awake: bool,
        ours: bool,
    }

    impl World for Full {
        async fn facts(&mut self) -> Facts {
            let phase = if self.awake { Phase::Running } else { Phase::Hibernated };
            Facts {
                cluster: Cluster::At { phase, wanted: phase },
                ours: self.ours,
                unsettled: false,
                guarded: self.ours,
                news: true,
                idle: false,
                managed: true,
            }
        }

        async fn act(&mut self, act: Act) -> anyhow::Result<()> {
            match act {
                Act::Wake => {
                    self.asked.borrow_mut().push(self.start.elapsed());
                    anyhow::ensure!(self.asked.borrow().len() > self.refuses, "no worker has room for it");
                    self.awake = true;
                }
                Act::Forget => self.ours = false,
                _ => {}
            }
            Ok(())
        }

        async fn changed(&mut self) {
            std::future::pending().await
        }

        fn done(&self) -> bool {
            !self.ours
        }

        fn failed(&mut self, act: Act, why: &anyhow::Error) {
            self.told.borrow_mut().push(format!("{act:?}: {why}"));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_wake_that_fails_is_tried_again_at_a_steady_pace_and_says_why() {
        let (asked, told) = (Rc::default(), Rc::default());
        let mut world = Full {
            refuses: 3,
            asked: Rc::clone(&asked),
            told: Rc::clone(&told),
            start: Instant::now(),
            awake: false,
            ours: true,
        };
        tokio::time::timeout(Duration::from_secs(20), keep(&mut world)).await.expect("it goes on for ever");
        assert!(world.awake && !world.ours, "it was woken and let go");
        let paces: Vec<Duration> = asked.borrow().windows(2).map(|two| two[1] - two[0]).collect();
        assert_eq!(paces, [RETRY; 3]);
        assert_eq!(*told.borrow(), ["Wake: no worker has room for it"; 3]);
    }
}
