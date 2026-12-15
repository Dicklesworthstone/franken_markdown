//! Shared bounded native transclusion for render and watch dependency discovery.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use super::Fingerprint;

pub(crate) struct Expansion {
    pub result: Result<String, String>,
    pub(super) dependencies: BTreeMap<PathBuf, Option<Fingerprint>>,
    pub(super) entries: BTreeMap<PathBuf, Option<Fingerprint>>,
}

impl Expansion {
    /// Files actually consulted while expanding this source. Native writers
    /// retain these paths so an output cannot replace one of its own inputs.
    pub(crate) fn input_paths(&self) -> impl Iterator<Item = &Path> {
        self.dependencies.keys().map(PathBuf::as_path)
    }
}

/// Resolve through the same include engine used for rendering, including code
/// fences, selectors, recursive paths, cycles and output budgets. Dependencies
/// discovered before an error remain available so watch can recover on save.
/// Expand and rebase using the same source grammar as the publication. In
/// particular, include-shaped lines inside multiline code remain literal.
pub(crate) fn expand_file_includes_with_profile(
    src: &str,
    input: &Path,
    max_bytes: u64,
    profile: Option<crate::Profile>,
) -> Expansion {
    let dependencies = RefCell::new(BTreeMap::new());
    let entries = RefCell::new(BTreeMap::new());
    let result = (|| {
        if !crate::transclude::has_includes(src) {
            return Ok(src.to_owned());
        }
        let watch_base = input.parent().unwrap_or_else(|| Path::new(""));
        let base = if watch_base.as_os_str().is_empty() {
            Path::new(".")
        } else {
            watch_base
        };
        let root = base
            .canonicalize()
            .map_err(|e| format!("include sandbox root {}: {e}", base.display()))?;
        let resolver = |requested: &str, origin: &str| {
            let base = if origin == "<input>" {
                root.as_path()
            } else {
                Path::new(origin).parent().unwrap_or(&root)
            };
            let candidate = base.join(requested);
            observe_aliases(&candidate, &root, watch_base, &entries);
            let canonical = match candidate.canonicalize() {
                Ok(path) => path,
                Err(_) => {
                    if let Some(path) = missing_inside_root(&candidate, &root) {
                        dependencies
                            .borrow_mut()
                            .insert(under_base(&path, &root, watch_base), None);
                    }
                    return Ok(None);
                }
            };
            if !canonical.starts_with(&root) {
                return Err(format!(
                    "include_escape: {} leaves the document root {}",
                    candidate.display(),
                    root.display()
                ));
            }
            // Content and alias identity are separate dependencies. Replacing
            // a symlink can change nested include origins even when the two
            // target files have identical content. Keep the caller's directory
            // prefix (e.g. macOS `/var/...` before `/private/var/...` expansion)
            // so watch events and root/image dependencies share one path spelling.
            let watched = under_base(&canonical, &root, watch_base);
            dependencies.borrow_mut().insert(watched.clone(), None);
            let metadata = std::fs::metadata(&canonical)
                .map_err(|e| format!("include_read: {}: {e}", candidate.display()))?;
            if !metadata.is_file() {
                return Err(format!(
                    "include_read: {} is not a regular file",
                    candidate.display()
                ));
            }
            if metadata.len() > max_bytes {
                return Err(format!(
                    "include_oversize: {} is {} bytes, over the {max_bytes}-byte input cap",
                    candidate.display(),
                    metadata.len()
                ));
            }
            let file = std::fs::File::open(&canonical)
                .map_err(|e| format!("include_read: {}: {e}", candidate.display()))?;
            let metadata = file
                .metadata()
                .map_err(|e| format!("include_read: {}: {e}", candidate.display()))?;
            if !metadata.is_file() {
                return Err(format!(
                    "include_read: {} is not a regular file",
                    candidate.display()
                ));
            }
            if metadata.len() > max_bytes {
                return Err(format!(
                    "include_oversize: {} is {} bytes, over the {max_bytes}-byte input cap",
                    candidate.display(),
                    metadata.len()
                ));
            }
            let mut bytes = Vec::new();
            file.take(max_bytes.saturating_add(1))
                .read_to_end(&mut bytes)
                .map_err(|e| format!("include_read: {}: {e}", candidate.display()))?;
            if bytes.len() as u64 > max_bytes {
                return Err(format!(
                    "include_oversize: {} exceeds the {max_bytes}-byte input cap",
                    candidate.display()
                ));
            }
            let fingerprint = Fingerprint {
                len: bytes.len() as u64,
                hash: bytes.iter().fold(super::FNV_OFFSET, |hash, byte| {
                    (hash ^ u64::from(*byte)).wrapping_mul(super::FNV_PRIME)
                }),
            };
            dependencies.borrow_mut().insert(watched, Some(fingerprint));
            let source = String::from_utf8(bytes).map_err(|_| {
                format!("include_invalid_utf8: {} is not UTF-8", canonical.display())
            })?;
            Ok(Some((source, canonical.to_string_lossy().into_owned())))
        };
        let budget = usize::try_from(max_bytes)
            .unwrap_or(usize::MAX)
            .min(crate::transclude::DEFAULT_MAX_EXPANDED_BYTES);
        let expanded = crate::transclude::expand_includes_mapped_with_limit_and_profile(
            src, "<input>", &resolver, budget, profile,
        )
        .map_err(|e| e.to_string())?;
        crate::cli::source_origins::rebase_destinations_with_profile(
            expanded,
            "__fmd_input__.md",
            |origin| {
                if origin == "<input>" {
                    return Some("__fmd_input__.md".into());
                }
                let relative = Path::new(origin).strip_prefix(&root).ok()?;
                relative
                    .components()
                    .map(|component| component.as_os_str().to_str())
                    .collect::<Option<Vec<_>>>()
                    .map(|parts| parts.join("/"))
            },
            budget,
            profile,
        )
    })();
    Expansion {
        result,
        dependencies: dependencies.into_inner(),
        entries: entries.into_inner(),
    }
}

