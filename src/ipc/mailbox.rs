use crate::{
    ipc::{Message, TriggerEvent, event_queue::EventQueue},
    multitasking::{ExplicitEventId, WaitFor},
};

/// A mailbox will reject (reliable) or drop (unreliable)
/// messages after it's buffer contains this many messages.
const MAILBOX_BUFFER_LIMIT: usize = 100;

#[derive(Debug)]
pub struct Mailbox {
    queue: EventQueue<Message>,
}
impl Mailbox {
    pub fn new() -> Self {
        Self {
            queue: EventQueue::new(MAILBOX_BUFFER_LIMIT),
        }
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    #[must_use]
    pub fn push_unreliable(&mut self, message: Message) -> Option<TriggerEvent> {
        match self.queue.push(message) {
            Ok(v) => v.map(TriggerEvent),
            Err(()) => {
                log::debug!("Unreliable delivery queue full");
                None
            },
        }
    }

    #[must_use]
    pub fn push_reliable(&mut self, message: Message) -> Result<Option<TriggerEvent>, QueueFull> {
        self.queue
            .push(message)
            .map(|opt| opt.map(TriggerEvent))
            .map_err(|()| QueueFull)
    }

    #[allow(dead_code)]
    #[must_use]
    pub fn pop_or_event(&mut self) -> Result<Message, ExplicitEventId> {
        self.queue.pop_or_event()
    }

    /// Peek the next message, or get an event to block on until there is one
    #[must_use]
    pub fn front_or_event(&mut self) -> Result<&Message, ExplicitEventId> {
        self.queue.front_or_event()
    }

    /// Remove the next message, if any
    pub fn pop(&mut self) -> Option<Message> {
        self.queue.pop()
    }

    /// Wait condition for a new message
    pub fn wait_for(&mut self) -> WaitFor {
        self.queue.wait_for()
    }
}

#[derive(Debug)]
pub struct QueueFull;
