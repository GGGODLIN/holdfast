//! Every order in which requests, hibernation, failures and crashes can fall, tried against the real decision.
//!
//! The cluster, the machine, the network and a daemon that may die between any two acts are modelled here; what the
//! daemon does comes from [`decide`] alone. All states that can be reached are visited, with at most two requests,
//! two crashes, two failures of the control API, two times that the machine falls idle, a user who hibernates it once
//! and may wake it at any time, and one moment from which it is to be awake: its label goes, or Holdfast does. What is found holds within those numbers and under what the model says of virtax:
//!
//! - an order to hibernate is taken up within its deadline or never (`InFlight`);
//! - wake is refused unless the machine rests hibernated (seen on 0.1.17);
//! - between its pause and the end of its hibernation a machine has a tap and takes nothing from it.

use std::collections::{HashMap, VecDeque};

use super::*;

const REQUESTS: u8 = 2;
const CRASHES: u8 = 2;
const FAILURES: u8 = 2;
const IDLES: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Place {
    Running,
    /// Told to hibernate, still running.
    Falling,
    /// Held still while it is saved; it still has its tap.
    Paused,
    Hibernated,
    /// Told to wake.
    Rising,
}

/// Where one request of the client is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Request {
    Unsent,
    /// Sent, and not known by the client to have arrived: it sends it again until it is.
    Sent,
    /// The machine has it.
    Taken,
    Answered,
    /// Sent to a machine its user had hibernated: not ours to save.
    Lost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum InFlight {
    Nothing,
    Hibernate,
}

