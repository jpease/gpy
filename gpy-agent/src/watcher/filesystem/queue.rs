//! Bounded queue between the notify backends and the event thread.
//!
//! Producers are notify callback threads and the poll scanners; blocking them
//! on a full queue could deadlock against the backend mutex, so a full queue
//! drops the event and raises an overflow flag instead. The event thread turns
//! the flag into a rescan of every watched root, so no refresh is lost.
//!
//! The bound is a counter over an unbounded channel rather than a
//! `sync_channel`: that one allocates and writes every slot up front (256
//! kibibytes per watcher at 4096 slots), while this one grows only as events
//! arrive.

use notify::Event;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

/// Events queued before an overflow: far above any steady state, small enough
/// that a storm (a checkout, `npm install`) cannot grow memory without bound.
pub(super) const EVENT_QUEUE_CAPACITY: usize = 4096;

/// Producer side of the event queue; never blocks.
#[derive(Clone)]
pub(super) struct EventSender {
    tx: Sender<Event>,
    /// Events sent and not yet received; at most `capacity`.
    pending: Arc<AtomicUsize>,
    capacity: usize,
    overflowed: Arc<AtomicBool>,
}

impl EventSender {
    /// Queue `event`; a full queue drops it and flags an overflow.
    pub(super) fn send(&self, event: Event) {
        let Some(dropped) = self.try_send(event) else {
            return;
        };
        self.overflowed.store(true, Ordering::SeqCst);
        // Retry once: should the event thread have drained the queue between
        // the failed send and the flag store, this wakes it to see the flag.
        let _ = self.try_send(dropped);
    }

    /// Send `event` if the queue has room; otherwise hand it back.
    fn try_send(&self, event: Event) -> Option<Event> {
        if self.pending.fetch_add(1, Ordering::SeqCst) >= self.capacity {
            self.pending.fetch_sub(1, Ordering::SeqCst);
            return Some(event);
        }
        if self.tx.send(event).is_err() {
            // The event thread is gone; nothing will ever drain the queue.
            self.pending.fetch_sub(1, Ordering::SeqCst);
        }
        None
    }
}

/// Consumer side of the event queue, owned by the event thread.
pub(super) struct EventReceiver {
    rx: Receiver<Event>,
    pending: Arc<AtomicUsize>,
    overflowed: Arc<AtomicBool>,
}

impl EventReceiver {
    /// The next event; `None` once every sender is gone.
    pub(super) fn recv(&self) -> Option<Event> {
        let event = self.rx.recv().ok()?;
        self.pending.fetch_sub(1, Ordering::SeqCst);
        Some(event)
    }

    /// The next event within `timeout`.
    #[cfg(test)]
    pub(super) fn recv_timeout(
        &self,
        timeout: std::time::Duration,
    ) -> Result<Event, mpsc::RecvTimeoutError> {
        let event = self.rx.recv_timeout(timeout)?;
        self.pending.fetch_sub(1, Ordering::SeqCst);
        Ok(event)
    }

    /// Whether an event was dropped since the last call; clears the flag.
    pub(super) fn take_overflow(&self) -> bool {
        self.overflowed.swap(false, Ordering::SeqCst)
    }
}

/// A queue holding at most `capacity` events.
pub(super) fn event_queue(capacity: usize) -> (EventSender, EventReceiver) {
    let (tx, rx) = mpsc::channel();
    let pending = Arc::new(AtomicUsize::new(0));
    let overflowed = Arc::new(AtomicBool::new(false));
    (
        EventSender {
            tx,
            pending: Arc::clone(&pending),
            capacity,
            overflowed: Arc::clone(&overflowed),
        },
        EventReceiver {
            rx,
            pending,
            overflowed,
        },
    )
}
