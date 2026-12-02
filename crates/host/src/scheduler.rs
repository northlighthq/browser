//! Instances, their inboxes and the worker threads that run them
//! (`docs/plugins/process-model.md`, section 4).
//!
//! The socket thread hands every `load`, `deliver` and `unload` to the [`Scheduler`];
//! worker threads take one job at a time. An instance runs on one worker at a time, and
//! each job runs to completion, because no host function blocks. Jobs of one instance
//! run in the order they arrived; instances take turns, one job each.
//!
//! The workers exist before the sandbox's filter, which allows no new thread, so the
//! host starts [`Runtime::WORKERS`] of them (at most [`MAX_WORKERS`]) before it knows how
//! many `init` asks for; the ones not asked for stay parked for the life of the process.
//!
//! The scheduler does not know the runtime: it runs anything that implements
//! [`Runtime`], so a host for another engine can reuse it with the same sandbox and
//! protocol loop.

use ipc::delivery::{Delivery, DeliveryKind, Start};
use ipc::limits::MAX_WORKERS;
use ipc::messages::{HostLimits, Running};
use ipc::{InstanceId, codec};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Barrier, Condvar, Mutex, MutexGuard};
use std::time::Instant;

/// What `load` asks for.
#[derive(Debug)]
pub struct Load {
    /// The module's bytes, as the browser read them from the verified package.
    pub module: Vec<u8>,
    /// The instance's linear memory limit.
    pub memory_bytes: usize,
    /// Fuel per invocation.
    pub fuel: u64,
    /// What the guest's `nl_start` receives.
    pub start: Start,
}

/// A plugin runtime: creates instances and runs deliveries. Each call appends the
/// encoded frames it has for the browser to `out` (requests, logs, `loaded`,
/// `load_failed`, `trap`, `usage`), which the worker sends once the call returns.
pub trait Runtime: Send + Sync + 'static {
    type Instance: Send + 'static;

    /// The worker threads the host starts before the filter, at most [`MAX_WORKERS`].
    const WORKERS: usize = MAX_WORKERS;

    /// Called with `init`'s limits and fuel hint before any load. `Err` is a protocol
    /// violation: limits this runtime does not run under.
    fn init(&self, _limits: &HostLimits, _fuel_per_ms_hint: u64) -> Result<(), String> {
        Ok(())
    }

    /// Creates the instance and calls the guest's start. `None` when it was not created
    /// (`out` then holds the `load_failed`).
    fn load(&self, instance: InstanceId, load: Load, out: &mut Vec<u8>) -> Option<Self::Instance>;

    /// Runs one delivery. `Err` is a protocol violation by the browser (an answer to a
    /// call that is not outstanding): the host exits.
    fn deliver(
        &self,
        instance: &mut Self::Instance,
        delivery: Delivery,
        attachment: Option<Vec<u8>>,
        out: &mut Vec<u8>,
    ) -> Result<(), String>;
}

/// Where frames for the browser go: the socket, written whole under one lock so that
/// the frames of different threads never interleave.
pub trait Outbox: Send + Sync + 'static {
    fn write(&self, frames: &[u8]) -> Result<(), String>;
}

enum Job {
    Load(Load),
    Deliver(Delivery, Option<Vec<u8>>),
}

struct Slot<I> {
    /// `None` while a worker runs the instance, and before its load ran.
    instance: Option<I>,
    jobs: VecDeque<Job>,
    /// In the ready queue or running.
    scheduled: bool,
    /// Unloaded while a worker ran it: dropped when the worker is done.
    unloaded: bool,
}

struct Config {
    inbox: usize,
    workers: usize,
    max_instances: Option<usize>,
}

struct State<I> {
    config: Option<Config>,
    slots: HashMap<InstanceId, Slot<I>>,
    /// Every instance id ever loaded: ids are never reused while the browser runs.
    seen: HashSet<InstanceId>,
    /// Instances whose load failed and that the browser has not unloaded yet. Deliveries
    /// the browser sent before it learnt of the failure are dropped, not violations.
    failed: HashSet<InstanceId>,
    ready: VecDeque<InstanceId>,
    /// Per worker: the instance it runs, since when.
    running: Vec<Option<(InstanceId, Instant)>>,
}