fn under_base(path: &Path, root: &Path, watch_base: &Path) -> PathBuf {
    path.strip_prefix(root)
        .map_or_else(|_| path.to_path_buf(), |relative| watch_base.join(relative))
}

fn observe_aliases(
    candidate: &Path,
    root: &Path,
    watch_base: &Path,
    entries: &RefCell<BTreeMap<PathBuf, Option<Fingerprint>>>,
) {
    let Ok(relative) = candidate.strip_prefix(root) else {
        return;
    };
    let mut prefix = root.to_path_buf();
    for component in relative.components() {
        prefix.push(component);
        if std::fs::symlink_metadata(&prefix).is_ok_and(|metadata| metadata.is_symlink()) {
            entries.borrow_mut().insert(
                under_base(&prefix, root, watch_base),
                super::fingerprint_entry(&prefix),
            );
        }
        // Stop before inspecting descendants through an escaping alias. The
        // symlink entry itself is sufficient to notice an in-root repair.
        match prefix.canonicalize() {
            Ok(path) if path.starts_with(root) => {}
            _ => break,
        }
    }
}

/// A missing leaf may be watched, but never through an escaping parent or
/// symlink. Finding the nearest existing ancestor also supports a new directory.
fn missing_inside_root(candidate: &Path, root: &Path) -> Option<PathBuf> {
    let mut normalized = PathBuf::new();
    for component in candidate.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            component => normalized.push(component.as_os_str()),
        }
    }
    if !normalized.starts_with(root) {
        return None;
    }
    let mut existing = candidate;
    while !existing.exists() {
        existing = existing.parent()?;
    }
    existing
        .canonicalize()
        .ok()?
        .starts_with(root)
        .then(|| candidate.to_path_buf())
}
