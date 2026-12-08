//! Skill discovery and on-demand loading for `SKILL.md` files.
//!
//! Standard library only. See `README.md` for the layer boundary and the
//! contract this crate mirrors.

mod scanner;
mod support;

pub(crate) use support::{error, frontmatter, fsio, util};

pub use support::error::{Error, ErrorKind, Result};
pub use scanner::{scan, Scan, Set, Skill, SkillError, SkillErrorKind};
