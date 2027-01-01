/*
 * watch-tower
 * Copyright (C) 2027 Chris Tisdale
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with this program.  If not, see <http://www.gnu.org/licenses/>.
 */

//! The reads of each log: how many may run at once, the thread each runs on,
//! and giving one up.
//!
//! A network share that has gone away can block a read for minutes, or for
//! good. Each read therefore has a thread of its own, which does nothing else,
//! so that a blocked one can be cancelled without touching another. The slots
//! are a log's own, whichever tabs show it, and a slot is free again only when
//! its read has really returned.

use crate::error_field;
use async_channel::{Receiver, Sender};
use std::collections::HashMap;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, Weak, mpsc};
use std::thread::{Builder, JoinHandle};
use std::time::{Duration, Instant};
use tracing::{debug, warn};
use watch_tower_platform::blocked_io::{CAN_CANCEL_BLOCKED_IO, cancel_blocked_io};

/// How long a read may go without reading anything.
pub const STALLED_AFTER: Duration = Duration::from_secs(20);

/// The most reads of each kind a log has at once: one, and another in case
/// the first is stuck.
pub const READS_PER_KIND: usize = 2;

/// A cancel request finds nothing if the thread is between two calls, so it is repeated.
const CANCEL_INTERVAL: Duration = Duration::from_millis(250);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a read is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadKind {
    /// Indexing what was added to the log.
    Scan,
    /// Reading the lines on screen.
    Pages,
    /// Searching the log.
    Search,
    /// Reading lines for the clipboard.
    Copy,
    /// Finding out whether the log exists and where it really is.
    Check,
    /// Starting, keeping and stopping a watch for changes.
    Watch,
}

#[derive(Debug)]
struct Slots {
    free: Receiver<()>,
    release: Sender<()>,
    /// What cancels the reads that said so with [`ReadSlot::hold_for`].
    held_for: Mutex<Vec<Arc<ReadControl>>>,
}

impl Slots {
    fn new() -> Self {
        let (release, free) = async_channel::bounded(READS_PER_KIND);
        for _ in 0..READS_PER_KIND {
            release.try_send(()).ok();
        }

        Self {
            free,
            release,
            held_for: Mutex::default(),
        }
    }
}

#[derive(Debug)]
struct AllSlots {
    scans: Slots,
    pages: Slots,
    searches: Slots,
    copies: Slots,
    checks: Slots,
    watches: Slots,
}

impl AllSlots {
    fn new() -> Self {
        Self {
            scans: Slots::new(),
            pages: Slots::new(),
            searches: Slots::new(),
            copies: Slots::new(),
            checks: Slots::new(),
            watches: Slots::new(),
        }
    }
}

/// The slots for the reads of one log.
#[derive(Debug, Clone)]
pub struct LogReads(Arc<AllSlots>);

impl LogReads {
    /// The slots of the log at `path`. Everything that reads this path shares
    /// them, also with reads left over from a tab that was closed.
    #[must_use]
    pub fn of(path: &Path) -> Self {
        static LOGS: LazyLock<Mutex<HashMap<PathBuf, Weak<AllSlots>>>> = LazyLock::new(Mutex::default);

        let mut logs = lock(&LOGS);
        let known = logs.get(path).and_then(Weak::upgrade);
        let slots = known.unwrap_or_else(|| {
            let slots = Arc::new(AllSlots::new());
            logs.retain(|_, slots| slots.strong_count() > 0);
            logs.insert(path.to_path_buf(), Arc::downgrade(&slots));
            slots
        });

        drop(logs);
        Self(slots)
    }

    fn slots(&self, kind: ReadKind) -> &Slots {
        match kind {
            ReadKind::Scan => &self.0.scans,
            ReadKind::Pages => &self.0.pages,
            ReadKind::Search => &self.0.searches,
            ReadKind::Copy => &self.0.copies,
            ReadKind::Check => &self.0.checks,
            ReadKind::Watch => &self.0.watches,
        }
    }

    /// A slot for a read, unless as many as may run are running or stuck.
    #[must_use]
    pub fn try_slot(&self, kind: ReadKind) -> Option<ReadSlot> {
        self.slots(kind).free.try_recv().is_ok().then(|| ReadSlot {
            reads: self.clone(),
            kind,
            control: None,
        })
    }

    /// Whether [`Self::try_slot`] would return a slot now.
    #[must_use]
    pub fn has_slot(&self, kind: ReadKind) -> bool {
        !self.slots(kind).free.is_empty()
    }

    /// Whether a read that was cancelled hasn't returned yet. One that can
    /// returns at once.
    #[must_use]
    pub fn has_cancelled(&self, kind: ReadKind) -> bool {
        lock(&self.slots(kind).held_for)
            .iter()
            .any(|control| control.is_cancelled())
    }

