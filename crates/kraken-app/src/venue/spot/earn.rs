//! Earn strategies and allocations on the signed-in Spot account.

use crate::{errors::Result, venue::Venue};
use kraken_contract::{earn as args, value_types::LockType};
use kraken_rest::spot::{
    SpotRest, earn as rest,
    earn::{Allocations, MoveStatus, Strategies},
};

pub(crate) struct Earn(pub(super) Venue<SpotRest>);

impl Earn {
    /// Whether the venue queued the allocation.
    pub(crate) async fn allocate(&self, args: args::Allocate) -> Result<bool> {
        let args::Allocate {
            strategy_id,
            amount,
        } = args;
        let request = rest::Allocate {
            amount: amount.into(),
            strategy_id,
        };
        self.0.sign(&request).await
    }

    /// Whether the venue queued the deallocation.
    pub(crate) async fn deallocate(&self, args: args::Deallocate) -> Result<bool> {
        let args::Deallocate {
            strategy_id,
            amount,
        } = args;
        let request = rest::Deallocate {
            amount: amount.into(),
            strategy_id,
        };
        self.0.sign(&request).await
    }

    pub(crate) async fn allocate_status(&self, args: args::AllocateStatus) -> Result<MoveStatus> {
        let query = rest::AllocateStatusQuery {
            strategy_id: args.strategy_id,
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn deallocate_status(
        &self,
        args: args::DeallocateStatus,
    ) -> Result<MoveStatus> {
        let query = rest::DeallocateStatusQuery {
            strategy_id: args.strategy_id,
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn strategies(&self, args: args::Strategies) -> Result<Strategies> {
        let args::Strategies {
            asset,
            lock_type,
            ascending,
            cursor,
            limit,
        } = args;
        let query = rest::StrategiesQuery {
            asset,
            lock_type: lock_type.into_iter().map(lock_kind).collect(),
            ascending,
            cursor,
            limit,
        };
        self.0.sign(&query).await
    }

    pub(crate) async fn allocations(&self, args: args::Allocations) -> Result<Allocations> {
        let args::Allocations {
            ascending,
            converted_asset,
            hide_zero_allocations,
        } = args;
        let query = rest::AllocationsQuery {
            ascending,
            converted_asset,
            hide_zero_allocations,
        };
        self.0.sign(&query).await
    }
}

fn lock_kind(lock: LockType) -> rest::LockKind {
    match lock {
        LockType::Flex => rest::LockKind::Flex,
        LockType::Bonded => rest::LockKind::Bonded,
        LockType::Timed => rest::LockKind::Timed,
        LockType::Instant => rest::LockKind::Instant,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::ValueEnum as _;
    use kraken_contract::value_types::CliWire as _;

    /// A filter reaches the venue spelled exactly as the CLI documents it.
    #[test]
    fn a_lock_type_reaches_the_venue_in_its_cli_spelling() {
        for lock in LockType::value_variants() {
            assert_eq!(
                serde_json::to_value(lock_kind(*lock)).expect("serialize"),
                lock.as_wire()
            );
        }
    }
}
