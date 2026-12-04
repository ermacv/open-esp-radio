use super::*;
use oer_tools_os_durable::{Errno, Fault, Kind, Memory, Operation};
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
fn a_compile_cache_is_used_by_one_build_at_a_time_through_its_own_lock() {
    let cache = Path::new("/checkout/target/fw/plain");
    assert_eq!(
        crate::compiler::compile_cache_request(cache),
        Request {
            path: cache.join("build.lock"),
            mode: Mode::Exclusive,
            moved: Moved::Checkout,
        }
    );
    assert_ne!(
        crate::compiler::compile_cache_request(cache).path,
        crate::compiler::compile_cache_request(Path::new("/checkout/target/fw/traced")).path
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
    // Each slot is exclusive, and the build root's variables place it.
    assert_eq!(
        slot_request(directory, 3),
        Request {
            path: vec![
                directory.join("0.lock"),
                directory.join("1.lock"),
                directory.join("2.lock")
            ],
            mode: Mode::Exclusive,
            moved: Moved::Variables(&crate::compiler::BUILD_ROOT_VARIABLES),
        }
    );
    assert!(slot_request(directory, 0).path.is_empty());
}

#[test]
fn an_output_s_lease_is_exclusive_and_lies_beside_its_staging_directory() {
    let output = Path::new("/checkout/target/fw/station");
    let request = lease_request(output).unwrap();
    // One build holds the output: a second is refused, not admitted beside it.
    assert_eq!(request.mode, Mode::Exclusive);
    assert_eq!(request.moved, Moved::Checkout);
    let lease = request.path;
    assert_eq!(lease, Path::new("/checkout/target/fw/.station.build.lease"));
    assert_eq!(
        lease.parent(),
        oer_tools_image_bundle::staging_directory(output)
            .unwrap()
            .parent()
    );
    assert_ne!(
        lease_request(Path::new("/checkout/target/fw/probe"))
            .unwrap()
            .path,
        lease
    );
    assert!(lease_request(Path::new("/")).is_err());
}

#[test]
fn a_held_output_is_refused_with_its_path_and_the_next_step() {
    let output = Path::new("/checkout/target/fw/station");
    let refusal = OutputHeld::of(output);
    assert_eq!(refusal.output, output);
    // A reader prints the boxed refusal as the refusal itself renders.
    let boxed: Box<dyn std::error::Error + Send + Sync> = refusal.into();
    assert_eq!(
        boxed.to_string(),
        "another build holds /checkout/target/fw/station: run this build again once that \
         build ends"
    );
    assert_eq!(boxed.downcast_ref(), Some(&OutputHeld::of(output)));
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

#[test]
fn a_refused_start_keeps_what_was_there_and_ends_its_lease_without_a_release() {
    let output = Path::new("/target/fw/station");
    let staging = oer_tools_image_bundle::staging_directory(output).unwrap();
    // The failed build's staging directory cannot be removed: it stays,
    // with its log.
    let fs = Memory::new();
    fs.put(&staging.join("build.log"), b"failed").unwrap();
    fs.fail(Operation::RemoveDirAll, Fault::Refuse(Errno::ACCESS));
    let held = lease(output);
    let released = Rc::clone(&held.hold.0);
    assert!(Staging::begin(&fs, held).is_err());
    assert_eq!(released.get(), 0);
    assert_eq!(fs.read(&staging.join("build.log")).unwrap(), b"failed");
    // The staging directory cannot be made: there is none.
    let fs = Memory::new();
    fs.fail(Operation::CreateDir, Fault::Refuse(Errno::ACCESS));
    let held = lease(output);
    let released = Rc::clone(&held.hold.0);
    assert!(Staging::begin(&fs, held).is_err());
    assert_eq!(released.get(), 0);
    assert_eq!(fs.kind(&staging).unwrap(), None);
    // Neither touched an output.
    assert_eq!(fs.kind(output).unwrap(), None);
}

#[test]
fn a_publication_that_fails_between_its_renames_leaves_the_old_bundle_aside_and_no_output() {
    let fs = Memory::new();
    let output = Path::new("/target/fw/station");
    let first = Staging::begin(&fs, lease(output)).unwrap();
    let bundle = staged(&fs, first.directory());
    let published = first.publish(&fs, bundle).unwrap();
    let held = lease(output);
    let released = Rc::clone(&held.hold.0);
    let second = Staging::begin(&fs, held).unwrap();
    let staging = second.directory().to_owned();
    let bundle = staged(&fs, &staging);
    // The manifest's rename and the old bundle's rename aside pass; the
    // staging directory's rename into the output fails.
    let renames = fs.asked(Operation::Rename).len();
    fs.fail_after(Operation::Rename, 2, Fault::Refuse(Errno::IO));
    assert!(second.publish(&fs, bundle).is_err());
    let asked = fs.asked(Operation::Rename);
    let replaced = Path::new("/target/fw/.station.replaced");
    assert_eq!(asked.get(renames + 1), Some(&output.to_path_buf()));
    assert_eq!(asked.get(renames + 2), Some(&staging));
    fs.heal();
    // No output; the old bundle lies aside whole, the new one in staging,
    // and the hold ends unreleased.
    assert_eq!(released.get(), 0);
    assert_eq!(fs.kind(output).unwrap(), None);
    // The old bundle loads where it lies aside (its digests hold): the same
    // segments, by offset and name.
    let segments = |bundle: &oer_tools_image_bundle::ImageBundle| {
        bundle
            .segments()
            .into_iter()
            .map(|segment| {
                (
                    segment.offset,
                    segment.file.file_name().map(ToOwned::to_owned),
                )
            })
            .collect::<Vec<_>>()
    };
    let aside = oer_tools_image_bundle::ImageBundle::load(&fs, replaced).unwrap();
    assert_eq!(segments(&aside), segments(&published));
    assert!(oer_tools_image_bundle::ImageBundle::load(&fs, &staging).is_ok());
}
