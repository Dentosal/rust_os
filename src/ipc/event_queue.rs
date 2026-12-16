use alloc::collections::VecDeque;

use crate::multitasking::{ExplicitEventId, SCHEDULER, WaitFor};

/// Queue with wakeup event blocking with max size
#[derive(Debug)]
pub struct EventQueue<T> {
    queue: VecDeque<T>,
    event: Option<ExplicitEventId>,
    limit: usize,
}
impl<T> EventQueue<T> {
    pub fn new(limit: usize) -> Self {
        Self {
            queue: VecDeque::new(),
            event: None,
            limit,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// Returns:
    /// * Ok(Some(event)) when push successful and event should be triggered
    /// * Ok(None) when push successful but no event
    /// * Err(()) when the buffer is full
    pub fn push(&mut self, item: T) -> Result<Option<ExplicitEventId>, ()> {
        if self.queue.len() >= self.limit {
            Err(())
        } else {
            self.queue.push_back(item);
            Ok(self.event.take())
        }
    }

    /// Nonblocking, returns None if the queue is empty
    pub fn pop(&mut self) -> Option<T> {
        self.queue.pop_front()
    }

    /// Either peeks the first entry, or gets and event until which to block
    pub fn front_or_event(&mut self) -> Result<&T, ExplicitEventId> {
        if self.queue.is_empty() {
            Err(self.get_event())
        } else {
            Ok(self.queue.front().unwrap())
        }
    }

    /// Either gets an entry, or gets and event until which to block
    pub fn pop_or_event(&mut self) -> Result<T, ExplicitEventId> {
        self.queue.pop_front().ok_or_else(|| self.get_event())
    }

    pub fn take_event(&mut self) -> Option<ExplicitEventId> {
        self.event.take()
    }

    fn get_event(&mut self) -> ExplicitEventId {
        *self.event.get_or_insert_with(WaitFor::new_event_id)
    }

    pub fn wait_for(&mut self) -> WaitFor {
        if self.queue.is_empty() {
            WaitFor::Event(self.get_event())
        } else {
            WaitFor::None
        }
    }
}

impl<T> Drop for EventQueue<T> {
    /// Wakeup anyone waiting for this queue once it gets dropped
    fn drop(&mut self) {
        log::warn!("Drop EventQueue {:?}", self.event);
        if let Some(event) = self.event.take() {
            // TODO: insert this into scheduler queue instead of locking here, this can panic/deadlock
            log::warn!("Waking up dropped EventQueue listeners");
            let mut sched = SCHEDULER.try_lock().expect("Sceduler locked");
            sched.on_explicit_event(event);
        }
    }
}