struct Shared<R: Runtime, O: Outbox> {
    state: Mutex<State<R::Instance>>,
    work: Condvar,
    /// Never notified: workers that `init` did not ask for wait here for good.
    parked: Condvar,
    runtime: R,
    outbox: O,
}

/// What a delivery became.
#[derive(Debug, PartialEq, Eq)]
pub enum Queued {
    /// In the instance's inbox; a worker runs it.
    Queued,
    /// The inbox was full; the delivery was dropped and the browser must be told.
    Busy(DeliveryKind),
    /// The instance's load failed; the browser already knows.
    Dropped,
}

/// The worker threads and the instances they run: one job of an instance at a time, in
/// the order the browser sent them, on whichever worker is free.
pub struct Scheduler<R: Runtime, O: Outbox> {
    shared: Arc<Shared<R, O>>,
}

/// Ends the host from a worker: the browser broke the protocol, the socket broke, or the
/// host has a bug. Like any other host exit, the browser sees the socket close.
fn fatal(message: &str) -> ! {
    eprintln!("error: {message}");
    std::process::exit(1)
}

impl<R: Runtime, O: Outbox> Scheduler<R, O> {
    /// Starts [`Runtime::WORKERS`] worker threads and returns once each has started and
    /// allocated, so that nothing about starting them is left for after the filter.
    pub fn start(runtime: R, outbox: O) -> Result<Self, String> {
        let threads = R::WORKERS.min(MAX_WORKERS);
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                config: None,
                slots: HashMap::new(),
                seen: HashSet::new(),
                failed: HashSet::new(),
                ready: VecDeque::new(),
                running: vec![None; threads],
            }),
            work: Condvar::new(),
            parked: Condvar::new(),
            runtime,
            outbox,
        });
        let started = Arc::new(Barrier::new(threads + 1));
        for index in 0..threads {
            let shared = Arc::clone(&shared);
            let started = Arc::clone(&started);
            std::thread::Builder::new()
                .name(format!("worker-{index}"))
                .spawn(move || {
                    // A thread's first allocation sets up its malloc cache, and its
                    // first hash map draws its hash seeds through glibc's getrandom
                    // (with calls the filter refuses): both happen here, before it.
                    drop(std::hint::black_box(vec![0u8; 64]));
                    std::hint::black_box(std::collections::hash_map::RandomState::new());
                    started.wait();
                    work(&shared, index);
                })
                .map_err(|e| format!("cannot start worker {index}: {e}"))?;
        }
        started.wait();
        Ok(Self { shared })
    }

    fn lock(&self) -> Result<MutexGuard<'_, State<R::Instance>>, String> {
        self.shared
            .state
            .lock()
            .map_err(|_| "a worker failed while holding the scheduler".to_string())
    }

    /// The runtime the workers run.
    pub fn runtime(&self) -> &R {
        &self.shared.runtime
    }

    /// `init`: how many workers run, how deep each inbox is, how many instances the host
    /// may ever load. The decoder already checked the ranges.
    pub fn configure(&self, limits: &HostLimits) -> Result<(), String> {
        let mut state = self.lock()?;
        let threads = state.running.len();
        state.config = Some(Config {
            inbox: limits.inbox as usize,
            workers: (limits.workers as usize).min(threads),
            max_instances: limits.max_instances.map(|n| n as usize),
        });
        drop(state);
        self.shared.work.notify_all();
        Ok(())
    }

    /// `load`. `Err` is a protocol violation: an id loaded before, or a load beyond
    /// `max_instances` (a dedicated host runs one instance, ever).
    pub fn load(&self, instance: InstanceId, load: Load) -> Result<(), String> {
        let mut state = self.lock()?;
        let max = state.config.as_ref().and_then(|c| c.max_instances);
        if max.is_some_and(|max| state.seen.len() >= max) {
            return Err(format!(
                "load of instance {instance} in a host limited to {} instance",
                max.unwrap_or_default()
            ));
        }
        if !state.seen.insert(instance) {
            return Err(format!("instance {instance} was loaded before"));
        }
        state.slots.insert(
            instance,
            Slot {
                instance: None,
                jobs: VecDeque::from([Job::Load(load)]),
                scheduled: true,
                unloaded: false,
            },
        );
        state.ready.push_back(instance);
        drop(state);
        self.shared.work.notify_one();
        Ok(())
    }

    /// `deliver`. `Err` is a protocol violation: the instance is not loaded here.
    pub fn deliver(
        &self,
        instance: InstanceId,
        delivery: Delivery,
        attachment: Option<Vec<u8>>,
    ) -> Result<Queued, String> {
        let mut state = self.lock()?;
        if state.failed.contains(&instance) {
            return Ok(Queued::Dropped);
        }
        let inbox = state.config.as_ref().map_or(0, |c| c.inbox);
        let Some(slot) = state.slots.get_mut(&instance).filter(|s| !s.unloaded) else {
            return Err(format!(
                "delivery for instance {instance}, which is not loaded"
            ));
        };
        if slot.jobs.len() >= inbox {
            return Ok(Queued::Busy(delivery.kind()));
        }
        slot.jobs.push_back(Job::Deliver(delivery, attachment));
        if !slot.scheduled {
            slot.scheduled = true;
            state.ready.push_back(instance);
            drop(state);
            self.shared.work.notify_one();
        }
        Ok(Queued::Queued)
    }

    /// `unload`: drops the instance and its queued jobs; no guest code runs. An
    /// instance a worker is running is dropped when the invocation ends. `Err` is a
    /// protocol violation: the instance is not loaded here.
    pub fn unload(&self, instance: InstanceId) -> Result<(), String> {
        let mut state = self.lock()?;
        if state.failed.remove(&instance) {
            return Ok(());
        }
        let running = state
            .running
            .iter()
            .flatten()
            .any(|(id, _)| *id == instance);
        let Some(slot) = state.slots.get_mut(&instance).filter(|s| !s.unloaded) else {
            return Err(format!(
                "unload of instance {instance}, which is not loaded"
            ));
        };
        slot.jobs.clear();
        if running {
            slot.unloaded = true;
            return Ok(());
        }
        // Dropped after the lock is released; a queued entry in `ready` finds no slot.
        let slot = state.slots.remove(&instance);
        drop(state);
        drop(slot);
        Ok(())
    }

    /// For `pong`: per worker that `init` asked for, the instance it runs and for how
    /// many milliseconds.
    pub fn running(&self, now: Instant) -> Result<Vec<Option<Running>>, String> {
        let state = self.lock()?;
        let workers = state.config.as_ref().map_or(0, |c| c.workers);
        Ok(state
            .running
            .iter()
            .take(workers)
            .map(|entry| {
                entry.map(|(instance, since)| Running {
                    instance,
                    ms: u64::try_from(now.saturating_duration_since(since).as_millis())
                        .unwrap_or(u64::MAX)
                        .min(ipc::json::MAX_SAFE_INTEGER),
                })
            })
            .collect())
    }
}

