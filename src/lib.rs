//! Relatum: pass-by-reference notes for agent swarms.
//!
//! The on-disk store is still `.swarmnotes/`. Notes written by Examen and
//! SwarmNotes load unchanged.

pub mod amend;
pub mod batch;
pub mod cleanroom;
pub mod cleanroom_scan;
pub mod cli;
pub mod cli_help;
pub mod cli_parse;
pub mod clock;
pub mod compact_out;
pub mod error;
pub mod exclude;
pub mod grammar;
pub mod json;
pub mod lint;
pub mod lint_rules;
pub mod log;
pub mod mcp;
pub mod mcp_fence;
pub mod mcp_groups;
pub mod mcp_id;
pub mod mcp_redact;
pub mod mcp_redact_pem;
pub mod mcp_redact_url;
pub mod mcp_schema;
pub mod mcp_support;
pub mod meta;
pub mod ops;
pub mod prog;
pub mod pystr;
pub mod ready;
pub mod root_resolve;
pub mod search;
pub mod section;
pub mod sig;
pub mod sig_ledger;
pub mod sig_os;
pub mod stamp;
pub mod store;
pub mod store_guard;
pub mod templates;
pub mod velum;
pub mod watch;

pub use error::NoteError;
pub use prog::{NAME, VERSION};
