//! The headers that tell the venue which command sent a request, in which run,
//! through which front-end, for which product and account. Pure data: the
//! caller mints each [`InvocationId`] and sends the pairs in its own types.

#![cfg_attr(test, allow(clippy::unwrap_used))]

mod attribution;
mod front_end;
mod header;
mod invocation;
mod mcp_client;
mod mode;
mod product;

pub use attribution::Attribution;
pub use front_end::FrontEnd;
pub use invocation::InvocationId;
pub use mcp_client::{McpClient, UnnamedClient};
pub use mode::Mode;
use mode::ModeRule;
use product::Product;
