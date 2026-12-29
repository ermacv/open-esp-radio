//! An operation of the radio says its places: one written for the chip's alone does not run over a
//! journal, and no test would tell.

use crate::hal::production_files;
use crate::source::is_test_condition;
use crate::tree::{TREE, crate_roots, packages, read_to_string, root, tree};
use oer_os_files::{FileSystem, Host};
use proc_macro2::TokenTree;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use syn::visit::{self, Visit};

/// The packages whose operations are generic over the radio's places
/// (`oer_soc_espressif_esp32s31_hal::radio::places::RadioPlaces`).
const PACKAGES: &[&str] = &[
    "soc/espressif/esp32s31/hal",
    "soc/espressif/esp32s31/drivers/radio/ieee80211",
    "soc/espressif/esp32s31/drivers/radio/phy",
    "soc/espressif/esp32s31/drivers/radio/session",
];

/// The type of the chip's own places.
const CHIP: &str = "ChipPlaces";

/// The functions that name the chip's places alone, each by its file and its name, with what it is.
/// None accesses a register: each hands on what the PAC's or the root's partition gives, which is the
/// chip's. The list only shrinks: what accesses one is written over the parameter.
const CHIP_ALONE: &[(&str, &str, &str)] = &[
    (
        "soc/espressif/esp32s31/drivers/radio/phy/src/target_port/owner.rs",
        "PhyPlace::place",
        "asks the module of the owner's three parts; the place is made by `over`",
    ),
    (
        "soc/espressif/esp32s31/hal/src/peripherals/temperature_sensor.rs",
        "parts",
        "from the PAC's partition",
    ),
    (
        "soc/espressif/esp32s31/hal/src/radio/ieee80211/client.rs",
        "WifiOff::from_partition",
        "from the root's partition",
    ),
    (
        "soc/espressif/esp32s31/hal/src/radio/ieee80211/client.rs",
        "WifiOff::into_partition",
        "back to it",
    ),
    (
        "soc/espressif/esp32s31/hal/src/radio/ieee80211/registers.rs",
        "RadioAccess::new",
        "from the PAC's partition",
    ),
    (
        "soc/espressif/esp32s31/hal/src/radio/ieee80211/registers.rs",
        "receive_walker",
        "from the PAC's partition",
    ),
    (
        "soc/espressif/esp32s31/hal/src/radio/modem/ownership.rs",
        "SharedRadioRegisters::new",
        "from the PAC's partition",
    ),
    (
        "soc/espressif/esp32s31/hal/src/radio/phy/registers.rs",
        "RadioPhyRegisters::new",
        "from the PAC's partition",
    ),
    (
        "soc/espressif/esp32s31/hal/src/radio/partitions.rs",
        "RadioHardware::reunite",
        "the root's reunion",
    ),
    (
        "soc/espressif/esp32s31/hal/src/radio/partitions.rs",
        "RadioHardware::split",
        "the root's split",
    ),
    (
        "soc/espressif/esp32s31/hal/src/radio/partitions.rs",
        "WifiPartition::from_parts",
        "the root's partition",
    ),
    (
        "soc/espressif/esp32s31/hal/src/radio/partitions.rs",
        "WifiPartition::into_parts",
        "the root's partition",
    ),
];

/// The types of a crate that take the places as a parameter which is the chip's where it is left out:
/// each by its name, with the index of that parameter among the type's own.
type Placed = BTreeMap<String, usize>;

/// Whether an item is compiled for tests alone.
fn for_tests(attributes: &[syn::Attribute]) -> bool {
    attributes.iter().any(|attribute| {
        let syn::Meta::List(list) = &attribute.meta else {
            return false;
        };
        list.path.is_ident("cfg")
            && is_test_condition(&list.tokens.clone().into_iter().collect::<Vec<TokenTree>>())
    })
}

/// Whether `path`'s last name is `name`.
fn ends_in(path: &syn::Path, name: &str) -> bool {
    path.segments.last().is_some_and(|last| last.ident == name)
}

/// The placed types that `file` declares.
fn declared(file: &syn::File) -> Placed {
    struct Declared(Placed);
    impl Declared {
        fn take(&mut self, name: &syn::Ident, generics: &syn::Generics) {
            let at = generics.type_params().position(|parameter| {
                matches!(&parameter.default, Some(syn::Type::Path(path)) if ends_in(&path.path, CHIP))
            });
            if let Some(at) = at {
                self.0.insert(name.to_string(), at);
            }
        }
    }
    impl<'ast> Visit<'ast> for Declared {
        fn visit_item_struct(&mut self, item: &'ast syn::ItemStruct) {
            self.take(&item.ident, &item.generics);
        }
        fn visit_item_enum(&mut self, item: &'ast syn::ItemEnum) {
            self.take(&item.ident, &item.generics);
        }
        fn visit_item_type(&mut self, item: &'ast syn::ItemType) {
            self.take(&item.ident, &item.generics);
        }
    }
    let mut found = Declared(Placed::new());
    found.visit_file(file);
    found.0
}

