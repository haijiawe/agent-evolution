//! Wire transports: JSON-RPC framing, stdio, and Streamable HTTP.

pub(crate) mod http;
pub(crate) mod jsonrpc;
pub(crate) mod sse;
pub(crate) mod stdio;
