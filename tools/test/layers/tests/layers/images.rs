//! An image names its chip in one place, and nobody takes an image's source.

use crate::edges::{
    Deviation, Edge, ROOTS, a_form_of_the_same_image, deviation_differences, forbidden_edges,
};
use crate::roles::{Role, image_path, role};
use crate::source::path_attribute;
use crate::tree::{
    Built, Member, TREE, kind, member, packages, read_to_string, root, rust_files,
    workspace_members,
};
use oer_host_os_files::{FileSystem, Host, Kind, Memory};
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// What an image on `oer` may take besides it: what knows no chip. Its start names
/// the chip's parts by `oer` alone, in an example and in a HIL image alike; a HIL
/// image adds only the chip's HIL agent, the HIL protocol
/// and agent, its services' dictionaries and the images' library, which takes those dictionaries alone.
fn beside_the_entry(from: Role, to: Role) -> bool {
    match to {
        Role::Application | Role::Portable => true,
        Role::HilBinding => matches!(from, Role::HilImage | Role::HilLibrary),
        Role::HilPlan => from == Role::HilLibrary,
        Role::HilChipAgent | Role::HilAgent | Role::HilProtocol | Role::HilLibrary => {
            from == Role::HilImage
        }
        _ => false,
    }
}

/// An image's direct normal dependency beside `oer` that
/// [`beside_the_entry`] does not allow.
fn outside_the_entry(members: &[Member]) -> BTreeSet<Edge> {
    let application = members
        .iter()
        .filter(|member| role(&member.path) == Some(Role::Application))
        .map(|member| member.name.clone())
        .collect::<BTreeSet<_>>();
    let on_the_entry = |member: &Member| {
        matches!(
            role(&member.path),
            Some(Role::Image | Role::HilImage | Role::HilLibrary)
        ) && !member.dependencies.is_disjoint(&application)
            // A probe may use whatever it needs, over an image's start too.
            && !member.path.starts_with("hil/probes/")
    };
    forbidden_edges(members, |from, to| {
        on_the_entry(from)
            && !a_form_of_the_same_image(&from.path, &to.path)
            && match (role(&from.path), role(&to.path)) {
                (Some(from_role), Some(to_role)) => !beside_the_entry(from_role, to_role),
                _ => true,
            }
    })
}

#[test]
fn an_image_on_oer_takes_nothing_else_that_knows_a_chip() {
    let members = workspace_members();
    assert_eq!(outside_the_entry(&members), BTreeSet::new());
    for (from, to, allowed) in [
        (Role::HilImage, Role::HilChipAgent, true),
        (Role::HilImage, Role::HilBinding, true),
        (Role::HilImage, Role::HilLibrary, true),
        (Role::Image, Role::HilLibrary, false),
        (Role::HilLibrary, Role::HilBinding, true),
        (Role::HilLibrary, Role::HilPlan, true),
        (Role::HilImage, Role::HilPlan, false),
        (Role::HilLibrary, Role::HilChipAgent, false),
        (Role::HilLibrary, Role::Composition, false),
        (Role::Image, Role::Application, true),
        (Role::Image, Role::HilChipAgent, false),
        (Role::HilImage, Role::Composition, false),
        (Role::HilImage, Role::Platform, false),
        (Role::HilImage, Role::PlatformContract, false),
    ] {
        assert_eq!(beside_the_entry(from, to), allowed, "{from:?} -> {to:?}");
    }
}

/// The words of `tokens`, those in its groups too.
fn words(tokens: TokenStream, found: &mut BTreeSet<String>) {
    for token in tokens {
        match token {
            TokenTree::Group(group) => words(group.stream(), found),
            TokenTree::Ident(ident) => {
                found.insert(ident.to_string());
            }
            TokenTree::Punct(_) | TokenTree::Literal(_) => {}
        }
    }
}

/// Whether the code of `source` names one of `chips`, by the module of `oer` or by
/// a package of its own.
fn names_a_chip(source: &str, chips: &BTreeSet<String>) -> bool {
    let mut found = BTreeSet::new();
    words(source.parse().expect("Rust source"), &mut found);
    found.iter().any(|word| {
        word.split('_')
            .any(|part| chips.iter().any(|chip| chip == part))
    })
}

