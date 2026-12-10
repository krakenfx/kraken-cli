//! The one tally of a stream's connects and capture holes: the tape's integrity
//! summary and the `--monitor` lines both read it, so their counts cannot
//! disagree on the same events.

use super::Signal;

/// Connects per socket and dropped frames, folded from a stream's [`Signal`]s.
#[derive(Debug)]
pub(crate) struct Lifecycle<S> {
    /// At most one entry per socket (≤3), so a linear `Vec` beats hashing.
    connects: Vec<(S, u64)>,
    frames_unparsed: u64,
}

// Hand-written: a derive would demand `S: Default`, which no socket needs.
impl<S> Default for Lifecycle<S> {
    fn default() -> Self {
        Self {
            connects: Vec::new(),
            frames_unparsed: 0,
        }
    }
}

impl<S: Copy + PartialEq> Lifecycle<S> {
    /// Fold one signal in. Returns the socket when the signal is a reconnect:
    /// a connect on a socket that has connected before.
    pub(crate) fn observe(&mut self, signal: &Signal<S>) -> Option<S> {
        match signal {
            Signal::Connected(socket) => self.connect(*socket),
            Signal::Unparsed => {
                self.frames_unparsed = self.frames_unparsed.saturating_add(1);
                None
            }
            Signal::Ready | Signal::Failed { .. } | Signal::Other => None,
        }
    }

    fn connect(&mut self, socket: S) -> Option<S> {
        match self.connects.iter_mut().find(|(seen, _)| *seen == socket) {
            Some((_, count)) => {
                *count = count.saturating_add(1);
                Some(socket)
            }
            None => {
                self.connects.push((socket, 1));
                None
            }
        }
    }

    pub(crate) fn connects(&self, socket: S) -> u64 {
        self.connects
            .iter()
            .find(|(seen, _)| *seen == socket)
            .map_or(0, |&(_, count)| count)
    }

    pub(crate) fn reconnects_on(&self, socket: S) -> u64 {
        self.connects(socket).saturating_sub(1)
    }

    pub(crate) fn reconnects(&self) -> u64 {
        self.connects
            .iter()
            .map(|&(_, count)| count.saturating_sub(1))
            .sum()
    }

    /// `0` means no socket has ever come up.
    pub(crate) fn total_connects(&self) -> u64 {
        self.connects.iter().map(|&(_, count)| count).sum()
    }

    pub(crate) fn frames_unparsed(&self) -> u64 {
        self.frames_unparsed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kraken_core::endpoint::Endpoint;

    #[test]
    fn each_sockets_first_connect_is_not_a_reconnect() {
        let mut lifecycle = Lifecycle::default();
        assert_eq!(
            lifecycle.observe(&Signal::Connected(Endpoint::Public)),
            None
        );
        assert_eq!(lifecycle.observe(&Signal::Connected(Endpoint::Auth)), None);
        assert_eq!(
            lifecycle.observe(&Signal::Connected(Endpoint::Public)),
            Some(Endpoint::Public)
        );
        assert_eq!(lifecycle.reconnects(), 1);
        assert_eq!(lifecycle.reconnects_on(Endpoint::Auth), 0);
        assert_eq!(lifecycle.total_connects(), 3);
    }

    #[test]
    fn unparsed_frames_are_counted_whatever_the_socket() {
        let mut lifecycle = Lifecycle::<()>::default();
        lifecycle.observe(&Signal::Unparsed);
        lifecycle.observe(&Signal::Unparsed);
        assert_eq!(lifecycle.frames_unparsed(), 2);
        assert_eq!(lifecycle.total_connects(), 0);
    }
}