/// The names that a file's `use` items bring in from the crates read here, each by the name it has in
/// the file, with the name it was declared by.
fn imported(file: &syn::File, crates: &BTreeSet<String>) -> BTreeMap<String, String> {
    fn leaves(tree: &syn::UseTree, found: &mut BTreeMap<String, String>) {
        match tree {
            syn::UseTree::Path(path) => leaves(&path.tree, found),
            syn::UseTree::Group(group) => group.items.iter().for_each(|one| leaves(one, found)),
            syn::UseTree::Name(name) => {
                found.insert(name.ident.to_string(), name.ident.to_string());
            }
            syn::UseTree::Rename(name) => {
                found.insert(name.rename.to_string(), name.ident.to_string());
            }
            syn::UseTree::Glob(_) => {}
        }
    }
    struct Imported<'a>(BTreeMap<String, String>, &'a BTreeSet<String>);
    impl<'ast> Visit<'ast> for Imported<'_> {
        fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
            if let syn::UseTree::Path(path) = &item.tree
                && self.1.contains(&path.ident.to_string())
            {
                leaves(&item.tree, &mut self.0);
            }
        }
    }
    let mut found = Imported(BTreeMap::new(), crates);
    found.visit_file(file);
    found.0
}

/// Whether what is visited names the chip's places: by their name, or by a placed type whose
/// parameter is left out.
struct NamesChip<'a> {
    placed: &'a Placed,
    found: bool,
}

impl<'ast> Visit<'ast> for NamesChip<'_> {
    fn visit_path(&mut self, path: &'ast syn::Path) {
        if let Some(last) = path.segments.last() {
            let given = match &last.arguments {
                syn::PathArguments::AngleBracketed(arguments) => arguments
                    .args
                    .iter()
                    .filter(|one| matches!(one, syn::GenericArgument::Type(_)))
                    .count(),
                _ => 0,
            };
            let left_out = self
                .placed
                .get(&last.ident.to_string())
                .is_some_and(|at| given <= *at);
            self.found |= last.ident == CHIP || left_out;
        }
        visit::visit_path(self, path);
    }
}

/// The functions of `file` that name the chip's places, in their signature or in the type of the
/// `impl` they lie in, each as `Type::name`, or by its name alone.
fn chip_functions(file: &syn::File, placed: &Placed) -> Vec<String> {
    struct Functions<'a> {
        placed: &'a Placed,
        found: Vec<String>,
    }
    impl Functions<'_> {
        fn names(&self, visit: impl FnOnce(&mut NamesChip<'_>)) -> bool {
            let mut names = NamesChip {
                placed: self.placed,
                found: false,
            };
            visit(&mut names);
            names.found
        }
    }
    impl<'ast> Visit<'ast> for Functions<'_> {
        fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
            if !for_tests(&item.attrs) {
                visit::visit_item_mod(self, item);
            }
        }
        fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
            if !for_tests(&item.attrs) && self.names(|names| names.visit_signature(&item.sig)) {
                self.found.push(item.sig.ident.to_string());
            }
        }
        fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
            if for_tests(&item.attrs) {
                return;
            }
            let of = match &*item.self_ty {
                syn::Type::Path(path) => path.path.segments.last().map(|one| one.ident.to_string()),
                _ => None,
            }
            .unwrap_or_default();
            // The chip's places say of themselves where they are.
            if of == CHIP {
                return;
            }
            let whole = self.names(|names| {
                names.visit_type(&item.self_ty);
                names.visit_generics(&item.generics);
            });
            for one in &item.items {
                if let syn::ImplItem::Fn(function) = one
                    && !for_tests(&function.attrs)
                    && (whole || self.names(|names| names.visit_signature(&function.sig)))
                {
                    self.found.push(format!("{of}::{}", function.sig.ident));
                }
            }
        }
    }
    let mut functions = Functions {
        placed,
        found: Vec::new(),
    };
    functions.visit_file(file);
    functions.found
}

