//! Safe path, file-name, capacity and checksum handling.

#![warn(unreachable_pub)]

mod archive_names;
mod capacity;
mod capped_read;
mod checksum;
mod child_process;
mod claimed_files;
pub mod durable;
mod earlier_copy;
mod in_place;
mod kept;
mod link;
mod long_path;
mod marked_names;
mod moves;
mod names;
mod originals;
mod part_file;
mod persistence;
mod plain_path;
mod private_dir;
mod process_tree;
mod protected;
mod same_place;
mod shutdown_signal;
mod sort_name;
mod sort_plan;
mod sort_template;
mod staging;
mod storage;
mod system_search;
mod template;
mod tidy_name;
mod tidy_regex;
mod url_names;
mod verified_move;
mod ways;

#[cfg(test)]
mod archive_names_proptests;
#[cfg(test)]
mod sort_tests;
#[cfg(test)]
mod tidy_regex_proptests;

pub use archive_names::{
    ArchiveKind, ArchiveVolume, loggable_path, parse_archive_volume, strip_password_marker,
};
pub use capacity::{
    CapacityService, CapacityShortfall, CapacityVerdict, RootLimit, StorageTarget, available_space,
};
pub use capped_read::read_text_capped;
pub use checksum::{
    ComputedChecksum, checksum_range, compute_checksum, has_par2_magic, same_content,
};
pub use child_process::{
    CREATE_NO_WINDOW, NoConsoleWindow, RCLONE_VARIABLES, TOOL_VARIABLES,
    keep_standard_handles_from_children, kept_variables, read_tail, restrict_environment,
};
pub use claimed_files::ClaimedFiles;
pub use earlier_copy::earlier_copy;
pub use in_place::{Mounted, ensure_in_place, mounted, resolved_folder};
pub use kept::{any_kept, discard_kept, kept_notes, kept_up_to, note_kept};
pub use link::{
    LinkError, LinkSupport, LinkedDuplicate, link_duplicate, probe_link_support, same_file_system,
};
pub use long_path::long_path;
pub use marked_names::{
    change_around_marker, split_file_name, split_magnet_name, split_package_name,
};
pub use moves::{move_directory, move_file};
pub use names::{
    collision_free_path, collision_free_path_beside, extraction_subfolder, extraction_subfolders,
    folded_name, is_windows_reserved, numbered_file_names, numbered_folder_names,
    package_directory, package_name_from_file_name, renamed_package_directory, sanitize_file_name,
    sanitize_file_name_within,
};
pub use originals::SeenFile;
pub use part_file::{PartFile, existing_bytes, part_holds, part_path};
pub use persistence::{PathPersistence, PersistenceProbe};
pub use plain_path::{plain_name, relative_path};
pub use private_dir::{
    create_private_dir_all, private_dir_exposure, protect_private_dir, restrict_to_owner,
    unix_exposure, windows_exposure,
};
pub use process_tree::ProcessTree;
pub use protected::{ProtectedDirectory, protected_collision, resolved_place};
pub use same_place::{folders_overlap, holds_folder, leads_to, same_entry, same_folder};
pub use shutdown_signal::wait_for_shutdown_signal;
pub use sort_name::{
    SORT_COMPANION_EXTENSIONS, SORT_VIDEO_EXTENSIONS, SortMatch, recognize_release, sort_extension,
    sort_values,
};
pub use sort_plan::{SortMove, SortPlan, plan_sort};
pub use sort_template::{
    SORT_COMPANION_RESERVE, SortTarget, SortTemplateError, expand_sort_template, sort_fields,
    validate_sort_template,
};
pub use staging::{create_staging, open_in_staging};
pub use storage::{StorageRoot, StorageRootProblem, ensure_usable};
pub use system_search::{search_dlls_in_system32_only, system_program};
pub use template::{
    MAX_TEMPLATE_DEPTH, MAX_TEMPLATE_LENGTH, TEMPLATE_FIELDS, TemplateError, TemplateValues,
    expand, validate,
};
pub use tidy_name::tidy_package_name;
pub use tidy_regex::{
    PackageNameRegexError, package_name_regex, user_regex, validate_package_name_regex,
};
pub use url_names::{FALLBACK_FILE_NAME, decode_path_segment, disposition_file_name};
pub use verified_move::{
    PlacedCopy, VerifiedMoveError, copy_aside, copy_verified, discard_aside, identical_copy,
    move_temporary_of, place_verified, put_in_place, release_source, rename_into,
    verified_move_file,
};
pub use ways::entries_on_the_way;
