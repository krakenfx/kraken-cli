/// A facade call's failure: the engine refused it, or the host's venue port
/// failed. The port's error reaches the caller untouched.
#[derive(Debug, thiserror::Error)]
pub enum Error<P, E> {
    #[error(transparent)]
    Paper(#[from] P),
    #[error(transparent)]
    Venue(E),
}
