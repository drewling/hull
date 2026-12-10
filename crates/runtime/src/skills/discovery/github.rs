mod client;
mod install;
mod scan;
#[cfg(test)]
mod tests;
mod update;
mod validation;

pub(crate) const API_RESPONSE_BYTE_LIMIT: usize = 2 * 1024 * 1024;
pub(crate) const SKILL_FILE_BYTE_LIMIT: usize = 1024 * 1024;
pub(crate) const PACKAGE_BYTE_LIMIT: u64 = 8 * 1024 * 1024;
pub(crate) const PACKAGE_FILE_LIMIT: usize = 256;
pub(crate) const SOURCE_SKILL_ENTRY_LIMIT: usize = 50;
pub(crate) const SOURCE_METADATA_BYTE_LIMIT: usize = 2 * 1024 * 1024;

pub(crate) use install::{VerifiedSkillPackage, prepare_candidate, validate_install_candidate};
pub(crate) use scan::scan_repository;
pub(crate) use update::{LatestRevision, latest_revision};
pub(crate) use validation::{
    git_blob_sha, parse_repository_input, safe_git_path, source_view, valid_repository_id,
};