/// What the daemon has in its head: lost when it dies.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Mind {
    todo: Vec<Act>,
    /// Its order to hibernate was answered, one way or the other.
    answered: bool,
    /// Its last look showed the machine resting.
    saw_rest: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct World {
    place: Place,
    requests: [Request; REQUESTS as usize],
    in_flight: InFlight,
    // On disk and in the kernel.
    ours: bool,
    guarded: bool,
    attached: bool,
    held: bool,
    owes: bool,
    idle: bool,
    managed: bool,
    mind: Option<Mind>,
    /// Its user hibernated it, and that is none of our business.
    by_user: bool,
    user_did: bool,
    crashes: u8,
    failures: u8,
    idles: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Event {
    Send(usize),
    Answer(usize),
    HibernateTaken,
    HibernateLost,
    Pause,
    Rest,
    CallOffHibernate,
    Rise,
    CallOffWake,
    FallIdle,
    UserHibernates,
    UserWakes,
    LetGo,
    Look,
    Act,
    ActFails,
    Die,
    Start,
}

impl World {
    fn new() -> Self {
        Self {
            place: Place::Running,
            requests: [Request::Unsent; REQUESTS as usize],
            in_flight: InFlight::Nothing,
            ours: false,
            guarded: false,
            attached: true,
            held: false,
            owes: false,
            idle: false,
            managed: true,
            mind: Some(Mind { todo: Vec::new(), answered: true, saw_rest: false }),
            by_user: false,
            user_did: false,
            crashes: 0,
            failures: 0,
            idles: 0,
        }
    }

    fn has_tap(&self) -> bool {
        matches!(self.place, Place::Running | Place::Falling | Place::Paused)
    }

    fn runs(&self) -> bool {
        matches!(self.place, Place::Running | Place::Falling)
    }

    fn cluster(&self) -> Cluster {
        let (phase, wanted) = match self.place {
            Place::Running => (Phase::Running, Phase::Running),
            Place::Falling | Place::Paused => (Phase::Running, Phase::Hibernated),
            Place::Hibernated => (Phase::Hibernated, Phase::Hibernated),
            Place::Rising => (Phase::Hibernated, Phase::Running),
        };
        Cluster::At { phase, wanted }
    }

    fn facts(&self, mind: &Mind) -> Facts {
        // Whoever starts anew waits out the deadline of an order it may have given before.
        let unsettled = self.ours && !mind.answered && self.in_flight == InFlight::Hibernate;
        Facts {
            cluster: self.cluster(),
            ours: self.ours,
            unsettled,
            guarded: self.guarded,
            news: self.held || (self.owes && !self.runs()),
            idle: self.idle && !self.owes,
            managed: self.managed,
        }
    }

    /// The daemon is about to do something.
    fn busy(&self) -> bool {
        self.in_flight != InFlight::Nothing || self.mind.as_ref().is_some_and(|mind| !mind.todo.is_empty())
    }

    fn events(&self) -> Vec<Event> {
        let mut events = Vec::new();
        for (at, request) in self.requests.iter().enumerate() {
            match request {
                Request::Unsent | Request::Sent => events.push(Event::Send(at)),
                Request::Taken if self.runs() => events.push(Event::Answer(at)),
                Request::Taken | Request::Answered | Request::Lost => {}
            }
        }
        if self.in_flight == InFlight::Hibernate {
            events.extend([Event::HibernateTaken, Event::HibernateLost]);
        }
        match self.place {
            Place::Running if !self.idle && self.idles < IDLES => events.push(Event::FallIdle),
            Place::Running => {}
            Place::Falling => events.extend([Event::Pause, Event::CallOffHibernate]),
            Place::Paused => events.extend([Event::Rest, Event::CallOffHibernate]),
            Place::Hibernated => {}
            Place::Rising => {
                events.push(Event::Rise);
                if self.failures < FAILURES {
                    events.push(Event::CallOffWake);
                }
            }
        }
        if self.place == Place::Running && !self.user_did && !self.ours && !self.busy() {
            events.push(Event::UserHibernates);
        }
        if self.place == Place::Hibernated {
            events.push(Event::UserWakes);
        }
        if self.managed {
            events.push(Event::LetGo);
        }
        match &self.mind {
            None => events.push(Event::Start),
            Some(mind) => {
                events.push(if mind.todo.is_empty() { Event::Look } else { Event::Act });
                if !mind.todo.is_empty() && self.failures < FAILURES {
                    events.push(Event::ActFails);
                }
                if self.crashes < CRASHES {
                    events.push(Event::Die);
                }
            }
        }
        events
    }

    /// The world after `event`, or what went wrong for good.
    fn after(&self, event: Event) -> Result<Self, String> {
        let mut next = self.clone();
        match event {
            Event::Send(at) => {
                next.requests[at] = Request::Sent;
                next.idle = false;
                if next.guarded {
                    next.held = true;
                } else if !next.has_tap() && next.by_user {
                    next.requests[at] = Request::Lost;
                } else if !next.has_tap() {
                    return Err("a packet for the sleeping machine left the host".into());
                } else {
                    next.owes = true;
                    if next.runs() {
                        next.requests[at] = Request::Taken;
                    }
                }
            }
            Event::Answer(at) => {
                next.requests[at] = Request::Answered;
                if next.attached {
                    next.owes = next.requests.contains(&Request::Taken);
                }
            }
            Event::HibernateTaken => {
                next.in_flight = InFlight::Nothing;
                if next.place == Place::Running {
                    next.place = Place::Falling;
                }
                next.hear();
            }
            Event::HibernateLost => {
                next.in_flight = InFlight::Nothing;
                next.hear();
            }
            Event::Pause => next.place = Place::Paused,
            Event::Rest => {
                next.place = Place::Hibernated;
                next.attached = false;
            }
            Event::CallOffHibernate => (next.place, next.by_user) = (Place::Running, false),
            Event::Rise => (next.place, next.by_user) = (Place::Running, false),
            Event::UserHibernates => (next.place, next.by_user, next.user_did) = (Place::Falling, true, true),
            Event::UserWakes => next.place = Place::Rising,
            Event::LetGo => next.managed = false,
            Event::CallOffWake => {
                next.place = Place::Hibernated;
                next.failures += 1;
            }
            Event::FallIdle => {
                next.idle = true;
                next.idles += 1;
            }
            Event::Look => {
                let facts = next.facts(next.mind.as_ref().unwrap());
                let mind = next.mind.as_mut().unwrap();
                mind.todo = decide(&facts).to_vec();
                mind.saw_rest = next.place == Place::Hibernated;
            }
            Event::Act => next.act()?,
            Event::ActFails => {
                next.failures += 1;
                next.mind.as_mut().unwrap().todo.clear();
            }
            Event::Die => {
                next.crashes += 1;
                next.mind = None;
            }
            Event::Start => next.mind = Some(Mind { todo: Vec::new(), answered: false, saw_rest: false }),
        }
        Ok(next)
    }

    fn hear(&mut self) {
        if let Some(mind) = &mut self.mind {
            mind.answered = true;
        }
    }

    fn act(&mut self) -> Result<(), String> {
        let act = self.mind.as_mut().unwrap().todo.remove(0);
        match act {
            Act::Record => self.ours = true,
            Act::Guard => self.guarded = true,
            Act::GuardLate => (self.guarded, self.held) = (true, true),
            Act::Hibernate => {
                if !(self.ours && self.guarded) {
                    return Err("told to hibernate before it was recorded and guarded".into());
                }
                self.in_flight = InFlight::Hibernate;
                self.mind.as_mut().unwrap().answered = false;
            }
            Act::Wake if !self.mind.as_ref().unwrap().saw_rest => {
                return Err(format!("told to wake while {:?}: it would be refused", self.place));
            }
            Act::Wake if !self.ours => return Err("woke a machine that is not ours".into()),
            Act::Wake if self.place == Place::Hibernated => self.place = Place::Rising,
            // Its user was quicker: refused, and looked at again.
            Act::Wake => self.mind.as_mut().unwrap().todo.clear(),
            Act::Attach => {
                if !self.has_tap() {
                    return Err("nothing to attach to".into());
                }
                self.attached = true;
            }
            Act::Release => {
                if !self.attached {
                    return Err("let go with nobody watching its tap".into());
                }
                (self.guarded, self.held) = (false, false);
            }
            Act::Forget => self.ours = false,
        }
        Ok(())
    }

    /// Goes on from here with nothing failing any more, everyone doing what is theirs to do.
    fn settle(&self, daemon_first: bool) -> Result<Self, String> {
        let mut world = self.clone();
        for _ in 0..60 {
            let mut order: Vec<Event> = world
                .events()
                .into_iter()
                .filter(|event| {
                    !matches!(
                        event,
                        Event::ActFails
                            | Event::Die
                            | Event::CallOffHibernate
                            | Event::CallOffWake
                            | Event::FallIdle
                            | Event::HibernateLost
                            | Event::UserHibernates
                            | Event::UserWakes
                            | Event::LetGo
                    ) && !matches!(event, Event::Send(at) if world.requests[*at] == Request::Unsent)
                })
                .collect();
            if daemon_first {
                order.reverse();
            }
            for event in order {
                if world.events().contains(&event) {
                    world = world.after(event)?;
                }
            }
        }
        Ok(world)
    }
}

struct Search {
    from: HashMap<World, Option<(World, Event)>>,
    wrong: Option<(World, String)>,
}

/// Visits every state that can be reached.
fn search(mut wrong_with: impl FnMut(&World) -> Option<String>) -> Search {
    let mut from = HashMap::from([(World::new(), None)]);
    let mut ahead = VecDeque::from([World::new()]);
    while let Some(world) = ahead.pop_front() {
        if let Some(why) = wrong_with(&world) {
            return Search { from, wrong: Some((world, why)) };
        }
        for event in world.events() {
            match world.after(event) {
                Ok(next) => {
                    if !from.contains_key(&next) {
                        from.insert(next.clone(), Some((world.clone(), event)));
                        ahead.push_back(next);
                    }
                }
                Err(why) => return Search { from, wrong: Some((world, format!("{why}, on {event:?}"))) },
            }
        }
    }
    Search { from, wrong: None }
}

impl Search {
    fn verdict(&self) -> Result<usize, String> {
        let Some((world, why)) = &self.wrong else { return Ok(self.from.len()) };
        let (mut path, mut at) = (Vec::new(), world);
        while let Some(Some((before, event))) = self.from.get(at) {
            path.push(format!("{event:?}"));
            at = before;
        }
        path.reverse();
        Err(format!("{why}\nafter {}\nin {world:?}", path.join(", ")))
    }
}

/// S1: whatever happened, once nothing fails any more every request that was sent is answered. On the way no packet
/// for a sleeping machine ever leaves the host.
#[test]
fn every_request_is_answered_in_the_end() {
    let found = search(|world| {
        for daemon_first in [false, true] {
            match world.settle(daemon_first) {
                Ok(end) if end.by_user => {}
                Ok(end) if end.requests.iter().all(|r| !matches!(r, Request::Sent | Request::Taken)) => {}
                Ok(end) => return Some(format!("a request is never answered: it ends in {end:?}")),
                Err(why) => return Some(format!("{why}, once nothing fails any more")),
            }
        }
        None
    });
    let states = found.verdict().unwrap_or_else(|why| panic!("{why}"));
    println!("{states} states");
}

/// S2: `act` refuses a wake after a look that did not show the machine resting, so that visiting everything is the
/// test.
#[test]
fn no_wake_is_sent_before_the_machine_rests() {
    let mut woken = 0;
    let found = search(|world| {
        woken += usize::from(world.place == Place::Rising);
        None
    });
    found.verdict().unwrap_or_else(|why| panic!("{why}"));
    assert!(woken > 0, "nothing was ever woken: this would hold of a daemon that does nothing");
}

/// It is let go for good once awake: neither guarded nor held for ours.
#[test]
fn a_machine_that_runs_is_let_go() {
    let found = search(|world| match world.settle(true) {
        Ok(end) if end.place == Place::Running && (end.guarded || end.ours) => Some(format!("left as {end:?}")),
        Ok(_) => None,
        Err(why) => Some(why),
    });
    found.verdict().unwrap_or_else(|why| panic!("{why}"));
}

#[test]
fn an_idle_machine_does_come_to_rest() {
    let mut rested = false;
    let found = search(|world| {
        rested |= world.place == Place::Hibernated && world.guarded && world.ours;
        // One its user hibernated is left alone.
        (world.by_user && world.ours).then(|| "took a machine from its user".into())
    });
    found.verdict().unwrap_or_else(|why| panic!("{why}"));
    assert!(rested);
}

/// S3: once Holdfast is to go, every machine it put to sleep wakes; and when nothing is recorded or guarded any more,
/// which is when it is taken away, none sleeps on its account.
#[test]
fn nothing_sleeps_on_once_it_is_to_go() {
    let mut gone_to_sleep = 0;
    let found = search(|world| {
        if world.managed || world.by_user {
            return None;
        }
        gone_to_sleep += usize::from(world.place == Place::Hibernated);
        if world.place != Place::Running && !world.ours && !world.guarded {
            return Some("it is taken away while the machine sleeps".into());
        }
        match world.settle(true) {
            Ok(end) if end.place == Place::Running && !end.ours && !end.guarded => None,
            Ok(end) => Some(format!("it is never let go: it ends in {end:?}")),
            Err(why) => Some(why),
        }
    });
    found.verdict().unwrap_or_else(|why| panic!("{why}"));
    assert!(gone_to_sleep > 0, "nothing slept when it was to go: this would hold of a daemon that does nothing");
}

/// Whoever stops a machine that rests has it stopped; until then it has no tap, and what comes for it would leave the
/// host.
#[test]
fn it_is_not_let_go_while_it_still_rests() {
    let facts = |phase, wanted| Facts {
        cluster: Cluster::At { phase, wanted },
        ours: true,
        unsettled: false,
        guarded: true,
        news: false,
        idle: false,
        managed: true,
    };
    assert_eq!(decide(&facts(Phase::Hibernated, Phase::Other)), []);
    assert_eq!(decide(&Facts { guarded: false, ..facts(Phase::Hibernated, Phase::Other) }), [Act::Guard]);
    assert_eq!(decide(&facts(Phase::Other, Phase::Other)), [Act::Release, Act::Forget]);
    // Found without its guard, what came is not known: should this wake fail, the next look has news to go by.
    let unguarded = Facts { guarded: false, ..facts(Phase::Hibernated, Phase::Hibernated) };
    assert_eq!(decide(&unguarded), [Act::GuardLate, Act::Wake]);
}
