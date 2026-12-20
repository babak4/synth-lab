//! Help content for Synth Lab (ports `src/content/`): loads `content/help/`, models the YAML
//! front-matter and the Markdown subset, and validates it with the PRD's rules. `cargo xtask
//! check-content` runs the validator on the real content.

pub mod index_list;
pub mod load;
pub mod markdown;
pub mod readability;
pub mod schema;
pub mod validate;

#[cfg(test)]
mod test_fixtures;

pub use index_list::{IndexControl, IndexGroup, build_index};
pub use load::{
    CheckOutcome, ContentDir, HelpContent, LoadError, check_dir, factory_preset_ids, read_content_dir,
};
pub use markdown::{Block, Inline, Link, parse_inline, parse_markdown};
pub use schema::{
    EntryKind, FrontMatter, Glossary, GlossaryTerm, HelpEntry, TryThis, TryValue, parse_entry, parse_glossary,
};
pub use validate::{ContentFile, ContentInput, Report, validate_content};