/// Of an image its start alone names the chip, and every other module takes what the
/// start hands over. What the images have in common has no start and names none. An image whose library begins another's has that start there, in a file
/// of the same name.
#[test]
fn an_images_start_alone_names_its_chip() {
    let root = root();
    let chips: BTreeSet<_> = std::fs::read_dir(root.join("soc/espressif"))
        .expect("the family's chips")
        .map(|entry| {
            entry
                .expect("a chip")
                .file_name()
                .into_string()
                .expect("a name")
        })
        .filter(|name| name.starts_with("esp32"))
        .collect();
    assert!(chips.contains("esp32s31"));
    let mut images = 0;
    for (path, _) in packages(&root) {
        if !path.starts_with("examples/")
            && !path.starts_with("hil/images/")
            && role(&path) != Some(Role::HilLibrary)
        {
            continue;
        }
        images += 1;
        let mut files = Vec::new();
        rust_files(&root.join(&path).join("src"), &mut files);
        let naming: Vec<_> = files
            .iter()
            .filter(|file| {
                let source = std::fs::read_to_string(file).expect("a source");
                names_a_chip(&source, &chips)
            })
            .map(|file| file.file_name().and_then(|name| name.to_str()))
            .collect();
        let has_none = role(&path) == Some(Role::HilLibrary);
        assert_eq!(naming.is_empty(), has_none, "{path}: {naming:?}");
        assert!(
            naming.iter().all(|file| *file == Some("start.rs")),
            "{path}: {naming:?}"
        );
    }
    assert!(images >= 3);
}

#[test]
fn a_chip_is_named_by_a_path_and_not_by_a_comment() {
    let chips = BTreeSet::from(["esp32s31".to_owned()]);
    for (source, names) in [
        ("use oer::esp32s31::Chip;", true),
        ("use oer::{esp32s31::{Chip}, time};", true),
        ("fn f() { oer_soc_espressif_esp32s31_root::go() }", true),
        ("// On the esp32s31.\nuse oer::time;", false),
        ("const CHIP: &str = \"esp32s31\";", false),
    ] {
        assert_eq!(names_a_chip(source, &chips), names, "{source}");
    }
}

#[test]
fn an_image_on_oer_is_judged_and_one_without_it_is_not() {
    let members = [
        member(
            "hil/images/aes",
            "image",
            Built::Executable,
            &["oer", "oer-soc-espressif-esp32s31-composition"],
        ),
        member(
            "hil/probes/esp32s31-hart-1",
            "hand-built",
            Built::Executable,
            &["oer-soc-espressif-esp32s31-composition"],
        ),
        member("oer", "oer", Built::Library, &[]),
        member(
            "soc/espressif/esp32s31/composition",
            "oer-soc-espressif-esp32s31-composition",
            Built::Library,
            &[],
        ),
    ];
    assert_eq!(
        outside_the_entry(&members),
        BTreeSet::from([(
            "hil/images/aes".to_owned(),
            "soc/espressif/esp32s31/composition".to_owned(),
        )])
    );
}

/// The HIL images that do not depend on `oer`.
fn hil_images_off_the_entry(members: &[Member]) -> BTreeSet<String> {
    let application = members
        .iter()
        .filter(|member| role(&member.path) == Some(Role::Application))
        .map(|member| member.name.clone())
        .collect::<BTreeSet<_>>();
    members
        .iter()
        .filter(|member| {
            role(&member.path) == Some(Role::HilImage)
                && member.dependencies.is_disjoint(&application)
        })
        .map(|member| member.path.clone())
        .collect()
}

#[test]
fn every_hil_image_is_on_oer() {
    assert_eq!(
        hil_images_off_the_entry(&workspace_members()),
        BTreeSet::new()
    );
}

#[test]
fn a_hil_image_without_the_entry_is_named_and_another_image_is_not() {
    let members = [
        member("hil/images/example", "station", Built::Executable, &["oer"]),
        member(
            "hil/images/aes",
            "hand-built",
            Built::Executable,
            &["oer-soc-espressif-esp32s31-composition"],
        ),
        member(
            "hil/probes/esp32s31-flash-reset",
            "radio-root",
            Built::Executable,
            &["oer-soc-espressif-esp32s31-composition"],
        ),
        member("oer", "oer", Built::Library, &[]),
        member(
            "soc/espressif/esp32s31/composition",
            "oer-soc-espressif-esp32s31-composition",
            Built::Library,
            &[],
        ),
    ];
    assert_eq!(
        hil_images_off_the_entry(&members),
        BTreeSet::from(["hil/images/aes".to_owned()])
    );
}

/// A source file outside the images that includes an image source through
/// `#[path]`: the including file and the included file, below the root.
type Inclusion = (String, String);