/// A worker's life: wait for an instance with a job, run the job, put it back.
fn work<R: Runtime, O: Outbox>(shared: &Shared<R, O>, index: usize) {
    let lock = || {
        shared
            .state
            .lock()
            .unwrap_or_else(|_| fatal("a worker failed while holding the scheduler"))
    };
    let mut state = lock();
    loop {
        match state.config.as_ref().map(|c| c.workers) {
            Some(workers) if index >= workers => loop {
                state = shared
                    .parked
                    .wait(state)
                    .unwrap_or_else(|_| fatal("a worker failed while holding the scheduler"));
            },
            Some(_) => {}
            None => {
                state = wait(shared, state);
                continue;
            }
        }
        let Some(id) = state.ready.pop_front() else {
            state = wait(shared, state);
            continue;
        };
        let Some(slot) = state.slots.get_mut(&id) else {
            // Unloaded while it waited.
            continue;
        };
        let Some(job) = slot.jobs.pop_front() else {
            slot.scheduled = false;
            continue;
        };
        let instance = slot.instance.take();
        state.running[index] = Some((id, Instant::now()));
        drop(state);

        let mut out = Vec::new();
        let instance = match (job, instance) {
            (Job::Load(load), _) => shared.runtime.load(id, load, &mut out),
            (Job::Deliver(delivery, attachment), Some(mut instance)) => {
                if let Err(e) =
                    shared
                        .runtime
                        .deliver(&mut instance, delivery, attachment, &mut out)
                {
                    fatal(&format!("protocol violation: {e}"));
                }
                Some(instance)
            }
            // A slot starts with its load, and a failed load removes the slot.
            (Job::Deliver(..), None) => fatal(&format!(
                "instance {id} has a delivery before its instance exists"
            )),
        };
        if let Err(e) = shared.outbox.write(&out) {
            fatal(&e);
        }

        state = lock();
        state.running[index] = None;
        let st = &mut *state;
        let unloaded = st.slots.get(&id).is_none_or(|slot| slot.unloaded);
        let dropped = match (st.slots.get_mut(&id), instance) {
            (Some(slot), Some(instance)) if !unloaded => {
                slot.instance = Some(instance);
                if slot.jobs.is_empty() {
                    slot.scheduled = false;
                } else {
                    st.ready.push_back(id);
                    shared.work.notify_one();
                }
                None
            }
            (_, instance) => {
                if !unloaded {
                    // The load failed and the browser has `load_failed`; what it queued
                    // since is dropped, and so is what it still sends.
                    st.failed.insert(id);
                }
                Some((st.slots.remove(&id), instance))
            }
        };
        if dropped.is_some() {
            // Freed without holding the lock: an instance can own megabytes.
            drop(state);
            drop(dropped);
            state = lock();
        }
    }
}

