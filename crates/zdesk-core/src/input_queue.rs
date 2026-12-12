use std::{collections::VecDeque, sync::Mutex};

use anyhow::{Result, anyhow};
use tokio::sync::Notify;

use crate::protocol::Input;

const CAPACITY: usize = 64;

/// A bounded input queue with one asynchronous consumer.
#[derive(Default)]
pub struct InputQueue {
    events: Mutex<VecDeque<Input>>,
    ready: Notify,
}

impl InputQueue {
    pub fn push(&self, input: Input) -> bool {
        let Ok(mut events) = self.events.lock() else {
            return false;
        };
        if matches!(input, Input::Move { .. })
            && let Some(last @ Input::Move { .. }) = events.back_mut()
        {
            // Replace only consecutive absolute moves so clicks keep their coordinates.
            *last = input;
            return true;
        }
        if events.len() == CAPACITY {
            return false;
        }
        events.push_back(input);
        drop(events);
        self.ready.notify_one();
        true
    }

    pub async fn recv(&self) -> Result<Input> {
        loop {
            if let Some(input) = self
                .events
                .lock()
                .map_err(|_| anyhow!("input queue unavailable"))?
                .pop_front()
            {
                return Ok(input);
            }
            self.ready.notified().await;
        }
    }

    pub fn clear(&self) {
        if let Ok(mut events) = self.events.lock() {
            events.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::Button;

    #[tokio::test]
    async fn coalescing_preserves_absolute_click_positions_and_ordered_input() {
        let queue = InputQueue::default();
        let pressed = Input::Button {
            button: Button::Left,
            down: true,
        };
        let released = Input::Button {
            button: Button::Left,
            down: false,
        };
        let relative = Input::Relative { x: 5, y: 9 };
        for x in 0..512 {
            assert!(queue.push(Input::Move { x, y: 10 }));
        }
        assert!(queue.push(pressed));
        assert!(queue.push(relative));
        for x in 0..512 {
            assert!(queue.push(Input::Move { x, y: 20 }));
        }
        assert!(queue.push(released));
        assert!(queue.push(Input::Release));
        for expected in [
            Input::Move { x: 511, y: 10 },
            pressed,
            relative,
            Input::Move { x: 511, y: 20 },
            released,
            Input::Release,
        ] {
            assert_eq!(queue.recv().await.unwrap(), expected);
        }
    }

    #[test]
    fn ordered_input_cannot_grow_beyond_capacity() {
        let queue = InputQueue::default();
        for _ in 0..CAPACITY {
            assert!(queue.push(Input::Release));
        }
        assert!(!queue.push(Input::Release));
    }
}