/// Each `#[path = "..."]` in the tokens of `file` that resolves into
/// an image below `root` ([`image_path`]), at any nesting depth.
fn firmware_paths(tokens: TokenStream, root: &Path, file: &Path, found: &mut BTreeSet<Inclusion>) {
    let mut previous_hash = false;
    for token in tokens {
        let hash = matches!(&token, TokenTree::Punct(hash) if hash.as_char() == '#');
        let after_hash = core::mem::replace(&mut previous_hash, hash);
        let TokenTree::Group(group) = token else {
            continue;
        };
        let attribute = after_hash && group.delimiter() == Delimiter::Bracket;
        if let Some(path) = attribute.then(|| path_attribute(&group.stream())).flatten() {
            let mut resolved = PathBuf::new();
            for component in file.parent().unwrap_or(root).join(&path).components() {
                match component {
                    std::path::Component::ParentDir => {
                        resolved.pop();
                    }
                    std::path::Component::CurDir => {}
                    other => resolved.push(other),
                }
            }
            if let (Ok(including), Ok(included)) =
                (file.strip_prefix(root), resolved.strip_prefix(root))
            {
                let (including, included) = (
                    including.display().to_string(),
                    included.display().to_string(),
                );
                if image_path(&included) && !image_path(&including) {
                    found.insert((including, included));
                }
            }
        } else {
            firmware_paths(group.stream(), root, file, found);
        }
    }
}

/// The inclusions of image sources in the Rust files below `directory`; an
/// unreadable entry or a file that does not tokenize is an error.
fn firmware_inclusions(
    fs: &dyn FileSystem,
    root: &Path,
    directory: &Path,
    found: &mut BTreeSet<Inclusion>,
) -> Result<(), String> {
    let entries = fs
        .read_dir(directory)
        .map_err(|error| format!("{}: {error}", directory.display()))?;
    for name in entries {
        let path = directory.join(&name);
        if kind(fs, &path) == Some(Kind::Directory) {
            if ![".git", "target"].contains(&name.to_string_lossy().as_ref()) {
                firmware_inclusions(fs, root, &path, found)?;
            }
            continue;
        }
        if path.extension().is_none_or(|extension| extension != "rs") {
            continue;
        }
        let source =
            read_to_string(fs, &path).map_err(|error| format!("{}: {error}", path.display()))?;
        if !source.contains("path") {
            continue;
        }
        let tokens = source
            .parse::<TokenStream>()
            .map_err(|error| format!("{} does not tokenize: {error}", path.display()))?;
        firmware_paths(tokens, root, &path, found);
    }
    Ok(())
}

/// Image sources that a package outside the images includes through
/// `#[path]`, with what removes each.
const FIRMWARE_SOURCES_INCLUDED: &[Deviation] = &[];

#[test]
fn no_package_outside_firmware_includes_an_image_source() {
    let root = root();
    let mut found = BTreeSet::new();
    // The images lie in the two roots left out.
    for directory in ROOTS
        .into_iter()
        .filter(|root| !["examples", "hil"].contains(root))
    {
        firmware_inclusions(&Host, &root, &root.join(directory), &mut found)
            .expect("the sources are readable");
    }
    let differences = deviation_differences(&found, FIRMWARE_SOURCES_INCLUDED);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn the_inclusion_scan_resolves_nested_path_attributes_into_firmware() {
    let fs = Memory::new();
    let root = Path::new(TREE);
    let tests = root.join("tools/example/tests");
    fs.put(
        &tests.join("cases.rs"),
        br##"
#[path = "../../../hil/images/image/src/cache.rs"]
mod cache;
mod nested {
    #[path = "../../../hil/probes/esp32s31-hart-1/src/crc.rs"]
    mod crc;
}
#[path = "../src/helper.rs"]
mod helper;
// #[path = "../../../hil/probes/esp32s31-hart-1/src/comment.rs"]
const TEXT: &str = "#[path = \"../../../hil/probes/esp32s31-hart-1/src/string.rs\"]";
"##,
    )
    .expect("source");
    let mut found = BTreeSet::new();
    firmware_inclusions(&fs, root, &root.join("tools"), &mut found)
        .expect("the sources are readable");
    let inclusion = |included: &str| {
        (
            "tools/example/tests/cases.rs".to_owned(),
            included.to_owned(),
        )
    };
    assert_eq!(
        found,
        BTreeSet::from([
            inclusion("hil/probes/esp32s31-hart-1/src/crc.rs"),
            inclusion("hil/images/image/src/cache.rs"),
        ])
    );
}
