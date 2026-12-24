//! Moving an unpacked tree into the package folder (RD-1650-06), in two steps: [`plan_merge`]
//! decides where everything goes and writes nothing, [`MergePlan::carry_out`] moves it. The
//! caller records in between which files are the archive's, so that a later run over the same
//! archive knows its own files, whole or not, from those of another.
//!
//! A file replaces a file of its name, and a folder is merged with one of its name. What brings a
//! name that is taken by something it must not replace gets the next free one instead: a part of
//! an archive of the package, a PAR2 file, a file another archive of the package put there, a folder
//! where a file is brought, anything but a folder where a folder is brought. A file that holds the
//! same bytes as the other archive's needs no second copy.

use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{BufRead as _, BufReader},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};

/// One entry of an archive that is stored under another name, because its own was taken.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct RenamedEntry {
    /// Its path in the archive.
    pub from: PathBuf,
    /// Its path below the folder the archive was unpacked into.
    pub to: PathBuf,
}

/// What an archive put into its folder.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Placed {
    /// The files, by their path below that folder. One that was there already with the same bytes,
    /// from another archive, is not among them.
    pub files: Vec<PathBuf>,
    /// The folders that were not there before, by their path below that folder.
    pub folders: Vec<PathBuf>,
    /// Those of `files` whose place a file had that was not the archive's own from an earlier run.
    pub replaced: Vec<PathBuf>,
    pub renamed: Vec<RenamedEntry>,
    /// The files that stand for one of the archive's: they were there with the same bytes, so its
    /// own was not moved. They are not the archive's, and all that is left of it once it goes.
    pub already: Vec<PathBuf>,
}

/// What is known about the folder a tree is moved into.
#[derive(Clone, Debug, Default)]
pub struct MergeContext {
    /// The files that no content replaces: the volumes the tree was unpacked from, those of the
    /// package's other archives and its PAR2 files. One that is not there is no obstacle.
    pub needed: Vec<PathBuf>,
    /// What an earlier run over the same archive put there, or was about to.
    pub own: Placed,
    /// The files the package's other archives put there, by their path below the folder.
    pub others: Vec<PathBuf>,
}

/// Where every entry of an unpacked tree goes.
#[derive(Debug)]
pub struct MergePlan {
    staging: PathBuf,
    moves: Vec<(PathBuf, PathBuf)>,
    placed: Placed,
}

impl MergePlan {
    /// What will be the archive's once the plan is carried out.
    #[must_use]
    pub fn placed(&self) -> &Placed {
        &self.placed
    }

    /// Moves the tree and removes its staging directory. Blocking.
    ///
    /// # Errors
    ///
    /// A move that failed; what was moved before it stays in place, the rest in staging.
    pub fn carry_out(self) -> Result<Placed> {
        for (source, target) in &self.moves {
            if fs::symlink_metadata(target).is_ok_and(|existing| !existing.is_dir()) {
                fs::remove_file(target)?;
            }
            fs::rename(source, target)
                .with_context(|| format!("move {} into package folder", source.display()))?;
        }
        let _ = fs::remove_dir_all(&self.staging);
        Ok(self.placed)
    }
}

/// Decides where every entry of `staging` goes in `destination`. Blocking; nothing is written.
///
/// # Errors
///
/// When one of the two cannot be read.
pub fn plan_merge(staging: &Path, destination: &Path, context: &MergeContext) -> Result<MergePlan> {
    let replaced: HashSet<&PathBuf> = context.own.replaced.iter().collect();
    let mut planner = Planner {
        staging,
        destination,
        needed: &context.needed,
        own: Claims::new(&context.own.files),
        own_new: Claims::new(
            context
                .own
                .files
                .iter()
                .filter(|file| !replaced.contains(file)),
        ),
        others: Claims::new(&context.others),
        earlier: context
            .own
            .renamed
            .iter()
            .map(|entry| (entry.from.as_path(), entry.to.as_path()))
            .collect(),
        own_folders: context.own.folders.iter().map(PathBuf::as_path).collect(),
        given: HashSet::new(),
        moves: Vec::new(),
        placed: Placed::default(),
    };
    planner.folder(staging, destination)?;
    let Planner {
        moves, mut placed, ..
    } = planner;
    placed.files.sort();
    placed.folders.sort();
    placed.replaced.sort();
    placed.renamed.sort();
    placed.already.sort();
    Ok(MergePlan {
        staging: staging.to_path_buf(),
        moves,
        placed,
    })
}

/// Files somebody put into the folder, found by the name they have there.
struct Claims<'a>(HashMap<String, Vec<&'a Path>>);

impl<'a> Claims<'a> {
    fn new(files: impl IntoIterator<Item = &'a PathBuf>) -> Self {
        let mut by_name: HashMap<String, Vec<&Path>> = HashMap::new();
        for file in files {
            by_name.entry(folded(file)).or_default().push(file);
        }
        Self(by_name)
    }