/// The functions of `packages` in the tree `fs` holds that name the chip's places, each with its file.
/// `files` gives a package's production files, `name` the name its crate has in a path.
fn chip_alone(
    fs: &dyn FileSystem,
    root: &Path,
    packages: &[(String, BTreeSet<String>)],
) -> BTreeSet<(String, String)> {
    let mut crates: BTreeSet<String> = packages.iter().map(|(name, _)| name.clone()).collect();
    crates.extend(["crate", "super", "self"].map(str::to_owned));
    let mut placed = Placed::new();
    let mut parsed = Vec::new();
    for file in packages.iter().flat_map(|(_, files)| files) {
        let source = read_to_string(fs, &root.join(file)).expect("a production file is read");
        let syntax = syn::parse_file(&source).expect("a production file parses");
        let own = declared(&syntax);
        placed.extend(own.clone());
        parsed.push((file, syntax, own));
    }
    let mut found = BTreeSet::new();
    for (file, syntax, own) in parsed {
        let mut known = own;
        for (name, declared) in imported(&syntax, &crates) {
            if let Some(at) = placed.get(&declared) {
                known.insert(name, *at);
            }
        }
        for function in chip_functions(&syntax, &known) {
            found.insert((file.clone(), function));
        }
    }
    found
}

#[test]
fn an_operation_of_the_radio_is_written_over_its_places() {
    let root = root();
    let manifests = packages(&root);
    let read: Vec<(String, BTreeSet<String>)> = PACKAGES
        .iter()
        .map(|package| {
            let manifest = manifests.get(*package).expect("a workspace member");
            let name = manifest["package"]["name"].as_str().expect("a name");
            let files = crate_roots(&root.join(package), manifest)
                .iter()
                .flat_map(|crate_root| production_files(&root, crate_root))
                .collect();
            (name.replace('-', "_"), files)
        })
        .collect();
    let found = chip_alone(&Host, &root, &read);
    let known: BTreeSet<(String, String)> = CHIP_ALONE
        .iter()
        .map(|(file, function, _)| ((*file).to_owned(), (*function).to_owned()))
        .collect();
    let new: Vec<_> = found.difference(&known).collect();
    let gone: Vec<_> = known.difference(&found).collect();
    assert!(
        new.is_empty(),
        "over the chip's places alone, which no journal sees; write each over `RadioPlaces`: {new:#?}"
    );
    assert!(gone.is_empty(), "listed and not found: {gone:#?}");
}

#[test]
fn a_function_over_the_chip_alone_is_found_by_each_way_to_write_it() {
    let hal = "
        pub struct Domain<P: RadioPlaces = ChipPlaces>(P);
        pub struct Access<M: RadioPlaces = ChipPlaces, S = Open<M>>(M, S);
        impl Domain { fn left_out(&self) {} }
        impl Domain<ChipPlaces> { fn named(&self) {} }
        impl<S> Access<ChipPlaces, S> { fn with_another(&self) {} }
        impl<P: RadioPlaces> Domain<P> { fn over_any(&self) {} fn of_the_chip(_: &Domain) {} }
        fn taken(domain: &mut Domain) {}
        fn over_any<P: RadioPlaces>(domain: &mut Domain<P>) {}
        #[cfg(test)] fn a_test_s(domain: &Domain) {}
        #[cfg(any(test, feature = \"test-support\"))] impl Domain<Journal> { fn hooked() {} }
    ";
    let driver = "
        use hal::radio::{Access as Mac, Domain};
        use other::Access;
        fn imported(domain: &Domain) {}
        fn renamed(mac: &Mac) {}
        fn another_s(access: &Access) {}
    ";
    let files = [("hal/src/lib.rs", hal), ("driver/src/lib.rs", driver)];
    let read = [("hal", "hal/src/lib.rs"), ("driver", "driver/src/lib.rs")]
        .map(|(name, file)| (name.to_owned(), BTreeSet::from([file.to_owned()])));
    let found = chip_alone(&tree(&files), Path::new(TREE), &read);
    let found: Vec<(&str, &str)> = found
        .iter()
        .map(|(file, function)| (file.as_str(), function.as_str()))
        .collect();
    assert_eq!(
        found,
        [
            ("driver/src/lib.rs", "imported"),
            ("driver/src/lib.rs", "renamed"),
            ("hal/src/lib.rs", "Access::with_another"),
            ("hal/src/lib.rs", "Domain::left_out"),
            ("hal/src/lib.rs", "Domain::named"),
            ("hal/src/lib.rs", "Domain::of_the_chip"),
            ("hal/src/lib.rs", "taken"),
        ]
    );
}
