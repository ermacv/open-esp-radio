use super::*;
use oer_tools_os_durable::{Errno, Fault, Memory, Operation};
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
fn an_output_s_lease_is_exclusive_and_lies_beside_it() {
    let output = Path::new("/checkout/target/fw/station");
    let request = lease_request(output).unwrap();
    // One build holds the output: a second is refused, not admitted beside it.
    assert_eq!(request.mode, Mode::Exclusive);
    assert_eq!(request.moved, Moved::Checkout);
    let lease = request.path;
    // Beside the output, not in it: a build empties its output.
    assert_eq!(lease, Path::new("/checkout/target/fw/.station.build.lease"));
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
    let profile = oer_tools_chip_facts::tracked::ids()
        .into_iter()
        .map(|id| oer_tools_chip_profile::Profile::tracked(id).unwrap())
        .find(|profile| profile.facts.flash.is_some())
        .unwrap();
    let flash = oer_tools_image_bundle::FlashOffsets::of(profile.facts.flash.as_ref().unwrap());
    oer_tools_image_bundle::ImageBundle::new(
        directory,
        &profile,
        flash,
        crate::tests::package_build(),
    )
}

#[test]
fn a_build_starts_in_its_emptied_output_and_releases_its_lease_once_published() {
    let fs = Memory::new();
    let output = Path::new("/target/fw/station");
    // A failed build's files, with its log, are there.
    fs.put(&output.join("build.log"), b"failed").unwrap();
    let held = lease(output);
    let released = Rc::clone(&held.hold.0);
    assert_eq!(held.output(), output);
    let build = Building::begin(&fs, held).unwrap();
    assert_eq!(build.directory(), output);
    assert!(fs.names(output).unwrap().is_empty());
    assert_eq!(released.get(), 0);
    let bundle = staged(&fs, output);
    let published = build.publish(&fs, bundle).unwrap();
    assert_eq!(published.directory, output);
    assert_eq!(
        oer_tools_image_bundle::ImageBundle::load(&fs, output).unwrap(),
        published
    );
    assert_eq!(released.get(), 1);
    // Written in place: nothing is renamed into the output.
    assert!(fs.asked(Operation::Rename).is_empty());
}

#[test]
fn a_refused_publication_leaves_no_bundle_and_ends_its_lease_without_a_release() {
    let fs = Memory::new();
    let output = Path::new("/target/fw/station");
    let first = Building::begin(&fs, lease(output)).unwrap();
    let bundle = staged(&fs, first.directory());
    first.publish(&fs, bundle).unwrap();
    let held = lease(output);
    let released = Rc::clone(&held.hold.0);
    let second = Building::begin(&fs, held).unwrap();
    // A bundle that names a file its output does not hold is refused
    // before its manifest is written.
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
    // The output holds the failed build's files and no manifest: nothing
    // loads until the next build writes it again.
    assert_eq!(
        fs.kind(&output.join(oer_tools_image_bundle::MANIFEST))
            .unwrap(),
        None
    );
    assert!(oer_tools_image_bundle::ImageBundle::load(&fs, output).is_err());
    let third = Building::begin(&fs, lease(output)).unwrap();
    let bundle = staged(&fs, third.directory());
    let published = third.publish(&fs, bundle).unwrap();
    assert_eq!(
        oer_tools_image_bundle::ImageBundle::load(&fs, output).unwrap(),
        published
    );
}

#[test]
fn a_refused_start_ends_its_lease_without_a_release() {
    let output = Path::new("/target/fw/station");
    // The failed build's output cannot be emptied: it stays, with its log.
    let fs = Memory::new();
    fs.put(&output.join("build.log"), b"failed").unwrap();
    fs.fail(Operation::RemoveDirAll, Fault::Refuse(Errno::ACCESS));
    let held = lease(output);
    let released = Rc::clone(&held.hold.0);
    assert!(Building::begin(&fs, held).is_err());
    assert_eq!(released.get(), 0);
    assert_eq!(fs.read(&output.join("build.log")).unwrap(), b"failed");
    // The output cannot be made: there is none.
    let fs = Memory::new();
    fs.fail(Operation::CreateDir, Fault::Refuse(Errno::ACCESS));
    let held = lease(output);
    let released = Rc::clone(&held.hold.0);
    assert!(Building::begin(&fs, held).is_err());
    assert_eq!(released.get(), 0);
    assert_eq!(fs.kind(output).unwrap(), None);
}