    /// Whether what lies at `path` below `destination` is one of them, also by its name in other
    /// case where the file system does not look at the case.
    fn hold(&self, path: &Path, destination: &Path) -> Result<bool> {
        let Some(files) = self.0.get(&folded(path)) else {
            return Ok(false);
        };
        if files.contains(&path) {
            return Ok(true);
        }
        for file in files {
            if rd_files::same_entry(&destination.join(path), &destination.join(file))? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn folded(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/").to_lowercase()
}

fn last_name(path: &Path) -> String {
    folded(Path::new(path.file_name().unwrap_or_default()))
}

struct Planner<'a> {
    staging: &'a Path,
    destination: &'a Path,
    needed: &'a [PathBuf],
    own: Claims<'a>,
    /// Those of `own` that replaced nothing when they came.
    own_new: Claims<'a>,
    others: Claims<'a>,
    /// The folders an earlier run created, or was about to.
    own_folders: HashSet<&'a Path>,
    /// The other names an earlier run gave, by the path in the archive.
    earlier: HashMap<&'a Path, &'a Path>,
    /// The other names given in this plan.
    given: HashSet<PathBuf>,
    moves: Vec<(PathBuf, PathBuf)>,
    placed: Placed,
}

/// One entry of the unpacked tree and the folder it is to go into.
struct Incoming<'a> {
    source: &'a Path,
    name: &'a str,
    is_dir: bool,
    folder: &'a Path,
    /// The names the archive brings into that folder itself, so none of them is given to another
    /// entry.
    brought: &'a HashSet<String>,
}

enum Place {
    At(PathBuf),
    /// The other archive's file there holds the same bytes.
    Already(PathBuf),
}

impl Planner<'_> {
    fn folder(&mut self, from: &Path, to: &Path) -> Result<()> {
        let entries = fs::read_dir(from)?.collect::<std::io::Result<Vec<_>>>()?;
        let brought: HashSet<String> = entries
            .iter()
            .map(|entry| entry.file_name().to_string_lossy().to_lowercase())
            .collect();
        for entry in &entries {
            let source = entry.path();
            let name = entry.file_name();
            let shown = name.to_string_lossy();
            let is_dir = entry.file_type()?.is_dir();
            let wanted = to.join(&name);
            let place = self.place_for(
                &wanted,
                &Incoming {
                    source: &source,
                    name: &shown,
                    is_dir,
                    folder: to,
                    brought: &brought,
                },
            )?;
            let (target, moves) = match place {
                Place::At(target) => (target, true),
                Place::Already(target) => (target, false),
            };
            if target != wanted {
                self.placed.renamed.push(RenamedEntry {
                    from: source.strip_prefix(self.staging)?.to_path_buf(),
                    to: self.below(&target)?.to_path_buf(),
                });
                self.given.insert(target.clone());
            }
            if !moves {
                let file = self.below(&target)?.to_path_buf();
                self.placed.already.push(file);
                continue;
            }
            if is_dir && fs::symlink_metadata(&target).is_ok_and(|existing| existing.is_dir()) {
                let folder = self.below(&target)?.to_path_buf();
                if self.own_folders.contains(folder.as_path()) {
                    self.placed.folders.push(folder);
                }
                self.folder(&source, &target)?;
                continue;
            }
            if !is_dir && self.replaces(&target)? {
                let file = self.below(&target)?.to_path_buf();
                self.placed.replaced.push(file);
            }
            self.claim(&source, is_dir, &target)?;
            self.moves.push((source, target));
        }
        Ok(())
    }

