// SPDX-License-Identifier: GPL-3.0-or-later

//! Wait for display input, optionally waking on a second descriptor or a timer.
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::{
    io,
    os::fd::{AsFd, BorrowedFd},
    time::Instant,
};

pub(crate) enum Wait<'a> {
    Input,
    Until(Instant),
    OrSignal(BorrowedFd<'a>),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Ready {
    Input,
    Signal,
    Timeout,
}

impl Wait<'_> {
    pub(crate) fn poll(self, display: &impl AsFd) -> io::Result<Ready> {
        let mut fds = vec![PollFd::new(display, PollFlags::IN)];
        let timeout = match self {
            Self::Input => None,
            Self::Until(until) => {
                Some(Timespec::try_from(until.saturating_duration_since(Instant::now())).unwrap())
            }
            Self::OrSignal(fd) => {
                fds.push(PollFd::from_borrowed_fd(fd, PollFlags::IN));
                None
            }
        };
        poll(&mut fds, timeout.as_ref())?;
        // A pending signal must make progress even under constant motion.
        // Unread input stays readable for the next poll.
        if fds.get(1).is_some_and(|fd| !fd.revents().is_empty()) {
            Ok(Ready::Signal)
        } else if !fds[0].revents().is_empty() {
            Ok(Ready::Input)
        } else {
            Ok(Ready::Timeout)
        }
    }
}