    /// Waits for a slot. Dropping the future stops waiting.
    pub async fn slot(&self, kind: ReadKind) -> ReadSlot {
        // It can't be closed while `self` has the other end.
        self.slots(kind).free.recv().await.ok();
        ReadSlot {
            reads: self.clone(),
            kind,
            control: None,
        }
    }
}

/// Leave for one read. Move it into the job, so it is given back when the job
/// has returned and not when nobody waits for it any more.
#[derive(Debug)]
#[must_use]
pub struct ReadSlot {
    reads: LogReads,
    kind: ReadKind,
    control: Option<Arc<ReadControl>>,
}

impl ReadSlot {
    /// Tells those waiting for a slot what this one's read is controlled by,
    /// for [`LogReads::has_cancelled`].
    pub fn hold_for(&mut self, control: &Arc<ReadControl>) {
        lock(&self.reads.slots(self.kind).held_for).push(Arc::clone(control));
        self.control = Some(Arc::clone(control));
    }
}

impl Drop for ReadSlot {
    fn drop(&mut self) {
        let slots = self.reads.slots(self.kind);
        if let Some(control) = self.control.take() {
            lock(&slots.held_for).retain(|held| !Arc::ptr_eq(held, &control));
        }

        slots.release.try_send(()).ok();
    }
}

/// Shared with a running read, to stop it and to tell a slow one from one
/// that is stuck.
#[derive(Debug, Default)]
pub struct ReadControl {
    cancelled: AtomicBool,
    bytes_read: AtomicU64,
    /// The thread of the read, until it has finished or was cancelled.
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl ReadControl {
    /// Stops the read before its next step, and ends the step it is blocked in
    /// if the system can. It doesn't wait for that.
    pub fn cancel(&self) {
        // Set first: what is cancelled next must not be followed by another read.
        self.cancelled.store(true, Ordering::SeqCst);
        let thread = lock(&self.thread).take();
        if let Some(thread) = thread {
            interrupt(thread);
        }
    }

    /// Whether the read was cancelled.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// How many bytes were read so far.
    #[must_use]
    pub fn bytes_read(&self) -> u64 {
        self.bytes_read.load(Ordering::Relaxed)
    }

    /// Notes that `bytes` more were read.
    pub(crate) fn add_read(&self, bytes: usize) {
        self.bytes_read
            .fetch_add(crate::to_offset(bytes), Ordering::Relaxed);
    }

    /// Checks whether to go on reading.
    ///
    /// # Errors
    /// Returns an error if the read was cancelled.
    pub fn check(&self) -> io::Result<()> {
        if self.is_cancelled() {
            Err(io::Error::other("read cancelled"))
        } else {
            Ok(())
        }
    }

    /// Reads from `inner`, counting the bytes, until the read is cancelled.
    pub const fn reading<R>(&self, inner: R) -> ControlledReader<'_, R> {
        ControlledReader {
            inner,
            control: self,
        }
    }

    fn finish(&self) {
        lock(&self.thread).take();
    }
}

/// A reader that stops when its [`ReadControl`] is cancelled.
#[derive(Debug)]
pub struct ControlledReader<'a, R> {
    inner: R,
    control: &'a ReadControl,
}

impl<R: Read> Read for ControlledReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.control.check()?;
        let len = self.inner.read(buf)?;
        self.control.add_read(len);
        Ok(len)
    }
}

impl<R: Seek> Seek for ControlledReader<'_, R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.control.check()?;
        self.inner.seek(pos)
    }
}

/// A read that is cancelled when this is dropped, unless it has finished.
#[derive(Debug, Default)]
pub struct ReadGuard(Arc<ReadControl>);

impl ReadGuard {
    /// The read's control, to share with its job.
    #[must_use]
    pub const fn control(&self) -> &Arc<ReadControl> {
        &self.0
    }
}

impl Drop for ReadGuard {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// How a read went since it was last looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadProgress {
    /// It has read more.
    Advanced,
    /// It has read nothing more, but not for long.
    Waiting,
    /// It has read nothing for this long, [`STALLED_AFTER`] or more.
    Stalled(Duration),
}

/// Tells when a read has stopped reading.
#[derive(Debug)]
pub struct StallWatch {
    progress_at: Instant,
    bytes_read: u64,
}

impl StallWatch {
    /// Watches a read that starts `now`.
    #[must_use]
    pub const fn new(now: Instant) -> Self {
        Self {
            progress_at: now,
            bytes_read: 0,
        }
    }

    /// Looks at how the read has gone on.
    pub fn check(&mut self, control: &ReadControl, now: Instant) -> ReadProgress {
        let read = control.bytes_read();
        if read != self.bytes_read {
            self.bytes_read = read;
            self.progress_at = now;
            return ReadProgress::Advanced;
        }

        let elapsed = now.saturating_duration_since(self.progress_at);
        if elapsed < STALLED_AFTER {
            ReadProgress::Waiting
        } else {
            ReadProgress::Stalled(elapsed)
        }
    }
}