    /// Whether a file at `target` is replaced that is not the archive's own.
    fn replaces(&self, target: &Path) -> Result<bool> {
        match fs::symlink_metadata(target) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            _ => Ok(!self.own_new.hold(self.below(target)?, self.destination)?),
        }
    }

    fn below<'p>(&self, target: &'p Path) -> Result<&'p Path> {
        Ok(target.strip_prefix(self.destination)?)
    }

    /// Notes the file, or the folder with everything in it, that will lie at `target`.
    fn claim(&mut self, source: &Path, is_dir: bool, target: &Path) -> Result<()> {
        if !is_dir {
            let file = self.below(target)?.to_path_buf();
            self.placed.files.push(file);
            return Ok(());
        }
        let folder = self.below(target)?.to_path_buf();
        self.placed.folders.push(folder);
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            self.claim(
                &entry.path(),
                entry.file_type()?.is_dir(),
                &target.join(entry.file_name()),
            )?;
        }
        Ok(())
    }

    fn place_for(&self, wanted: &Path, incoming: &Incoming<'_>) -> Result<Place> {
        if let Some(target) = self.earlier_place(incoming)? {
            return Ok(Place::At(target));
        }
        let Ok(existing) = fs::symlink_metadata(wanted) else {
            return Ok(Place::At(wanted.to_path_buf()));
        };
        if incoming.is_dir {
            return if existing.is_dir() {
                Ok(Place::At(wanted.to_path_buf()))
            } else {
                self.other_name(incoming)
            };
        }
        // A link to a folder is one for whoever looks into the package.
        let is_folder = fs::metadata(wanted).is_ok_and(|leads_to| leads_to.is_dir());
        if is_folder {
            return self.other_name(incoming);
        }
        if self.is_needed(wanted)? {
            // Content that took the name of a deleted volume in an earlier run looks like that
            // volume now; it is the archive's own if the record and the bytes say so.
            let own = self.own.hold(self.below(wanted)?, self.destination)?
                && same_bytes(incoming.source, wanted)?;
            return if own {
                Ok(Place::At(wanted.to_path_buf()))
            } else {
                self.other_name(incoming)
            };
        }
        if !self.others.hold(self.below(wanted)?, self.destination)? {
            return Ok(Place::At(wanted.to_path_buf()));
        }
        if existing.is_file() && same_bytes(incoming.source, wanted)? {
            return Ok(Place::Already(wanted.to_path_buf()));
        }
        self.other_name(incoming)
    }

    /// The other name an earlier run gave the entry, while what it put there is still there. So a
    /// second run adds no second copy, also when the entry's own name is free by now.
    fn earlier_place(&self, incoming: &Incoming<'_>) -> Result<Option<PathBuf>> {
        let Some(to) = self
            .earlier
            .get(incoming.source.strip_prefix(self.staging)?)
        else {
            return Ok(None);
        };
        let target = self.destination.join(to);
        if target.parent() != Some(incoming.folder) {
            return Ok(None);
        }
        let Ok(existing) = fs::symlink_metadata(&target) else {
            return Ok(None);
        };
        let still_there = if incoming.is_dir {
            existing.is_dir()
        } else {
            existing.is_file() && self.is_own(&target)?
        };
        Ok(still_there.then_some(target))
    }

    /// Whether an earlier run put the file at `target` there and it is nobody else's: it may be
    /// replaced, whole or cut short by a stop.
    fn is_own(&self, target: &Path) -> Result<bool> {
        let below = self.below(target)?;
        Ok(self.own.hold(below, self.destination)?
            && !self.others.hold(below, self.destination)?
            && !self.is_needed(target)?)
    }

    fn is_needed(&self, target: &Path) -> Result<bool> {
        // Only a file of that name is asked for, under the name given or the one the file system
        // keeps: a rerun meets every file of the package, and each question reads the disk.
        let spelled = dunce::canonicalize(target).ok();
        let names = [Some(target), spelled.as_deref()].map(|path| path.map(last_name));
        for file in self.needed {
            if names.contains(&Some(last_name(file)))
                && rd_files::same_entry(target, file).with_context(|| {
                    format!("compare {} with {}", target.display(), file.display())
                })?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The first numbered name that is free, is the archive's own from an earlier run, or holds
    /// the same: a folder, or a file with the same bytes.
    fn other_name(&self, incoming: &Incoming<'_>) -> Result<Place> {
        let safe = rd_files::sanitize_file_name(incoming.name);
        let names: Box<dyn Iterator<Item = String>> = if incoming.is_dir {
            Box::new(rd_files::numbered_folder_names(&safe))
        } else {
            Box::new(rd_files::numbered_file_names(&safe))
        };
        for name in names {
            let target = incoming.folder.join(&name);
            if incoming.brought.contains(&name.to_lowercase()) || self.given.contains(&target) {
                continue;
            }
            let existing = match fs::symlink_metadata(&target) {
                Ok(existing) => existing,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(Place::At(target));
                }
                Err(error) => {
                    return Err(error).with_context(|| format!("look for {}", target.display()));
                }
            };
            if incoming.is_dir {
                if existing.is_dir() {
                    return Ok(Place::At(target));
                }
                continue;
            }
            if !existing.is_file() || self.is_needed(&target)? {
                continue;
            }
            if self.is_own(&target)? {
                return Ok(Place::At(target));
            }
            if same_bytes(incoming.source, &target)? {
                return Ok(Place::Already(target));
            }
        }
        bail!("no free name for {} in the package folder", incoming.name)
    }
}

fn same_bytes(one: &Path, other: &Path) -> Result<bool> {
    let compare = || -> std::io::Result<bool> {
        const BUFFER: usize = 256 * 1024;
        let (one, other) = (fs::File::open(one)?, fs::File::open(other)?);
        if one.metadata()?.len() != other.metadata()?.len() {
            return Ok(false);
        }
        let mut one = BufReader::with_capacity(BUFFER, one);
        let mut other = BufReader::with_capacity(BUFFER, other);
        loop {
            let (left, right) = (one.fill_buf()?, other.fill_buf()?);
            let read = left.len().min(right.len());
            if read == 0 {
                return Ok(left.is_empty() && right.is_empty());
            }
            if left[..read] != right[..read] {
                return Ok(false);
            }
            one.consume(read);
            other.consume(read);
        }
    };
    compare().with_context(|| format!("compare {} with {}", one.display(), other.display()))
}
