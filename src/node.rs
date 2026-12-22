//! This worker: its packet program, its cluster's control API and the record, as the keeper of each machine sees them.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result, bail};
use tokio::io::unix::AsyncFd;
use tokio::sync::{Notify, Semaphore};
use tokio::time::timeout;
use tokio_stream::StreamExt;
use virtax::{Arrival, Client, Error, Machine, MachineId, Missing, Watch};

use crate::idle::{self, Awake, Load};
use crate::keeper::{World, keep};
use crate::life::{Act, Cluster, Facts, Phase};
use crate::links::Links;
use crate::plane::Plane;
use crate::record::Record;
use crate::report::{Report, Stage, State};

/// A machine with this label is managed: `holdfast=on`.
pub const LABEL: (&str, &str) = ("holdfast", "on");

/// The longest an answer of the control API is waited for.
const ANSWER: Duration = Duration::from_secs(5);
/// After this long an order to hibernate that got no answer is not going to take effect any more.
const ORDER_IS_SETTLED: Duration = Duration::from_secs(15);
/// The longest one machine's wake may keep the others waiting.
const WAKE: Duration = Duration::from_secs(30);
/// How often the cluster is asked which machines carry the label.
const LIST: Duration = Duration::from_secs(2);
/// How often a machine is looked at when nothing calls for it: one that rests is, when something arrives.
const LOOK: Duration = Duration::from_secs(1);
const LOOK_AT_REST: Duration = Duration::from_secs(5);

pub struct Node {
    client: Client,
    plane: Mutex<Plane>,
    record: Record,
    report: Report,
    /// One wake at a time.
    turn: Semaphore,
    waiting: Mutex<HashMap<Ipv4Addr, Arc<Notify>>>,
    kept: Mutex<HashMap<String, Keeper>>,
    /// The room in the pool that machines on their way to sleep will take.
    promised: Mutex<HashMap<String, u128>>,
    /// Every machine is to be let go.
    leaving: AtomicBool,
}