/// Runs `job` on a thread of its own called `name`, which `control` cancels.
/// What it returns arrives on the channel, after everything the job holds,
/// such as its slot, was dropped.
///
/// # Errors
/// Returns the job if the system can't start a thread.
pub fn start<T, F>(name: &str, control: &Arc<ReadControl>, job: F) -> Result<Receiver<T>, F>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (sender, receiver) = async_channel::bounded(1);
    let job = Arc::new(Mutex::new(Some(job)));
    let thread_job = Arc::clone(&job);
    let thread_control = Arc::clone(control);
    let run = move || {
        let job = lock(&thread_job).take();
        if let Some(job) = job {
            let result = job();
            thread_control.finish();
            sender.try_send(result).ok();
        }
    };

    // Held until the thread is stored, so it can't finish before that.
    let mut running = lock(&control.thread);
    match Builder::new().name(name.to_owned()).spawn(run) {
        Ok(thread) if control.is_cancelled() => {
            drop(running);
            interrupt(thread);
            Ok(receiver)
        }
        Ok(thread) => {
            *running = Some(thread);
            Ok(receiver)
        }
        Err(err) => {
            drop(running);
            warn!(name, error = error_field(&err), "Couldn't start a thread");
            let job = lock(&job).take();
            job.map_or(Ok(receiver), Err)
        }
    }
}

/// Has `thread`, whose read was given up, woken from whatever it is blocked
/// in until it has finished. One thread does this for all: asking the system
/// to cancel doesn't wait for the share.
fn interrupt(thread: JoinHandle<()>) {
    static INTERRUPTER: LazyLock<Option<mpsc::Sender<JoinHandle<()>>>> = LazyLock::new(|| {
        let (sender, threads) = mpsc::channel();
        Builder::new()
            .name("cancel-reads".to_owned())
            .spawn(move || interrupt_until_finished(&threads, cancel_blocked_io))
            .inspect_err(|err| {
                warn!(
                    error = error_field(err),
                    "Couldn't start the thread that cancels reads"
                );
            })
            .ok()
            .map(|_| sender)
    });

    if CAN_CANCEL_BLOCKED_IO
        && !thread.is_finished()
        && let Some(interrupter) = &*INTERRUPTER
    {
        interrupter.send(thread).ok();
    }
}

