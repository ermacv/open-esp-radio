//! Build exclusion: one mechanism, the foundation's advisory file lock
//! ([`oer_tools_os_process::lock::FileLock`]), for every place builds must not
//! overlap.
//!
//! - [`Lease`]: one build owns a bundle's output; a second build of it
//!   fails at once. Its [`Staging`] does the build's directory work in the
//!   file system its caller passes;
//! - a checkout's compile cache ([`crate::compile_cache`]) is used by one
//!   build at a time, from its Cargo run until its outputs are copied out,
//!   the next waiting for it ([`crate::compiler::lock_compile_cache`]);
//! - [`slot`]: the host-wide limit on concurrent image compilations, one of
//!   a fixed number of lock files;
//! - the ESP-IDF cache: exclusive while its tree and tools change, shared
//!   while builds read them.
//!
//! The lock is the kernel's `flock`: released when its owner exits, however
//! it exits, so a crashed build never leaves a stale lock behind.
use crate::Result;
use oer_tools_os_durable::{FileSystem, create_directories, jsonl::Durability};
use oer_tools_os_process::lock::{FileLock, Mode, Moved};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// One of the host's image compilation slots below `directory`: each holds
/// one runtime build's fat LTO, about 1.5 GB and one core for minutes, and
/// parallel builds of several checkouts otherwise pushed the host into
/// swap. Waits for a free slot. The thin line of [`slots`] and
/// [`slot_paths`]: it asks the host for its cores and its memory.
pub fn slot(directory: &Path) -> Result<FileLock> {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let count = slots(cores, fs::read_to_string("/proc/meminfo").ok().as_deref());
    FileLock::wait_any(
        &slot_paths(directory, count),
        Mode::Exclusive,
        Moved::Variables(&crate::compiler::BUILD_ROOT_VARIABLES),
        || eprintln!("waiting for one of the host's {count} image build slots"),
    )
}

/// The lock files of `count` slots below `directory`.
fn slot_paths(directory: &Path, count: usize) -> Vec<PathBuf> {
    (0..count)
        .map(|slot| directory.join(format!("{slot}.lock")))
        .collect()
}

/// Image compilations a host of `cores` and the memory `meminfo` names
/// (`/proc/meminfo`'s text, 4 GB where it is unknown) runs at once: half
/// its cores, and no more than its memory holds at 2 GB each, at least one.
fn slots(cores: usize, meminfo: Option<&str>) -> usize {
    let memory_gb = meminfo
        .and_then(|info| {
            info.lines()
                .find_map(|line| line.strip_prefix("MemTotal:"))
                .and_then(|kb| {
                    kb.trim()
                        .trim_end_matches("kB")
                        .trim()
                        .parse::<usize>()
                        .ok()
                })
        })
        .map_or(4, |kb| kb >> 20);
    (cores / 2).min(memory_gb / 2).max(1)
}

pub(crate) mod sealed {
    /// The closed set of [`super::Hold`]s: this crate's.
    pub trait Sealed {}
}

/// What holds a bundle's output for its one build while the build runs: in
/// production the kernel's lock of the output's lease file ([`lease`]),
/// released when its owner exits, however it exits.
pub trait Hold: sealed::Sealed {
    /// End the hold; its failure is the answer.
    fn release(self) -> Result<()>;
}

impl sealed::Sealed for FileLock {}

impl Hold for FileLock {
    fn release(self) -> Result<()> {
        Ok(FileLock::release(self)?)
    }
}

/// The one build of the bundle in its output: a [`Staging`] is made from
/// it alone, so a build writes only an output it holds.
pub struct Lease<H: Hold> {
    output: PathBuf,
    hold: H,
}

impl<H: Hold> Lease<H> {
    /// The lease of `output` that `hold` holds.
    pub(crate) fn of(output: &Path, hold: H) -> Self {
        Self {
            output: output.to_owned(),
            hold,
        }
    }

    /// The output the lease holds.
    pub fn output(&self) -> &Path {
        &self.output
    }
}

/// Take the lease of `output`; fails at once while another build holds
/// it. The thin line to the kernel's lock of [`lease_file`].
pub fn lease(output: &Path) -> Result<Lease<FileLock>> {
    let path = lease_file(output)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let hold = FileLock::try_acquire(&path, Mode::Exclusive, Moved::Checkout)?
        .ok_or_else(|| format!("another build owns {}", output.display()))?;
    Ok(Lease::of(output, hold))
}

/// The lease file of `output`: beside its staging directory, so a lease
/// outlives the directory a build replaces. Every output a build stages is
/// in a checkout's `target/` (`images::output`, `probe::target_dir`).
fn lease_file(output: &Path) -> Result<PathBuf> {
    let directory = oer_tools_image_bundle::staging_directory(output)?;
    let parent = directory
        .parent()
        .ok_or("a staging directory has a parent")?;
    let name = output
        .file_name()
        .ok_or("an output names a directory")?
        .to_string_lossy();
    Ok(parent.join(format!(".{name}.build.lease")))
}

/// One build of the bundle in its lease's output, its only one: the build
/// fills the staging directory, a sibling of the output, and
/// [`Staging::publish`] moves it into place once the whole build succeeded.
/// A build that fails leaves the bundle published before untouched and its
/// staging directory, with its build log, until the next build of the
/// output starts.
pub struct Staging<H: Hold> {
    lease: Lease<H>,
    directory: PathBuf,
}

impl<H: Hold> Staging<H> {
    /// Start the build `lease` holds in `fs`: an empty staging directory.
    /// A refusal releases the lease as its owner drops it.
    pub fn begin(fs: &dyn FileSystem, lease: Lease<H>) -> Result<Self> {
        let directory = oer_tools_image_bundle::staging_directory(&lease.output)?;
        oer_tools_image_bundle::remove_directory(fs, &directory)?;
        create_directories(fs, &directory, Durability::Cached)?;
        Ok(Self { lease, directory })
    }

    /// Where the build writes the bundle's files.
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// Publish `bundle`, built in [`Staging::directory`], in `fs` as the
    /// bundle in the output, then release the build's lease. The published
    /// bundle stands whatever the release answers: its failure is reported
    /// beside it.
    pub fn publish(
        self,
        fs: &dyn FileSystem,
        bundle: oer_tools_image_bundle::ImageBundle,
    ) -> Result<oer_tools_image_bundle::ImageBundle> {
        let Self {
            lease: Lease { output, hold },
            ..
        } = self;
        let published = bundle.publish(fs, &output)?;
        if let Err(error) = hold.release() {
            eprintln!(
                "the bundle {} is published; its lock was not released: {error}",
                output.display()
            );
        }
        Ok(published)
    }
}

#[cfg(test)]
pub(crate) mod tests;
