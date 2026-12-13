use std::collections::VecDeque;

pub const MAX_WORKSPACE_REQUESTS: usize = 2;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkspaceOperation {
    TerminalPoll,
    TerminalInput,
    Metrics,
    Other,
}

impl WorkspaceOperation {
    pub fn measures_response(self) -> bool {
        matches!(self, Self::TerminalInput | Self::Metrics)
    }
}

#[derive(Default)]
pub struct WorkspaceExchange {
    waiting: VecDeque<WorkspaceOperation>,
    replies: VecDeque<(WorkspaceOperation, String)>,
}

#[derive(Debug)]
pub struct ReplyTooLarge;

impl WorkspaceExchange {
    pub fn accepts(&self, operation: WorkspaceOperation) -> bool {
        use WorkspaceOperation::{TerminalInput, TerminalPoll};
        match self.waiting.len() + self.replies.len() {
            0 => true,
            1 => self
                .replies
                .front()
                .map(|(operation, _)| operation)
                .or_else(|| self.waiting.front())
                .is_some_and(|pending| {
                    matches!(
                        (pending, operation),
                        (TerminalPoll | TerminalInput, TerminalInput)
                            | (TerminalInput, TerminalPoll)
                    )
                }),
            _ => false,
        }
    }

    pub fn push(&mut self, operation: WorkspaceOperation) {
        debug_assert!(self.accepts(operation));
        self.waiting.push_back(operation);
    }

    pub fn complete(&mut self, operation: WorkspaceOperation, reply: String) -> bool {
        if self.waiting.front() != Some(&operation) {
            return false;
        }
        self.waiting.pop_front();
        self.replies.push_back((operation, reply));
        true
    }

    pub fn take_reply(&mut self, max_bytes: usize) -> Result<Option<String>, ReplyTooLarge> {
        if self
            .replies
            .front()
            .is_some_and(|(_, reply)| reply.len() > max_bytes)
        {
            return Err(ReplyTooLarge);
        }
        Ok(self.replies.pop_front().map(|(_, reply)| reply))
    }
}