fn wait<'a, R: Runtime, O: Outbox>(
    shared: &'a Shared<R, O>,
    state: MutexGuard<'a, State<R::Instance>>,
) -> MutexGuard<'a, State<R::Instance>> {
    shared
        .work
        .wait(state)
        .unwrap_or_else(|_| fatal("a worker failed while holding the scheduler"))
}

/// Encodes a message the host builds itself; such a message always follows the rules.
pub fn frames(message: &ipc::messages::HostMessage) -> Result<Vec<u8>, String> {
    codec::encode(message, None).map_err(|e| format!("cannot send {}: {e}", message.kind().name()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ipc::codec::Decoder;
    use ipc::messages::HostMessage;
    use std::sync::mpsc;
    use std::time::Duration;

    /// A runtime whose deliveries wait for the test's go-ahead, and which reports each
    /// job it ran as a `log` naming the instance and the job.
    struct Fake {
        gate: Mutex<mpsc::Receiver<()>>,
        gated: bool,
    }

    impl Runtime for Fake {
        type Instance = InstanceId;

        fn load(&self, instance: InstanceId, load: Load, out: &mut Vec<u8>) -> Option<InstanceId> {
            let text = format!("load {}", load.fuel);
            out.extend(note(instance, &text));
            // Fuel 0 stands for a failed load in these tests.
            (load.fuel != 0).then_some(instance)
        }

        fn deliver(
            &self,
            instance: &mut InstanceId,
            delivery: Delivery,
            _: Option<Vec<u8>>,
            out: &mut Vec<u8>,
        ) -> Result<(), String> {
            if self.gated {
                let _ = self
                    .gate
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(10));
            }
            out.extend(note(*instance, delivery.kind().name()));
            Ok(())
        }
    }

    fn note(instance: InstanceId, text: &str) -> Vec<u8> {
        frames(&HostMessage::Log {
            instance,
            level: ipc::messages::LogLevel::Info,
            text: ipc::text::Text::truncated(text),
        })
        .unwrap()
    }

    struct Sink(mpsc::Sender<Vec<u8>>);

    impl Outbox for Sink {
        fn write(&self, frames: &[u8]) -> Result<(), String> {
            // A worker can still be finishing a job after its test returned and dropped
            // the receiver; failing then would end the whole test process.
            let _ = self.0.send(frames.to_vec());
            Ok(())
        }
    }

    struct Harness {
        scheduler: Scheduler<Fake, Sink>,
        go: mpsc::Sender<()>,
        sent: mpsc::Receiver<Vec<u8>>,
    }

    fn harness(workers: u32, inbox: u32, max_instances: Option<u32>, gated: bool) -> Harness {
        let (go, gate) = mpsc::channel();
        let (sink, sent) = mpsc::channel();
        let scheduler = Scheduler::start(
            Fake {
                gate: Mutex::new(gate),
                gated,
            },
            Sink(sink),
        )
        .unwrap();
        scheduler
            .configure(&HostLimits {
                inbox,
                workers,
                max_instances,
            })
            .unwrap();
        Harness {
            scheduler,
            go,
            sent,
        }
    }

    fn load(fuel: u64) -> Load {
        Load {
            module: Vec::new(),
            memory_bytes: 1 << 20,
            fuel,
            start: serde_json::from_str(
                r#"{"api":1,"granted":[],"config":{},"widgets":[],"theme":"light","reduced_motion":false,"locale":"en","reason":"event"}"#,
            )
            .unwrap(),
        }
    }

    fn timer() -> Delivery {
        serde_json::from_str(r#"{"d":"timer","timer":"tick"}"#).unwrap()
    }

    fn next(h: &Harness) -> String {
        let bytes = h.sent.recv_timeout(Duration::from_secs(10)).unwrap();
        let mut decoder = Decoder::<HostMessage>::new();
        let (_, decoded) = decoder.feed(&bytes).unwrap();
        match decoded.unwrap().message {
            HostMessage::Log { instance, text, .. } => format!("{instance} {}", text.as_str()),
            other => panic!("{other:?}"),
        }
    }

    fn wait_until(h: &Harness, f: impl Fn(&[Option<Running>]) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !f(&h.scheduler.running(Instant::now()).unwrap()) {
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn jobs_of_one_instance_run_in_order() {
        let h = harness(2, 8, None, false);
        h.scheduler.load(1, load(5)).unwrap();
        for _ in 0..3 {
            assert_eq!(h.scheduler.deliver(1, timer(), None), Ok(Queued::Queued));
        }
        assert_eq!(next(&h), "1 load 5");
        for _ in 0..3 {
            assert_eq!(next(&h), "1 timer");
        }
    }

    #[test]
    fn a_full_inbox_answers_busy_and_drops_the_delivery() {
        let h = harness(1, 2, None, true);
        h.scheduler.load(1, load(5)).unwrap();
        assert_eq!(next(&h), "1 load 5");
        // The load's log is written before its worker is free again.
        wait_until(&h, |r| r[0].is_none());
        // The first delivery is taken by the worker and waits there.
        assert_eq!(h.scheduler.deliver(1, timer(), None), Ok(Queued::Queued));
        wait_until(&h, |r| r[0].is_some());
        assert_eq!(h.scheduler.deliver(1, timer(), None), Ok(Queued::Queued));
        assert_eq!(h.scheduler.deliver(1, timer(), None), Ok(Queued::Queued));
        assert_eq!(
            h.scheduler.deliver(1, timer(), None),
            Ok(Queued::Busy(DeliveryKind::Timer))
        );
        for _ in 0..3 {
            h.go.send(()).unwrap();
            assert_eq!(next(&h), "1 timer");
        }
        assert!(h.sent.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn two_workers_run_two_instances_at_once_but_one_instance_on_one_worker() {
        let h = harness(2, 8, None, true);
        h.scheduler.load(1, load(5)).unwrap();
        h.scheduler.load(2, load(5)).unwrap();
        let mut loads = vec![next(&h), next(&h)];
        loads.sort();
        assert_eq!(loads, ["1 load 5", "2 load 5"]);
        h.scheduler.deliver(1, timer(), None).unwrap();
        h.scheduler.deliver(1, timer(), None).unwrap();
        h.scheduler.deliver(2, timer(), None).unwrap();
        wait_until(&h, |r| r.iter().all(Option::is_some));
        let running = h.scheduler.running(Instant::now()).unwrap();
        let mut ids: Vec<_> = running.iter().flatten().map(|r| r.instance).collect();
        ids.sort();
        assert_eq!(ids, [1, 2]);
        for _ in 0..3 {
            h.go.send(()).unwrap();
        }
        let mut done: Vec<_> = (0..3).map(|_| next(&h)).collect();
        done.sort();
        assert_eq!(done, ["1 timer", "1 timer", "2 timer"]);
    }

    #[test]
    fn a_dedicated_host_reports_one_worker_and_refuses_a_second_load() {
        let h = harness(1, 8, Some(1), false);
        assert_eq!(h.scheduler.running(Instant::now()).unwrap().len(), 1);
        h.scheduler.load(1, load(5)).unwrap();
        assert!(h.scheduler.load(2, load(5)).is_err());
        h.scheduler.unload(1).unwrap();
        // Not even after the first was unloaded.
        assert!(h.scheduler.load(3, load(5)).is_err());
    }

    #[test]
    fn ids_are_never_reused_and_unknown_instances_are_violations() {
        let h = harness(2, 8, None, false);
        assert!(h.scheduler.deliver(1, timer(), None).is_err());
        assert!(h.scheduler.unload(1).is_err());
        h.scheduler.load(1, load(5)).unwrap();
        assert_eq!(next(&h), "1 load 5");
        assert!(h.scheduler.load(1, load(5)).is_err());
        h.scheduler.unload(1).unwrap();
        assert!(h.scheduler.unload(1).is_err());
        assert!(h.scheduler.deliver(1, timer(), None).is_err());
        assert!(h.scheduler.load(1, load(5)).is_err());
    }

    #[test]
    fn deliveries_for_a_failed_load_are_dropped_until_the_browser_unloads_it() {
        let h = harness(1, 8, None, false);
        h.scheduler.load(4, load(0)).unwrap();
        assert_eq!(next(&h), "4 load 0");
        // The worker marks the failure after sending; wait for it.
        let deadline = Instant::now() + Duration::from_secs(10);
        while h.scheduler.deliver(4, timer(), None) != Ok(Queued::Dropped) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        h.scheduler.unload(4).unwrap();
        assert!(h.scheduler.deliver(4, timer(), None).is_err());
    }

    #[test]
    fn an_instance_unloaded_while_running_is_dropped_after_its_invocation() {
        let h = harness(1, 8, None, true);
        h.scheduler.load(1, load(5)).unwrap();
        assert_eq!(next(&h), "1 load 5");
        // The load's log is written before its worker is free again: wait for that, or
        // the next wait could see the load still running instead of the first timer.
        wait_until(&h, |r| r[0].is_none());
        h.scheduler.deliver(1, timer(), None).unwrap();
        h.scheduler.deliver(1, timer(), None).unwrap();
        wait_until(&h, |r| r[0].is_some());
        h.scheduler.unload(1).unwrap();
        assert!(h.scheduler.deliver(1, timer(), None).is_err());
        h.go.send(()).unwrap();
        assert_eq!(next(&h), "1 timer");
        // The second, queued delivery never runs.
        h.go.send(()).unwrap();
        assert!(h.sent.recv_timeout(Duration::from_millis(200)).is_err());
        wait_until(&h, |r| r[0].is_none());
    }
}
