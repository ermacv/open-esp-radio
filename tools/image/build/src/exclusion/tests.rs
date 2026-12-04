use super::*;
use oer_tools_os_durable::{Kind, Memory};
use std::{cell::Cell, rc::Rc};

/// A build's hold in a test: it holds nothing of the host and counts its
/// releases. The kernel's exclusion of a [`FileLock`] is held by
/// `oer-tools-os-process`'s lock tests.
pub(crate) struct Held(Rc<Cell<u32>>);

impl sealed::Sealed for Held {}

impl Hold for Held {
    fn release(self) -> Result<()> {
        self.0.set(self.0.get() + 1);
        Ok(())
    }
}

/// The lease of `output` a test's build holds.
pub(crate) fn lease(output: &Path) -> Lease<Held> {
    Lease::of(output, Held(Rc::default()))
}

#[test]
fn each_compile_cache_has_its_own_lock_inside_it() {
    let cache = Path::new("/checkout/target/fw/plain");
    assert_eq!(
        crate::compiler::compile_cache_lock(cache),
        cache.join("build.lock")
    );
    assert_ne!(
        crate::compiler::compile_cache_lock(cache),
        crate::compiler::compile_cache_lock(Path::new("/checkout/target/fw/traced"))
    );
}

#[test]
fn the_host_s_slots_are_half_its_cores_within_its_memory() {
    let meminfo = |kb: usize| format!("MemFree: 1 kB\nMemTotal:   {kb} kB\n");
    // Half the cores, while the memory holds 2 GB each.
    assert_eq!(slots(8, Some(&meminfo(64 << 20))), 4);
    // The memory limits: 8 GB hold four.
    assert_eq!(slots(32, Some(&meminfo(8 << 20))), 4);
    // Unknown or unreadable memory counts as 4 GB.
    assert_eq!(slots(32, None), 2);
    assert_eq!(slots(32, Some("MemTotal: many kB\n")), 2);
    assert_eq!(slots(32, Some("")), 2);
    // A host always has one.
    assert_eq!(slots(1, Some(&meminfo(64 << 20))), 1);
    assert_eq!(slots(8, Some(&meminfo(1 << 20))), 1);
}

#[test]
fn a_build_slot_is_one_of_the_host_s_slots() {
    let directory = Path::new("/build-root/tokens");
    assert_eq!(
        slot_paths(directory, 3),
        [
            directory.join("0.lock"),
            directory.join("1.lock"),
            directory.join("2.lock")
        ]
    );
    assert!(slot_paths(directory, 0).is_empty());
}

#[test]
fn an_output_s_lease_lies_beside_its_staging_directory() {
    let output = Path::new("/checkout/target/fw/station");
    let lease = lease_file(output).unwrap();
    assert_eq!(lease, Path::new("/checkout/target/fw/.station.build.lease"));
    assert_eq!(
        lease.parent(),
        oer_tools_image_bundle::staging_directory(output)
            .unwrap()
            .parent()
    );
    assert_ne!(
        lease_file(Path::new("/checkout/target/fw/probe")).unwrap(),
        lease
    );
    assert!(lease_file(Path::new("/")).is_err());
}

/// A bundle of the first tracked chip with a flash map, in `directory` of
/// `fs`, with a file for each of its segments.
fn staged(fs: &Memory, directory: &Path) -> oer_tools_image_bundle::ImageBundle {
    let bundle = bundle(directory);
    for segment in bundle.segments() {
        fs.put(&segment.file, b"segment").unwrap();
    }
    bundle
}

/// An empty bundle of the first tracked chip with a flash map, in
/// `directory`.
fn bundle(directory: &Path) -> oer_tools_image_bundle::ImageBundle {
    let profile = oer_chips_family_facts::tracked::ids()
        .into_iter()
        .map(|id| oer_tools_chip_profile::Profile::tracked(id).unwrap())
        .find(|profile| profile.facts.flash.is_some())
        .unwrap();
    let flash = profile.facts.flash.clone().unwrap();
    oer_tools_image_bundle::ImageBundle::new(
        directory,
        &profile,
        flash,
        crate::tests::package_build(),
    )
}

#[test]
fn a_build_starts_empty_and_releases_its_lease_once_published() {
    let fs = Memory::new();
    let output = Path::new("/target/fw/station");
    let staging = oer_tools_image_bundle::staging_directory(output).unwrap();
    // A failed build's staging directory, with its log, is there.
    fs.put(&staging.join("build.log"), b"failed").unwrap();
    let held = lease(output);
    let released = Rc::clone(&held.hold.0);
    assert_eq!(held.output(), output);
    let build = Staging::begin(&fs, held).unwrap();
    assert_eq!(build.directory(), staging);
    assert!(fs.names(&staging).unwrap().is_empty());
    assert_eq!(released.get(), 0);
    let bundle = staged(&fs, &staging);
    let published = build.publish(&fs, bundle).unwrap();
    assert_eq!(published.directory, output);
    assert_eq!(fs.kind(output).unwrap(), Some(Kind::Directory));
    assert_eq!(released.get(), 1);
}

#[test]
fn a_refused_publication_leaves_the_published_bundle_and_ends_its_lease_without_a_release() {
    let fs = Memory::new();
    let output = Path::new("/target/fw/station");
    let first = Staging::begin(&fs, lease(output)).unwrap();
    let staging = first.directory().to_owned();
    let bundle = staged(&fs, &staging);
    let published = first.publish(&fs, bundle).unwrap();
    let held = lease(output);
    let released = Rc::clone(&held.hold.0);
    let second = Staging::begin(&fs, held).unwrap();
    // A bundle that names a file its staging directory does not hold is
    // refused before anything moves.
    let mut broken = staged(&fs, second.directory());
    broken.otadata = true;
    assert_eq!(
        fs.kind(&broken.path(oer_tools_image_bundle::files::OTADATA))
            .unwrap(),
        None
    );
    assert!(second.publish(&fs, broken).is_err());
    // The refusal drops the hold unreleased: a lock file's descriptor
    // closes, and the kernel ends its lock.
    assert_eq!(released.get(), 0);
    assert_eq!(
        oer_tools_image_bundle::ImageBundle::load(&fs, output).unwrap(),
        published
    );
}