fn interrupt_until_finished(threads: &mpsc::Receiver<JoinHandle<()>>, cancel: impl Fn(&JoinHandle<()>) -> bool) {
    let mut blocked: Vec<JoinHandle<()>> = Vec::new();
    loop {
        let next = if blocked.is_empty() {
            threads.recv().map_err(mpsc::RecvTimeoutError::from)
        } else {
            threads.recv_timeout(CANCEL_INTERVAL)
        };

        match next {
            Ok(thread) => blocked.push(thread),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }

        blocked.retain(|thread| !thread.is_finished());
        for thread in &blocked {
            if cancel(thread) {
                debug!(name = thread.thread().name(), "Cancelled a blocked read");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(10);

    fn run<T: Send + 'static>(control: &Arc<ReadControl>, job: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
        start("test-read", control, job)
            .ok()
            .expect("start a thread")
    }

    /// A read that has started and doesn't return until the sender is dropped.
    fn block(slot: ReadSlot) -> (mpsc::Sender<()>, Receiver<()>) {
        let (release, released) = mpsc::channel::<()>();
        let (started, has_started) = mpsc::channel();
        let done = run(&Arc::default(), move || {
            let _slot = slot;
            started.send(()).expect("say it started");
            released.recv().ok();
        });

        has_started.recv_timeout(LONG).expect("it starts");
        (release, done)
    }

    #[test]
    fn blocked_reads_of_one_log_leave_those_of_another_alone() {
        let (dead, healthy) = (
            LogReads::of(Path::new("blocked/dead.log")),
            LogReads::of(Path::new("blocked/healthy.log")),
        );

        let mut blocked = Vec::new();
        for kind in [
            ReadKind::Scan,
            ReadKind::Pages,
            ReadKind::Search,
            ReadKind::Copy,
            ReadKind::Check,
            ReadKind::Watch,
        ] {
            while let Some(slot) = dead.try_slot(kind) {
                blocked.push(block(slot));
            }
        }

        assert_eq!(blocked.len(), 6 * READS_PER_KIND);
        let slot = healthy.try_slot(ReadKind::Scan).expect("its own slot");
        let (sender, read) = mpsc::channel();
        let _done = run(&Arc::default(), move || {
            let _slot = slot;
            sender.send("read").expect("send");
        });

        assert_eq!(read.recv_timeout(LONG), Ok("read"));
    }

    #[test]
    fn a_slot_is_free_only_once_its_read_returned() {
        let path = Path::new("slots/app.log");
        let reads = LogReads::of(path);
        let first = block(reads.try_slot(ReadKind::Scan).expect("free"));
        let (release, done) = block(reads.try_slot(ReadKind::Scan).expect("a retry"));
        assert!(reads.try_slot(ReadKind::Scan).is_none());
        assert!(
            reads.try_slot(ReadKind::Pages).is_some(),
            "another kind has its own"
        );

        // As when the tab is closed and the log opened again.
        drop((done.clone(), reads));
        let reads = LogReads::of(path);
        assert!(
            reads.try_slot(ReadKind::Scan).is_none(),
            "the stuck reads still count"
        );

        drop(release);
        done.recv_blocking().expect("it returns");
        assert!(reads.try_slot(ReadKind::Scan).is_some());
        drop(first);
    }

    #[test]
    fn waiting_for_a_slot_ends_when_one_is_free_or_nobody_waits() {
        use std::future::Future as _;
        use std::pin::pin;
        use std::task::{Context, Poll, Waker};

        let reads = LogReads::of(Path::new("waiting/app.log"));
        let held = reads.try_slot(ReadKind::Search).expect("free");
        let _stuck = reads.try_slot(ReadKind::Search).expect("free");
        let mut cx = Context::from_waker(Waker::noop());
        let mut superseded = Box::pin(reads.slot(ReadKind::Search));
        assert!(superseded.as_mut().poll(&mut cx).is_pending());
        let mut waiting = pin!(reads.slot(ReadKind::Search));
        assert!(waiting.as_mut().poll(&mut cx).is_pending());

        drop(superseded);
        drop(held);
        let Poll::Ready(slot) = waiting.as_mut().poll(&mut cx) else {
            panic!("the slot goes to the one still waiting");
        };

        assert!(reads.try_slot(ReadKind::Search).is_none());
        drop(slot);
        assert!(reads.try_slot(ReadKind::Search).is_some());
    }

    #[test]
    fn a_cancelled_read_that_has_not_returned_is_known() {
        let reads = LogReads::of(Path::new("cancelled/app.log"));
        let guard = ReadGuard::default();
        let mut slot = reads.try_slot(ReadKind::Search).expect("free");
        slot.hold_for(guard.control());
        assert!(!reads.has_cancelled(ReadKind::Search));
        drop(guard);
        assert!(reads.has_cancelled(ReadKind::Search));
        drop(slot);
        assert!(!reads.has_cancelled(ReadKind::Search));
    }

    #[test]
    fn a_cancelled_read_stops_before_its_next_step() {
        let control = ReadControl::default();
        let mut reader = control.reading(io::Cursor::new(b"abcd"));
        let mut buf = [0; 2];
        assert_eq!(reader.read(&mut buf).expect("read"), 2);
        control.cancel();
        assert!(reader.read(&mut buf).is_err());
        assert!(reader.seek(SeekFrom::Start(0)).is_err());
        assert_eq!(control.bytes_read(), 2);
    }

    #[test]
    fn a_blocked_thread_is_asked_again_until_it_has_finished() {
        let (release, released) = mpsc::channel::<()>();
        let blocked = std::thread::spawn(move || {
            released.recv().ok();
        });

        let (sender, threads) = mpsc::channel();
        sender.send(blocked).expect("send");
        let (asked, requests) = mpsc::channel();
        let interrupter = std::thread::spawn(move || {
            interrupt_until_finished(&threads, move |_| asked.send(()).is_err());
        });

        for _ in 0..3 {
            requests.recv_timeout(LONG).expect("it is asked again");
        }

        drop(release);
        drop(sender);
        interrupter.join().expect("the interrupter ends");
    }

    #[test]
    fn a_finished_read_has_no_thread_left_to_cancel() {
        let guard = ReadGuard::default();
        let done = run(guard.control(), || 1);
        assert_eq!(done.recv_blocking(), Ok(1));
        assert!(lock(&guard.control().thread).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn cancelling_ends_a_blocked_read_and_frees_its_slot() {
        let reads = LogReads::of(Path::new("cancel/app.log"));
        let slot = reads.try_slot(ReadKind::Scan).expect("free");
        let (reader, _writer) = io::pipe().expect("create a pipe");
        let guard = ReadGuard::default();
        let control = Arc::clone(guard.control());
        let (started, has_started) = mpsc::channel();
        let (sender, ended) = mpsc::channel();
        let _done = run(guard.control(), move || {
            let _slot = slot;
            started.send(()).expect("say it started");
            let read = control.reading(reader).read(&mut [0; 1]);
            sender.send(read.is_err()).expect("send");
        });

        has_started.recv_timeout(LONG).expect("it starts");
        drop(guard);
        assert_eq!(ended.recv_timeout(LONG), Ok(true));
    }
}