fn locked<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Node {
    /// Puts the packet program in place and connects to the control API that VIRTAX_API names.
    pub async fn open(record: impl Into<PathBuf>, status: impl Into<PathBuf>) -> Result<Arc<Self>> {
        let client = Client::from_env().await.context("the control API that VIRTAX_API names")?;
        let mut plane = Plane::open()?;
        let news = plane.news()?;
        let node = Arc::new(Self {
            client,
            plane: Mutex::new(plane),
            record: Record::open(record)?,
            report: Report::open(status)?,
            turn: Semaphore::new(1),
            waiting: Mutex::default(),
            kept: Mutex::default(),
            promised: Mutex::default(),
            leaving: AtomicBool::new(false),
        });
        let links = Links::open().context("the kernel's news of devices")?;
        let watching = Arc::clone(&node);
        std::thread::spawn(move || {
            while links.wait().is_ok() {
                if let Err(why) = locked(&watching.plane).attach() {
                    eprintln!("a tap is not watched: {why:#}");
                }
            }
        });
        tokio::spawn(Arc::clone(&node).hand_out(news));
        Ok(node)
    }

    /// Tells the keeper of each machine that something arrived for it.
    async fn hand_out(self: Arc<Self>, news: aya::maps::RingBuf<aya::maps::MapData>) -> Result<()> {
        // SAFETY: the ring owns its descriptor, gives the same one each time and lives inside until this ends.
        let mut news = unsafe { AsyncFd::register(news)? };
        loop {
            let mut ready = news.readable_mut().await?;
            while let Some(item) = ready.get_inner_mut().next() {
                if let Ok(octets) = <[u8; 4]>::try_from(&*item)
                    && let Some(keeper) = locked(&self.waiting).get(&Ipv4Addr::from(octets))
                {
                    keeper.notify_one();
                }
            }
            ready.clear_ready();
        }
    }

    /// Keeps every machine that carries the label, putting each to sleep once it was idle for `after`. Never returns.
    pub async fn run(self: &Arc<Self>, after: Duration) {
        let mut deaf = false;
        loop {
            match self.keep_all(after).await {
                Ok(()) => deaf = false,
                // Not to hear is not to hear that there are none.
                Err(why) if !deaf => {
                    deaf = true;
                    eprintln!("the cluster does not say which machines there are: {why:#}");
                }
                Err(_) => {}
            }
            if let Err(why) = locked(&self.plane).sweep() {
                eprintln!("closed connections are not swept: {why:#}");
            }
            tokio::time::sleep(LIST).await;
        }
    }

    /// Sees to it that each machine that carries the label or is in our hands has a keeper.
    async fn keep_all(self: &Arc<Self>, after: Duration) -> Result<()> {
        let machines = timeout(ANSWER, self.client.machines().list().into_future()).await.context("no answer")??;
        let guarded = locked(&self.plane).guarded()?;
        let recorded = self.record.all().context("the record cannot be read")?;
        let gone = recorded.iter().filter(|id| !machines.iter().any(|machine| machine.id.as_str() == *id));
        for id in gone {
            self.record.strike(id)?;
        }
        // Removed while nobody looked: there is nothing to guard.
        let mut theirs = Vec::new();
        for machine in &machines {
            theirs.extend(addresses(machine)?);
        }
        for address in guarded.iter().filter(|address| !theirs.contains(address)) {
            locked(&self.plane).leave(*address)?;
        }
        for machine in &machines {
            let id = machine.id.to_string();
            let managed = !self.leaving.load(Ordering::Relaxed)
                && machine.labels.get(LABEL.0).is_some_and(|value| value == LABEL.1);
            // What was put to sleep before its label went, or before this daemon came, is in our hands still. Should
            // the record be lost, the packet program knows it too.
            let ours = recorded.contains(&id) || addresses(machine)?.iter().any(|address| guarded.contains(address));
            let mut kept = locked(&self.kept);
            kept.retain(|_, one| !one.keeper.is_finished());
            if let Some(one) = kept.get(&id) {
                one.managed.store(managed, Ordering::Relaxed);
            } else if managed || ours {
                if ours && !recorded.contains(&id) {
                    eprintln!(
                        "{id} is not in the record, but its packets are kept: taken for one that was put to sleep"
                    );
                }
                let managed = Arc::new(AtomicBool::new(managed));
                match self.machine(machine, Rest::After(after), Arc::clone(&managed)) {
                    Ok(mut machine) => {
                        let look = machine.look();
                        let keeper = tokio::spawn(async move { keep(&mut machine).await });
                        kept.insert(id, Keeper { managed, look, keeper });
                    }
                    Err(why) => eprintln!("{id} is not kept yet: {why:#}"),
                }
            }
        }
        Ok(())
    }

    /// Puts no machine to sleep any more and wakes all that it put to sleep, for as long as one more wakes within
    /// `patience`.
    ///
    /// # Errors
    ///
    /// The machines that do not wake in time, each with why. They stay guarded: their connections hold.
    pub async fn let_go(self: &Arc<Self>, patience: Duration) -> Result<()> {
        self.leaving.store(true, Ordering::Relaxed);
        let (mut fewest, mut since) = (usize::MAX, Instant::now());
        loop {
            let asked = self.keep_all(Duration::MAX).await;
            locked(&self.kept).values().for_each(|one| one.look.notify_one());
            let left = self.record.all()?;
            if asked.is_ok() && left.is_empty() && locked(&self.plane).guarded()?.is_empty() {
                return Ok(());
            }
            if left.len() < fewest {
                (fewest, since) = (left.len(), Instant::now());
            }
            if since.elapsed() > patience {
                let states = self.report.states();
                let why =
                    |id: &String| states.get(id).map_or_else(|| "not woken yet".into(), |state| state.why.clone());
                let left = left.iter().map(|id| format!("{id} ({})", why(id))).collect::<Vec<_>>().join(", ");
                asked.with_context(|| format!("the control API does not answer; not known to be awake: {left}"))?;
                bail!("still asleep: {left}");
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    /// The machine `id` as its keeper sees it, by its id alone.
    pub async fn find(self: &Arc<Self>, id: &str, rest: Rest, managed: Arc<AtomicBool>) -> Result<Kept> {
        let machine = timeout(ANSWER, self.client.machines().get(id)).await.context("no answer")??;
        self.machine(&machine, rest, managed)
    }

    /// The machine `id` as its keeper sees it.
    fn machine(self: &Arc<Self>, machine: &Machine, rest: Rest, managed: Arc<AtomicBool>) -> Result<Kept> {
        let id = machine.id.clone();
        let addresses = addresses(machine)?;
        let changed = Arc::new(Notify::new());
        for address in &addresses {
            locked(&self.plane).manage(*address)?;
            locked(&self.waiting).insert(*address, Arc::clone(&changed));
        }
        let told = self.record.told(id.as_str())?;
        Ok(Kept {
            node: Arc::clone(self),
            id,
            name: machine.name.clone(),
            addresses,
            memory: machine.shape.memory.whole(),
            changed,
            rest,
            managed,
            told,
            late: 0,
            quiet: None,
            load: None,
            watch: None,
            stage: Stage::Awake,
            done: false,
        })
    }
}

fn addresses(machine: &Machine) -> Result<Vec<Ipv4Addr>> {
    let nets = machine.shape.nets().filter_map(|net| net.address.as_deref());
    nets.map(|one| one.parse().with_context(|| format!("{} has the address {one:?}", machine.id))).collect()
}

struct Keeper {
    managed: Arc<AtomicBool>,
    look: Arc<Notify>,
    keeper: tokio::task::JoinHandle<()>,
}

/// What makes a machine one that may sleep.
pub enum Rest {
    /// Nothing for this long.
    After(Duration),
    /// That it is said to: once for each time this is set.
    WhenTold(Arc<AtomicBool>),
}

/// One managed machine.
pub struct Kept {
    node: Arc<Node>,
    id: MachineId,
    name: String,
    addresses: Vec<Ipv4Addr>,
    memory: u128,
    changed: Arc<Notify>,
    rest: Rest,
    managed: Arc<AtomicBool>,
    /// When it was told to hibernate, until that was answered.
    told: Option<SystemTime>,
    /// `Plane::late` when it went to sleep.
    late: u64,
    /// Since when nothing kept it awake.
    quiet: Option<Instant>,
    load: Option<Load>,
    watch: Option<Watch>,
    stage: Stage,
    done: bool,
}

impl Kept {
    /// Wakes the keeper to look at the machine now.
    #[must_use]
    pub fn look(&self) -> Arc<Notify> {
        Arc::clone(&self.changed)
    }

    async fn cluster(&self) -> Cluster {
        let phase = |phase| match phase {
            virtax::Phase::Running => Phase::Running,
            virtax::Phase::Hibernated => Phase::Hibernated,
            _ => Phase::Other,
        };
        match timeout(ANSWER, self.node.client.machines().get(&self.id)).await {
            Ok(Ok(machine)) => Cluster::At { phase: phase(machine.phase), wanted: phase(machine.wanted) },
            Ok(Err(Error::Missing(Missing::NoSuchMachine { .. }))) => Cluster::Gone,
            _ => Cluster::Unreachable,
        }
    }

    fn plane(&self) -> MutexGuard<'_, Plane> {
        locked(&self.node.plane)
    }

    /// What the packet program knows of its addresses: whether it is guarded, and whether it has news.
    fn guard(&self, rests: bool) -> Result<(bool, bool)> {
        let mut plane = self.plane();
        let (mut guarded, mut news) = (!self.addresses.is_empty(), false);
        for address in &self.addresses {
            plane.manage(*address)?;
            let machine = plane.machine(*address)?;
            guarded &= machine.guarded != 0;
            // What it took and did not answer before it slept waits just the same.
            news |= machine.news != 0 || (rests && plane.owes(*address)?);
        }
        Ok((guarded, news))
    }

    /// What keeps it awake, if anything does.
    async fn awake(&mut self, after: Duration) -> Result<Option<Awake>> {
        let mut seen = Vec::new();
        for address in &self.addresses {
            seen.extend(self.plane().seen(*address)?);
        }
        if self.addresses.is_empty() {
            return Ok(Some(Awake::NoNet));
        }
        if let Some(why) = idle::by_traffic(&seen) {
            (self.quiet, self.load) = (None, None);
            return Ok(Some(why));
        }
        let why = match timeout(ANSWER, self.asked(&seen)).await {
            Ok(Ok(why)) => why,
            Ok(Err(why)) => Some(Awake::Silent(format!("{why:#}"))),
            Err(_) => Some(Awake::Silent("no answer".into())),
        };
        if why.is_some() {
            self.quiet = None;
            return Ok(why);
        }
        let left = after.saturating_sub(self.quiet.get_or_insert_with(Instant::now).elapsed());
        if !left.is_zero() {
            return Ok(Some(Awake::Lately(left)));
        }
        Ok((!self.fits().await?).then_some(Awake::NoRoom))
    }

    /// Whether the storage pool has room for its memory above what the cluster keeps back.
    async fn fits(&self) -> Result<bool> {
        let pool = timeout(ANSWER, self.node.client.pool()).await.context("no answer")??;
        let free: u128 = pool.volumes.iter().map(|one| one.size.whole().saturating_sub(one.used.whole())).sum();
        // What others on their way to sleep are about to take is taken: they may have asked at the same moment.
        let mut promised = locked(&self.node.promised);
        promised.remove(self.id.as_str());
        let fits = free >= pool.reserve.whole() + self.memory + promised.values().sum::<u128>();
        if fits {
            promised.insert(self.id.to_string(), self.memory);
        }
        Ok(fits)
    }

    /// What the machine itself says that keeps it awake.
    async fn asked(&mut self, seen: &[idle::Seen]) -> Result<Option<Awake>> {
        // Those of its first process: what answers has no /proc/net of its own to follow.
        let (stat, four, six) =
            tokio::try_join!(self.file("/proc/stat"), self.file("/proc/1/net/tcp"), self.file("/proc/1/net/tcp6"))?;
        let four = four.context("it has no table of its connections")?;
        let mut sockets = idle::sockets(&four).map_err(anyhow::Error::msg)?;
        // A kernel without IPv6 has none of these.
        if let Some(six) = six {
            sockets.extend(idle::sockets(&six).map_err(anyhow::Error::msg)?);
        }
        let stat = stat.context("it has no times of its processors")?;
        let load = Load::read(&stat).map_err(anyhow::Error::msg)?;
        let busy = self.load.replace(load).map_or(0, |before| load.since(before));
        Ok(idle::by_sockets(&sockets, seen).or_else(|| (busy > idle::BUSY).then_some(Awake::Busy(busy))))
    }

    /// What stands in a file of the machine; nothing when there is no such file.
    async fn file(&self, path: &str) -> Result<Option<String>> {
        let mut read = match self.node.client.machine(&self.id).fs().read(path, None, None).await {
            Err(Error::Missing(Missing::NotFound { .. })) => return Ok(None),
            read => read?,
        };
        let mut bytes = Vec::new();
        while let Some(part) = read.next().await {
            match part {
                Ok(virtax::Read::Chunk(more)) => bytes.extend_from_slice(&more),
                Ok(virtax::Read::End { .. }) => return Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
                Ok(_) => {}
                Err(Error::Missing(Missing::NotFound { .. })) => return Ok(None),
                Err(error) => return Err(error).context(path.to_owned()),
            }
        }
        bail!("{path} was cut short")
    }

    async fn hibernate(&mut self) -> Result<()> {
        if let Rest::WhenTold(told) = &self.rest {
            told.store(false, Ordering::Relaxed);
        }
        (self.quiet, self.load) = (None, None);
        // Followed from before the order, so that its end is not missed.
        self.watch = Some(self.node.client.machine(&self.id).watch());
        match timeout(ANSWER, self.node.client.machine(&self.id).hibernate().into_future()).await {
            Ok(Ok(_)) => self.settled(),
            Ok(Err(refused)) if refused.class().is_some_and(|class| class != virtax::Class::Unavailable) => {
                self.settled()?;
                Err(refused.into())
            }
            Ok(Err(unknown)) => Err(unknown.into()),
            Err(_) => bail!("no answer within {ANSWER:?}"),
        }
    }

    /// The order to hibernate took effect, or never will.
    fn settled(&mut self) -> Result<()> {
        self.told = None;
        self.node.record.settle(self.id.as_str())
    }

    async fn wake(&self) -> Result<()> {
        let _turn = self.node.turn.acquire().await?;
        match timeout(WAKE, self.node.client.machine(&self.id).wake().wait()).await {
            Ok(Ok(Arrival::Arrived(_) | Arrival::Overtaken(_))) => Ok(()),
            Ok(Ok(Arrival::CalledOff { why, .. })) => bail!("{why}"),
            Ok(Err(refused)) => Err(refused.into()),
            Err(_) => bail!("not awake within {WAKE:?}"),
        }
    }

    fn tell(&mut self, stage: Stage, why: String, news: bool) {
        self.stage = stage;
        let (mut slept, mut answered, mut held) = (0, 0, 0);
        for address in &self.addresses {
            let machine = self.plane().machine(*address).unwrap_or_default();
            slept = slept.max(machine.slept);
            answered += machine.answered;
            held += machine.held;
        }
        let state = State { name: self.name.clone(), stage, why, slept, answered, held };
        self.node.report.tell(self.id.as_str(), state, news);
    }

    /// Its stage and why, from what was found.
    fn show(&mut self, facts: &Facts, awake: Option<&Awake>) {
        let Cluster::At { phase, wanted } = facts.cluster else { return };
        let (stage, why) = match (phase, wanted) {
            _ if !facts.ours && phase != Phase::Running => (Stage::Asleep, "put away by its user: left alone".into()),
            // It runs again, and is let go in a moment.
            (Phase::Running, Phase::Running) if facts.ours && self.stage == Stage::Waking => return,
            (Phase::Running, Phase::Running) if facts.ours => (Stage::FallingAsleep, "told to hibernate".into()),
            (Phase::Running, Phase::Hibernated) => (Stage::FallingAsleep, "being put away".into()),
            (Phase::Hibernated, Phase::Hibernated) if !facts.news && facts.managed => {
                (Stage::Asleep, "nothing to do".into())
            }
            // A wake that failed says why itself.
            (Phase::Hibernated, _) if self.stage == Stage::Waking => return,
            (Phase::Hibernated, _) if facts.news => (Stage::Waking, "something arrived for it".into()),
            (Phase::Hibernated, _) => (Stage::Waking, "it is to be awake".into()),
            _ => (Stage::Awake, awake.map_or_else(|| "idle".into(), ToString::to_string)),
        };
        self.tell(stage, why, false);
    }
}

impl World for Kept {
    async fn facts(&mut self) -> Facts {
        let cluster = self.cluster().await;
        let rests = matches!(cluster, Cluster::At { phase: Phase::Hibernated, .. });
        let managed = self.managed.load(Ordering::Relaxed);
        if matches!(cluster, Cluster::At { wanted: Phase::Hibernated, .. }) {
            self.told = None;
        }
        let known = self.guard(rests).and_then(|guard| Ok((guard, self.node.record.told(self.id.as_str())?.is_some())));
        let ((guarded, news), recorded) = match known {
            Ok(known) => known,
            // Not to know is to change nothing.
            Err(why) => {
                eprintln!("{}: {why:#}", self.id);
                return Facts {
                    cluster: Cluster::Unreachable,
                    ours: true,
                    unsettled: true,
                    guarded: true,
                    news: false,
                    idle: false,
                    managed: true,
                };
            }
        };
        let ours = recorded || guarded;
        let unsettled = self.told.is_some_and(|told| told.elapsed().unwrap_or_default() < ORDER_IS_SETTLED);
        let runs = cluster == Cluster::At { phase: Phase::Running, wanted: Phase::Running };
        if rests || (runs && !ours) {
            locked(&self.node.promised).remove(self.id.as_str());
        } else if matches!(cluster, Cluster::At { phase: Phase::Running, wanted: Phase::Hibernated }) {
            // Also when it was told to by a daemon before this one, or by its user.
            locked(&self.node.promised).insert(self.id.to_string(), self.memory);
        }
        let awake = match &self.rest {
            _ if !runs || ours || guarded || !managed => None,
            Rest::WhenTold(told) => (!told.load(Ordering::Relaxed)).then_some(Awake::Lately(Duration::ZERO)),
            Rest::After(after) => {
                let after = *after;
                self.awake(after).await.unwrap_or_else(|why| Some(Awake::Silent(format!("{why:#}"))))
            }
        };
        // Asked again: its label may have gone while it was looked at.
        let may_sleep = managed && self.managed.load(Ordering::Relaxed) && !self.node.leaving.load(Ordering::Relaxed);
        let idle = runs && awake.is_none();
        let facts = Facts { cluster, ours, unsettled, guarded, news, idle, managed: may_sleep };
        self.show(&facts, awake.as_ref());
        self.done = cluster == Cluster::Gone && !ours && !guarded
            || !managed && !ours && !guarded && cluster != Cluster::Unreachable;
        facts
    }

    async fn act(&mut self, act: Act) -> Result<()> {
        match act {
            Act::Record => {
                self.told = Some(SystemTime::now());
                self.node.record.add(self.id.as_str())?;
            }
            Act::Guard | Act::GuardLate => {
                let mut plane = self.plane();
                let late = plane.late();
                for address in &self.addresses {
                    plane.guard(*address, act == Act::GuardLate)?;
                }
                drop(plane);
                self.late = late;
            }
            Act::Hibernate => self.hibernate().await?,
            Act::Wake => self.wake().await?,
            Act::Attach => self.plane().attach()?,
            Act::Release => {
                let mut plane = self.plane();
                for address in &self.addresses {
                    if plane.late() != self.late {
                        plane.forget_connections(*address)?;
                    }
                    plane.release(*address)?;
                }
                drop(plane);
                self.watch = None;
            }
            Act::Forget => {
                self.node.record.strike(self.id.as_str())?;
                self.told = None;
            }
        }
        Ok(())
    }

    async fn changed(&mut self) {
        let look = if self.stage == Stage::Asleep { LOOK_AT_REST } else { LOOK };
        let mut watch = self.watch.take();
        let moved = async {
            if let Some(watch) = &mut watch
                && watch.next().await.is_some_and(|now| now.is_ok())
            {
                return;
            }
            // When it ends, looking now and then does.
            std::future::pending().await
        };
        tokio::select! {
            () = self.changed.notified() => {}
            () = moved => {}
            () = tokio::time::sleep(look) => {}
        }
        self.watch = watch;
    }

    fn done(&self) -> bool {
        self.done
    }

    fn failed(&mut self, act: Act, why: &anyhow::Error) {
        let (stage, what) = match act {
            Act::Wake => (Stage::Waking, "it cannot be woken"),
            _ => (self.stage, "it cannot be put to sleep"),
        };
        self.tell(stage, format!("{what}: {why:#}"), true);
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        for address in &self.addresses {
            locked(&self.node.waiting).remove(address);
            if self.done
                && let Err(why) = self.plane().leave(*address)
            {
                eprintln!("{}: {why:#}", self.id);
            }
        }
        locked(&self.node.promised).remove(self.id.as_str());
        self.node.report.forget(self.id.as_str());
    }
}
