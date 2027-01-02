//! What a package is, by its path, and what each role may depend on.

use crate::edges::{Deviation, a_form_of_the_same_image, deviation_differences, forbidden_edges};
use crate::sans_io::forbidden_paths;
use crate::tree::{
    Built, Member, member, normal_dependencies, packages, workspace_dependency_graph,
    workspace_members, workspace_package_paths,
};
use crate::waits::waits_by_its_dependencies;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Protocol roles follow the leaf directory, including nested protocols such
/// as ieee80211. Shared radio, network and HIL vocabulary and the bridges
/// between formats are infrastructure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProtocolRole {
    Wire,
    Cipher,
    /// A contract below the port and its backends, under `contracts/`: the
    /// owner of what a protocol installs and a backend programs.
    Contract,
    Port,
    /// What the ports of a protocol keep alike whatever the chip, over the port and the
    /// codec alone: a driver uses it, and no core knows it.
    PortPart,
    Core,
    /// A backend conformance suite under `testing/`: cases and observation
    /// checks over the port, which backends and models run.
    Conformance,
    Model,
    /// Whole radios of the cores and the runtime over the model, under
    /// `testing/`: what the tests of the runtime and of a bridge run.
    Radios,
    Runtime,
}

fn protocol_role(path: &str) -> Option<ProtocolRole> {
    let protocol = path.strip_prefix("protocols/")?;
    if ["radio", "network", "hil", "host-link", "bridges"].contains(&protocol.split('/').next()?) {
        return None;
    }
    let leaf = protocol.rsplit('/').next()?;
    match (protocol.rsplit('/').nth(1), leaf) {
        // The contract with what lies below the protocol's software, which a
        // chip's driver or a host model fulfils.
        (Some("contracts"), "lower-mac") => return Some(ProtocolRole::Port),
        (Some("contracts"), _) => return Some(ProtocolRole::Contract),
        (Some(_), "transmit-book") => return Some(ProtocolRole::PortPart),
        (Some("testing"), "conformance") => return Some(ProtocolRole::Conformance),
        (Some("testing"), "radios") => return Some(ProtocolRole::Radios),
        _ => {}
    }
    Some(match leaf {
        // A HIL binding is no protocol layer.
        "hil" => return None,
        "wire" => ProtocolRole::Wire,
        "cipher" => ProtocolRole::Cipher,
        "model" => ProtocolRole::Model,
        "runtime" => ProtocolRole::Runtime,
        _ => ProtocolRole::Core,
    })
}

/// The layer of a workspace package (`docs/architecture.md`, Layers), which
/// its path says ([`role`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Role {
    /// Values, tables and pure functions about the hardware, without access
    /// to it.
    Facts,
    /// The generated register model and its one claim.
    Pac,
    /// What a chip's code runs on: its harts, their interrupts, its clock and its reset, as the family's
    /// contract asks for them. It stands on blocks and is given its parts by the root, above it.
    ChipPlatform,
    /// The chip's one claim and its split, and the blocks joined with what the chip has around them.
    Root,
    /// `soc/<vendor>/<soc>/ip/*/block`: one IP block's devices and their atoms, each
    /// device over one PAC partition. It names no other block.
    ChipBlock,
    /// `ip/<vendor>/<unit>/block`: a block inside a SoC bound to no chip, its
    /// registers rendered from its own facts beside it. It stands on
    /// `portable/` alone: the chip's PAC makes its instances and claims
    /// their words.
    Unit,
    /// `ip/<vendor>/<unit>/access-order` and `receive-order`: the order in which the words of the
    /// unit's block are reached, or a list its hardware and its driver share is kept, without
    /// `unsafe` and without a register: the unit's block has its atoms.
    UnitOrder,
    /// `ip/<vendor>/<unit>/driver`: the unit's sequence, waits and failure over its block. What it
    /// asks of its chip is the block's interface, so it names none.
    UnitDriver,
    /// A chip driver on `ip` alone: its sequence, waits and failure over its
    /// blocks' devices, given every wanted value by its caller. It names no
    /// item of the root.
    IpDriver,
    /// The operations of a block or subsystem: sequences, waits, errors and
    /// recovery, over a register port or a block's atoms. Family or chip.
    HardwareDriver,
    /// A chip's implementation of a protocol port or a family engine contract
    /// over its root: the protocol's backend on this chip.
    ChipAdapter,
    /// What joins a chip's drivers into one operation of the whole chip, which is no device's: its sleep.
    ChipOperation,
    /// Family policy that sits above the backend with the protocol cores.
    CoreSidePolicy,
    /// Family platform contracts that a chip's platform implements or names: the
    /// platform port, the interrupt table and the staged layout.
    PlatformContract,
    /// Startup order, staging, entry, executor and the board's platform data.
    Platform,
    /// The chip's side of an image: it may assemble runtimes and backends.
    Composition,
    /// What an image may name (`oer`), and a chip's interrupt table for the images
    /// on it.
    Application,
    /// An instrumentation event vocabulary: values, no owner.
    ObservationContract,
    /// `protocols/host-link/*`: what a program and its host say to each other, and the program's
    /// half of saying it.
    HostLink,
    /// What a HIL image tells its host besides: the evidence of its boot.
    HilProtocol,
    /// The device-side HIL library: transport, services, lifecycle.
    HilAgent,
    /// The dictionary of one HIL service.
    HilBinding,
    /// The HIL agent over the chip's composition: the console, the boot evidence and
    /// the boot's identity of an image and of a probe.
    HilChipAgent,
    /// `hil/echo`: what the HIL images with a network have in common, over `oer`. It names no chip.
    HilLibrary,
    /// `hil/plan`: the numbers of the network of those images. It knows the network and no entry, no chip and no image.
    HilPlan,
    /// A HIL test image.
    HilImage,
    Protocol(ProtocolRole),
    /// `protocols/radio/*` and `protocols/network/*`: vocabulary shared by the
    /// protocols.
    SharedVocabulary,
    /// `protocols/bridges/*`: the one place two protocols' codecs meet.
    Bridge,
    Portable,
    /// `portable/machine/mmio` and `portable/machine/riscv`: volatile register access and
    /// architectural instructions.
    HardwareAccess,
    /// A host library that only tests build into a product package: what it
    /// gives is reached through that package's `test-support` feature
    /// ([`test_support_breaches`]).
    TestSupport,
    /// `soc/<vendor>/<soc>/ip/<block>/model`: a block's host model, which answers
    /// the writes to that block's words over the PAC and the journal; like
    /// test support, a product package takes it only as a dev-dependency.
    BlockModel,
    /// The host model of a unit, which names no chip (`ip/<vendor>/<unit>/model`), and the words of a
    /// vendor's units that their models and tests begin from (`ip/<vendor>/testing/words`).
    /// Like test support, a product package takes it only as a
    /// dev-dependency.
    UnitModel,
    /// `soc/<vendor>/<soc>/testing/models`: a chip's device models over the
    /// register journal, read by the tests of more than one crate. Like
    /// test support, a product package takes it only as a dev-dependency
    /// ([`test_support_breaches`]).
    ChipModels,
    Image,
    Tool,
}

/// The groups of `portable/`, a subject and its question each: what data is
/// said in, what time it is and who waits, how the processor is spoken to,
/// where memory lies and who may touch it, how a device beside the chip is
/// spoken to, what is computed and by whom, what is told outside. A subject's
/// interfaces are its `contracts/`, what stands in for it in a test its
/// `model`.
pub(crate) const PORTABLE_GROUPS: [&str; 7] = [
    "values", "time", "machine", "memory", "bus", "crypto", "records",
];

/// Whether `path` is an image package: an example, a HIL image or probe, or
/// a chip's bootstrap.
pub(crate) fn image_path(path: &str) -> bool {
    ["examples/", "hil/images/", "hil/probes/"]
        .iter()
        .any(|root| path.starts_with(root))
        || (path.starts_with("soc/")
            && !path.starts_with("soc/espressif/family/")
            && path.ends_with("/bootstrap"))
}

/// Whether `path` is the code of a unit of hardware: its block, its driver, or the order that it keeps.
pub(crate) fn unit_code(path: &str) -> bool {
    matches!(
        role(path),
        Some(Role::Unit | Role::UnitOrder | Role::UnitDriver)
    )
}

/// The role of the package at `path`, which the path says: a folder is what its code knows, so its
/// place is its role. A path no rule knows has none, whatever its last word is.
pub(crate) fn role(path: &str) -> Option<Role> {
    let parts = path.split('/').collect::<Vec<_>>();
    Some(match parts.as_slice() {
        // A unit's or a block's directory holds its parts.
        ["ip", _, _, "block"] => Role::Unit,
        ["ip", _, _, "access-order" | "receive-order"] => Role::UnitOrder,
        ["ip", _, _, "driver"] => Role::UnitDriver,
        // What the facts of a vendor's units say of their words, for the units' tests and models.
        ["ip", _, "testing", "words"] | ["ip", _, _, "model"] => Role::UnitModel,
        ["soc", _, _, "ip", _, "block"] => Role::ChipBlock,
        ["soc", _, _, "ip", _, "model"] => Role::BlockModel,
        // What separate programs read: the words a start leaves, the staged image's header, the address map's type.
        ["soc", _, "family", "starts" | "stage-two" | "memory-map"] => Role::Facts,
        ["soc", _, "family", "boot"] | ["soc", _, "family", "drivers", _] => Role::HardwareDriver,
        // A family's values behind a core's seam, above the port, among the
        // radio's drivers under it.
        ["soc", _, "family", "radio", _, "policy"] => Role::CoreSidePolicy,
        ["soc", _, "family", "radio", ..] => Role::HardwareDriver,
        // The interrupt table is a contract and the mechanism that makes its
        // proofs: what a driver asks for and what gives it are one package.
        ["soc", _, "family", "contracts", _] | ["soc", _, "family", "interrupt-table"] => {
            Role::PlatformContract
        }
        // One chip.
        ["soc", _, _, "knowledge" | "layout"] => Role::Facts,
        ["soc", _, _, "pac"] => Role::Pac,
        ["soc", _, _, "platform"] => Role::ChipPlatform,
        ["soc", _, _, "root"] => Role::Root,
        // The radio's drivers stand on the root until its blocks have
        // devices; what serves a protocol's port is an adapter.
        ["soc", _, _, "drivers", "radio", "clocks" | "phy"] => Role::HardwareDriver,
        ["soc", _, _, "drivers", "radio", ..] => Role::ChipAdapter,
        ["soc", _, _, "drivers", _] => Role::IpDriver,
        ["soc", _, _, "composition"] => Role::Composition,
        ["soc", _, _, "sleep"] => Role::ChipOperation,
        ["soc", _, _, "bootstrap"] => Role::Image,
        ["soc", _, _, "testing", "models"] => Role::ChipModels,
        // Either.
        ["soc", _, "family", "platform", _] | ["soc", _, _, "board"] => Role::Platform,
        // A protocol's name in a chip's root: the chip's side of it, joined over the composition.
        ["soc", _, _, "interrupt-table" | "ieee80211"] | ["oer"] => Role::Application,
        ["protocols", "hil", "protocol"] => Role::HilProtocol,
        ["protocols", "hil", "agent"] => Role::HilAgent,
        ["protocols", "host-link", _] => Role::HostLink,
        ["protocols", "radio" | "network", ..] => Role::SharedVocabulary,
        ["protocols", "bridges", ..] => Role::Bridge,
        ["protocols", ..] => Role::Protocol(protocol_role(path)?),
        ["portable", _, "model"] => Role::TestSupport,
        // The names of an ISA are a library's, not an instruction.
        ["portable", "machine", "isa"] => Role::Portable,
        ["portable", "machine", ..] => Role::HardwareAccess,
        ["portable", group, ..] if PORTABLE_GROUPS.contains(group) => Role::Portable,
        ["hil", "agent"] => Role::HilChipAgent,
        ["hil", "services", _] => Role::HilBinding,
        ["hil", "echo"] => Role::HilLibrary,
        ["hil", "plan"] => Role::HilPlan,
        ["hil", "images", _] => Role::HilImage,
        ["hil", "probes", _] | ["examples", ..] => Role::Image,
        ["hil", "scenarios" | "host", _]
        | [
            "tools" | "build" | "analysis" | "board" | "lab" | "host-os",
            ..,
        ] => Role::Tool,
        _ => return None,
    })
}

/// Whether a package of role `from` may take a direct normal dependency on
/// the workspace package at `to_path` of role `to`. Roles outside `soc/`
/// and HIL keep their own rules and are not limited here.
pub(crate) fn role_allows(from: Role, to: Role, to_path: &str) -> bool {
    use ProtocolRole::{Cipher, Contract, Core, Port, PortPart, Runtime, Wire};
    let family_driver = to == Role::HardwareDriver && to_path.starts_with("soc/espressif/family/");
    // What a driver or an adapter stands on.
    // What a line of the log is and the frame that carries it: formats, without the link.
    let says_a_line = to == Role::HostLink
        && matches!(
            to_path,
            "protocols/host-link/line" | "protocols/host-link/wire"
        );
    let below_a_driver = matches!(
        to,
        Role::Root
            | Role::ChipPlatform
            | Role::ChipBlock
            | Role::HardwareDriver
            | Role::PlatformContract
            | Role::Facts
            | Role::ObservationContract
            | Role::SharedVocabulary
            | Role::Portable
            | Role::Protocol(Wire | Port | PortPart | Cipher | Contract)
    );
    // A driver written over the places of its blocks names the chip's (`ChipPlaces`), its types' default.
    let names_its_places = to_path == "portable/machine/mmio";
    // Everything a composition may assemble: runtimes and backends together,
    // the chip's drivers on its IP blocks among them.
    let assembled = matches!(
        to,
        Role::Root
            | Role::ChipPlatform
            | Role::HardwareDriver
            | Role::UnitDriver
            | Role::IpDriver
            | Role::ChipAdapter
            | Role::CoreSidePolicy
            | Role::PlatformContract
            | Role::Platform
            | Role::Facts
            | Role::ObservationContract
            | Role::Protocol(_)
            | Role::SharedVocabulary
            | Role::HostLink
            | Role::Portable
            | Role::HardwareAccess
    );
    match from {
        Role::Facts => matches!(
            to,
            Role::Facts | Role::SharedVocabulary | Role::Portable | Role::Protocol(Wire)
        ),
        Role::ObservationContract => matches!(
            to,
            Role::ObservationContract
                | Role::Facts
                | Role::SharedVocabulary
                | Role::Portable
                | Role::Protocol(Wire | Port)
        ),
        // The PAC gives the units their instances and claims their words.
        Role::Pac => matches!(
            to,
            Role::Unit | Role::Facts | Role::Portable | Role::HardwareAccess
        ),
        // An order decides and touches nothing.
        Role::UnitOrder => to == Role::Portable,
        // A unit is bound to no chip: no PAC, no chip's facts, no other
        // block.
        Role::Unit => matches!(to, Role::Portable | Role::HardwareAccess | Role::UnitOrder),
        // A unit's driver knows its block alone.
        Role::UnitDriver => matches!(to, Role::Portable | Role::HardwareAccess | Role::Unit),
        // A block stands on its PAC partitions alone: no other block, no root.
        Role::ChipBlock => matches!(
            to,
            Role::Pac | Role::Facts | Role::Portable | Role::HardwareAccess
        ),
        // A driver on blocks: their devices and their placements, the family's
        // waits, and values.
        // The units beside the SoC it joins to them, too, wired where the
        // chip's facts say (the rendered facts' values).
        Role::IpDriver => {
            family_driver
                || matches!(
                    to,
                    Role::ChipBlock
                        | Role::Unit
                        | Role::Facts
                        | Role::Portable
                        | Role::HardwareAccess
                )
        }
        // It knows the chip's drivers, and they do not know it. No radio's driver, no protocol and no platform.
        Role::ChipOperation => {
            family_driver
                || matches!(
                    to,
                    Role::Root
                        | Role::ChipPlatform
                        | Role::IpDriver
                        | Role::ChipBlock
                        | Role::Unit
                        | Role::UnitOrder
                        | Role::Facts
                        | Role::Portable
                        | Role::HardwareAccess
                )
        }
        // The early writer's contract takes a line of the host link.
        Role::PlatformContract => {
            says_a_line
                || matches!(
                    to,
                    Role::PlatformContract | Role::Facts | Role::Portable | Role::HardwareAccess
                )
        }
        // It reaches its blocks by their atoms, and no driver, no root and no protocol.
        Role::ChipPlatform => matches!(
            to,
            Role::Pac
                | Role::ChipBlock
                | Role::Unit
                | Role::PlatformContract
                | Role::Facts
                | Role::Portable
                | Role::HardwareAccess
        ),
        // The root implements the register ports of the family drivers; it
        // runs no chip driver and no protocol.
        Role::Root => {
            family_driver
                || matches!(
                    to,
                    Role::Pac
                        | Role::ChipPlatform
                        | Role::ChipBlock
                        | Role::Unit
                        | Role::PlatformContract
                        | Role::Facts
                        | Role::Portable
                        | Role::HardwareAccess
                )
        }
        // Test support records what hooked placements load and store, and
        // takes the tests' time.
        Role::TestSupport => {
            matches!(to, Role::HardwareAccess | Role::Portable) || to_path == "portable/time/model"
        }
        // A chip's models answer the journal over the PAC's words, and
        // read the commands of a unit beside the SoC as the unit builds them.
        // The chip's composition of its units' host models.
        Role::ChipModels => matches!(
            to,
            Role::Pac
                | Role::Unit
                | Role::BlockModel
                | Role::UnitModel
                | Role::Portable
                | Role::HardwareAccess
                | Role::TestSupport
        ),
        // A block's model reads the block's words through the PAC's
        // accessors and answers the journal.
        Role::BlockModel => matches!(
            to,
            Role::Pac | Role::ChipBlock | Role::Portable | Role::HardwareAccess | Role::TestSupport
        ),
        // A unit's model has its unit's accessors and commands, no chip and no
        // PAC, and of the other packages beside it the units' words alone.
        Role::UnitModel => {
            matches!(
                to,
                Role::Unit
                    | Role::UnitOrder
                    | Role::Portable
                    | Role::HardwareAccess
                    | Role::TestSupport
            ) || (to == Role::UnitModel && to_path.ends_with("/testing/words"))
        }
        // A driver of a block that is a unit has the unit as it is, its driver too: it knows more
        // than either.
        // The console's makes the frames of its early writer.
        Role::HardwareDriver => {
            below_a_driver
                || says_a_line
                || names_its_places
                || matches!(to, Role::Unit | Role::UnitOrder | Role::UnitDriver)
        }
        // A radio's driver takes its unit's operations as they are.
        Role::ChipAdapter => {
            below_a_driver
                || names_its_places
                || matches!(
                    to,
                    Role::ChipAdapter | Role::Unit | Role::UnitOrder | Role::UnitDriver
                )
        }
        Role::CoreSidePolicy => matches!(
            to,
            Role::Protocol(Wire | Port | Cipher | Contract | Core)
                | Role::Facts
                | Role::ObservationContract
                | Role::SharedVocabulary
                | Role::Portable
        ),
        // The platform reaches the chip only through its contracts, and a unit's words by the
        // order over them alone. It says how a start ended.
        Role::Platform => {
            family_driver
                || says_a_line
                || matches!(
                    to,
                    Role::Platform
                        | Role::PlatformContract
                        | Role::UnitOrder
                        | Role::Facts
                        | Role::SharedVocabulary
                        | Role::Portable
                        | Role::HardwareAccess
                )
        }
        // A unit's block is reached through the root; the order over it names no register.
        Role::Composition => assembled || matches!(to, Role::UnitOrder | Role::ChipOperation),
        // The entry (`oer`) selects a chip's application crate, which builds
        // on the family's.
        // The table's rows hold what their handlers read, a unit's events among it. A protocol on the
        // chip has the rings of its unit and stands under the bridge to its network.
        Role::Application => {
            assembled
                || matches!(
                    to,
                    Role::Composition
                        | Role::ChipOperation
                        | Role::Application
                        | Role::Unit
                        | Role::ChipBlock
                        | Role::Bridge
                )
        }
        Role::HilProtocol => matches!(to, Role::HostLink | Role::Portable),
        Role::HilAgent => matches!(to, Role::HostLink | Role::HilProtocol | Role::Portable),
        // The one agent of probes and images: it serves the
        // HIL console over the console and the records its image hands it;
        // the composition writes notes before the console opens and names
        // the records' types, the platform places the console and names the
        // image, and `oer-portable-machine-riscv` raises the fault a test requests.
        // It serves one service, the profile, over the platform's sampler, whose type names
        // the image's entry of the interrupt table. Of an image with a radio it says in the link service's
        // words what the radio's own record has, whose types the chip's composition of that radio names.
        Role::HilChipAgent => {
            matches!(
                to,
                Role::PlatformContract
                    | Role::HilAgent
                    | Role::HilProtocol
                    | Role::HostLink
                    | Role::Platform
                    | Role::Composition
                    | Role::Portable
            ) || (to == Role::HardwareAccess && to_path == "portable/machine/riscv")
                || to_path == "hil/services/profile"
                || to_path == "hil/services/link"
                || (to == Role::Application && to_path.ends_with("/ieee80211"))
        }
        // A bridge lies above the two sides that it joins, which know nothing of each other: it
        // stands on their codecs, on the traits of the engine's border and the port's
        // contract, and on the hand-over between their contexts. No role's machine, no core of the
        // network's and no runtime is below it.
        Role::Protocol(PortPart) => matches!(
            to,
            Role::Protocol(Wire | Port) | Role::SharedVocabulary | Role::Portable
        ),
        Role::Bridge => match to {
            Role::Protocol(Wire | Port) | Role::Portable => true,
            Role::Protocol(Core) => to_path == "protocols/ieee80211/core/datapath",
            Role::SharedVocabulary => {
                to_path.ends_with("/wire") || to_path.split('/').any(|part| part == "contracts")
            }
            _ => false,
        },
        // A binding is a dictionary without a clock: the values of time, not
        // its ports.
        Role::HilBinding => {
            matches!(
                to,
                Role::HilProtocol
                    | Role::HostLink
                    | Role::HilAgent
                    | Role::ObservationContract
                    | Role::SharedVocabulary
                    | Role::Protocol(Wire | Port | Runtime)
            ) || (to == Role::Portable
                && !waits_by_its_dependencies(&format!("oer-{}", to_path.replace('/', "-"))))
        }
        // A HIL image is an application of the entry: besides it, only the
        // chip's HIL agent, the HIL protocol and agent and its
        // services' dictionaries.
        Role::HilImage => matches!(
            to,
            Role::Application
                | Role::HilChipAgent
                | Role::HilBinding
                | Role::HilAgent
                | Role::HilProtocol
                | Role::HostLink
                | Role::HilLibrary
                | Role::Portable
        ),
        // Of what they have in common the entry and what the host asks of it.
        Role::HilLibrary => matches!(
            to,
            Role::Application | Role::HilBinding | Role::HilPlan | Role::Portable
        ),
        // The network's core, its runtime and its formats, of all that the protocols share.
        Role::HilPlan => {
            to == Role::Portable
                || (to == Role::SharedVocabulary && to_path.starts_with("protocols/network/"))
        }
        Role::Protocol(_)
        | Role::SharedVocabulary
        | Role::HostLink
        | Role::Portable
        | Role::HardwareAccess
        | Role::Image
        | Role::Tool => true,
    }
}

/// Whether a package of `role` keeps the backend rule: no normal path to a
/// protocol core or runtime. Only a composition assembles them.
fn keeps_the_backend_rule(role: Role) -> bool {
    matches!(
        role,
        Role::Facts
            | Role::Pac
            | Role::Root
            | Role::ChipPlatform
            | Role::ChipBlock
            | Role::UnitDriver
            | Role::IpDriver
            | Role::HardwareDriver
            | Role::ChipAdapter
            | Role::ChipOperation
            | Role::PlatformContract
            | Role::Platform
            | Role::ObservationContract
            | Role::Protocol(ProtocolRole::Conformance | ProtocolRole::Model)
    )
}

fn core_or_runtime(role: Role) -> bool {
    matches!(
        role,
        Role::Protocol(ProtocolRole::Core | ProtocolRole::Runtime) | Role::CoreSidePolicy
    )
}

/// Each workspace package's name and role.
pub(crate) fn workspace_roles() -> BTreeMap<String, Role> {
    workspace_package_paths()
        .into_iter()
        .filter_map(|(name, path)| Some((name, role(&path)?)))
        .collect()
}

fn backend_core_paths(
    graph: &BTreeMap<String, BTreeSet<String>>,
    roles: &BTreeMap<String, Role>,
    start: &str,
) -> Vec<String> {
    forbidden_paths(graph, start, |name| {
        roles.get(name).copied().is_some_and(core_or_runtime)
    })
}

#[test]
fn backends_and_models_do_not_reach_protocol_cores_or_runtimes() {
    let graph = workspace_dependency_graph();
    let roles = workspace_roles();
    let violations = roles
        .iter()
        .filter(|(_, role)| keeps_the_backend_rule(**role))
        .flat_map(|(name, _)| backend_core_paths(&graph, &roles, name))
        .collect::<Vec<_>>();
    assert!(
        violations.is_empty(),
        "backend reaches core/runtime:\n{}",
        violations.join("\n")
    );
}

#[test]
fn every_package_has_the_role_its_path_says() {
    let paths = workspace_package_paths()
        .into_values()
        .collect::<BTreeSet<_>>();
    let without = paths
        .iter()
        .filter(|path| role(path).is_none())
        .collect::<Vec<_>>();
    assert!(without.is_empty(), "paths without a role: {without:?}");
}

#[test]
fn a_role_follows_from_the_path_alone() {
    for prefix in ["protocols/example"] {
        for (directory, protocol) in [
            ("wire", ProtocolRole::Wire),
            ("cipher", ProtocolRole::Cipher),
            ("model", ProtocolRole::Model),
            ("runtime", ProtocolRole::Runtime),
            ("mac", ProtocolRole::Core),
            ("controller", ProtocolRole::Core),
            ("contracts/security", ProtocolRole::Contract),
            ("contracts/keys", ProtocolRole::Contract),
            ("contracts/lower-mac", ProtocolRole::Port),
            ("testing/conformance", ProtocolRole::Conformance),
            ("testing/model", ProtocolRole::Model),
            ("testing/radios", ProtocolRole::Radios),
            ("core/upper-mac", ProtocolRole::Core),
            ("core/security/cipher", ProtocolRole::Cipher),
        ] {
            let path = format!("{prefix}/{directory}");
            assert_eq!(protocol_role(&path), Some(protocol));
            assert_eq!(role(&path), Some(Role::Protocol(protocol)));
        }
        assert_eq!(role(&format!("{prefix}/hil")), None);
    }
    assert_eq!(
        protocol_role("protocols/ieee80211/core/datapath"),
        Some(ProtocolRole::Core)
    );
    for path in [
        "protocols/radio/contracts/installation",
        "protocols/hil/protocol",
        "protocols/network/contracts/ethernet",
        "protocols/network/wire",
        "protocols/bridges/ieee80211-ethernet",
        "portable/values/wire",
        "soc/espressif/esp32s31/root",
    ] {
        assert_eq!(protocol_role(path), None, "{path}");
    }
    for (path, expected) in [
        (
            "protocols/radio/contracts/installation",
            Some(Role::SharedVocabulary),
        ),
        (
            "protocols/network/contracts/ethernet",
            Some(Role::SharedVocabulary),
        ),
        ("protocols/network/wire", Some(Role::SharedVocabulary)),
        ("protocols/host-link/wire", Some(Role::HostLink)),
        ("protocols/host-link/device", Some(Role::HostLink)),
        ("protocols/bridges/ieee80211-ethernet", Some(Role::Bridge)),
        ("protocols/hil/protocol", Some(Role::HilProtocol)),
        ("protocols/hil/agent", Some(Role::HilAgent)),
        ("protocols/hil/new", None),
        ("portable/values/wire", Some(Role::Portable)),
        ("portable/memory/dma", Some(Role::Portable)),
        ("portable/memory/placement", Some(Role::Portable)),
        ("portable/machine/mmio", Some(Role::HardwareAccess)),
        ("portable/machine/riscv", Some(Role::HardwareAccess)),
        ("portable/machine/model", Some(Role::TestSupport)),
        ("portable/machine/isa", Some(Role::Portable)),
        (
            "soc/espressif/family/radio/ieee80211/policy",
            Some(Role::CoreSidePolicy),
        ),
        (
            "protocols/ieee80211/transmit-book",
            Some(Role::Protocol(ProtocolRole::PortPart)),
        ),
        (
            "soc/espressif/family/radio/coex",
            Some(Role::HardwareDriver),
        ),
        ("soc/espressif/esp32s31/board", Some(Role::Platform)),
        ("soc/espressif/esp32s31/layout", Some(Role::Facts)),
        (
            "soc/espressif/family/radio/policy",
            Some(Role::HardwareDriver),
        ),
        (
            "soc/espressif/esp32s31/composition",
            Some(Role::Composition),
        ),
        ("soc/espressif/esp32s31/bootstrap", Some(Role::Image)),
        (
            "soc/espressif/family/platform/bootstrap",
            Some(Role::Platform),
        ),
        ("portable/time/model", Some(Role::TestSupport)),
        ("host-os/process", Some(Role::Tool)),
        // A folder no rule knows gives no role, whatever its last word is.
        ("soc/espressif/esp32s31/new/driver", None),
        ("portable/new/wire", None),
        ("new/hal", None),
        ("hil/echo", Some(Role::HilLibrary)),
        ("hil/plan", Some(Role::HilPlan)),
        ("hil/images/aes", Some(Role::HilImage)),
        ("hil/new", None),
        ("hil/probes/esp32s31-hart-1", Some(Role::Image)),
        ("hil/host/cli", Some(Role::Tool)),
    ] {
        assert_eq!(role(path), expected, "{path}");
    }
}

#[test]
fn backend_rule_rejects_transitive_cross_protocol_and_model_paths() {
    let roles = BTreeMap::from([
        ("wire".into(), Role::Protocol(ProtocolRole::Wire)),
        ("port".into(), Role::Protocol(ProtocolRole::Port)),
        ("cipher".into(), Role::Protocol(ProtocolRole::Cipher)),
        ("core".into(), Role::Protocol(ProtocolRole::Core)),
        ("other-core".into(), Role::Protocol(ProtocolRole::Core)),
        ("family-policy".into(), Role::CoreSidePolicy),
        ("runtime".into(), Role::Protocol(ProtocolRole::Runtime)),
    ]);
    let graph = BTreeMap::from([
        ("backend".into(), BTreeSet::from(["hal".into()])),
        ("hal".into(), BTreeSet::from(["coex".into()])),
        (
            "coex".into(),
            BTreeSet::from(["hal".into(), "other-core".into()]),
        ),
        ("model".into(), BTreeSet::from(["helper".into()])),
        ("helper".into(), BTreeSet::from(["runtime".into()])),
        (
            "backend-policy".into(),
            BTreeSet::from(["family-policy".into()]),
        ),
        (
            "allowed".into(),
            BTreeSet::from(["port".into(), "wire".into(), "cipher".into()]),
        ),
    ]);
    assert_eq!(
        backend_core_paths(&graph, &roles, "backend"),
        ["backend -> hal -> coex -> other-core"]
    );
    assert_eq!(
        backend_core_paths(&graph, &roles, "model"),
        ["model -> helper -> runtime"]
    );
    assert!(backend_core_paths(&graph, &roles, "allowed").is_empty());
    assert_eq!(
        backend_core_paths(&graph, &roles, "backend-policy"),
        ["backend-policy -> family-policy"]
    );
}

#[test]
fn backend_rule_checks_optional_target_aliases_and_excludes_dev_and_build_edges() {
    let manifest: toml::Value = toml::from_str(
        r#"
[dependencies]
optional = { package = "core", version = "1", optional = true }
[target.'cfg(target_arch = "riscv32")'.dependencies]
alias = { workspace = true }
[dev-dependencies]
model = "1"
[build-dependencies]
build-core = "1"
"#,
    )
    .expect("manifest");
    let workspace: toml::Value =
        toml::from_str("[dependencies]\nalias = { package = 'runtime', version = '1' }")
            .expect("workspace");
    let graph = BTreeMap::from([("backend".into(), normal_dependencies(&manifest, &workspace))]);
    let roles = BTreeMap::from([
        ("core".into(), Role::Protocol(ProtocolRole::Core)),
        ("runtime".into(), Role::Protocol(ProtocolRole::Runtime)),
        ("build-core".into(), Role::Protocol(ProtocolRole::Core)),
        ("model".into(), Role::Protocol(ProtocolRole::Model)),
    ]);
    assert_eq!(
        backend_core_paths(&graph, &roles, "backend"),
        ["backend -> core", "backend -> runtime"]
    );
}

/// A chip or HIL package's direct normal dependency that its role does not
/// allow ([`role_allows`]). A package without a role fails
/// `every_package_has_the_role_its_path_says` instead.
fn outside_its_role(from: &Member, to: &Member) -> bool {
    match (role(&from.path), role(&to.path)) {
        (Some(from_role), Some(to_role)) => {
            !role_allows(from_role, to_role, &to.path)
                && !a_form_of_the_same_image(&from.path, &to.path)
        }
        _ => false,
    }
}

/// Direct normal edges against [`role_allows`], with what removes each.
const OUTSIDE_THE_ROLES: &[Deviation] = &[];

#[test]
fn every_chip_and_hil_package_depends_only_on_what_its_role_allows() {
    let found = forbidden_edges(&workspace_members(), outside_its_role);
    let differences = deviation_differences(&found, OUTSIDE_THE_ROLES);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

/// The packages of the workspace by name, each with its role.
pub(crate) fn role_by_package(root: &Path) -> BTreeMap<String, Role> {
    packages(root)
        .into_iter()
        .filter_map(|(path, manifest)| {
            let name = manifest
                .get("package")
                .and_then(|package| package.get("name"))
                .and_then(toml::Value::as_str)?
                .to_owned();
            Some((name, role(&path)?))
        })
        .collect()
}

/// A role's allowed and forbidden direct dependencies: `(dependency role,
/// dependency path, allowed)`.
type RoleCases = &'static [(Role, &'static str, bool)];

fn assert_role_cases(from: Role, cases: RoleCases) {
    for (to, path, allowed) in cases {
        assert_eq!(
            role_allows(from, *to, path),
            *allowed,
            "{from:?} -> {to:?} ({path})"
        );
    }
}

const PROTOCOL_CORE: Role = Role::Protocol(ProtocolRole::Core);
const PROTOCOL_RUNTIME: Role = Role::Protocol(ProtocolRole::Runtime);
const PROTOCOL_PORT: Role = Role::Protocol(ProtocolRole::Port);
const PROTOCOL_WIRE: Role = Role::Protocol(ProtocolRole::Wire);

#[test]
fn facts_pac_and_platform_contracts_stand_on_values_alone() {
    assert_role_cases(
        Role::Facts,
        &[
            (Role::SharedVocabulary, "protocols/radio/regulatory", true),
            (Role::Portable, "portable/memory/placement", true),
            (Role::Root, "soc/espressif/esp32s31/root", false),
            (
                Role::HardwareDriver,
                "soc/espressif/family/radio/coex",
                false,
            ),
            (
                PROTOCOL_PORT,
                "protocols/ieee80211/contracts/lower-mac",
                false,
            ),
        ],
    );
    assert_role_cases(
        Role::Pac,
        &[
            (Role::HardwareAccess, "portable/machine/mmio", true),
            (Role::Facts, "soc/espressif/esp32s31/knowledge", true),
            (
                Role::HardwareDriver,
                "soc/espressif/family/radio/coex",
                false,
            ),
            (Role::Root, "soc/espressif/esp32s31/root", false),
        ],
    );
    assert_role_cases(
        Role::PlatformContract,
        &[
            (Role::HardwareAccess, "portable/machine/riscv", true),
            (
                Role::PlatformContract,
                "soc/espressif/family/contracts/layout",
                true,
            ),
            (
                Role::Platform,
                "soc/espressif/family/platform/runtime",
                false,
            ),
            (Role::Root, "soc/espressif/esp32s31/root", false),
        ],
    );
}

#[test]
fn what_the_code_runs_on_stands_on_blocks_and_knows_no_root() {
    assert_eq!(
        role("soc/espressif/esp32s31/platform"),
        Some(Role::ChipPlatform)
    );
    assert_role_cases(
        Role::ChipPlatform,
        &[
            (Role::Pac, "soc/espressif/esp32s31/pac", true),
            (
                Role::ChipBlock,
                "soc/espressif/esp32s31/ip/interrupt-core/block",
                true,
            ),
            (Role::Unit, "ip/riscv/clic/block", true),
            (
                Role::PlatformContract,
                "soc/espressif/family/contracts/platform",
                true,
            ),
            (Role::Root, "soc/espressif/esp32s31/root", false),
            (
                Role::IpDriver,
                "soc/espressif/esp32s31/drivers/cache",
                false,
            ),
            (Role::HardwareDriver, "soc/espressif/family/boot", false),
            (
                Role::Platform,
                "soc/espressif/family/platform/executor",
                false,
            ),
            (PROTOCOL_WIRE, "protocols/ieee80211/wire", false),
        ],
    );
}

#[test]
fn the_root_implements_family_ports_and_runs_no_chip_driver_or_protocol() {
    assert_role_cases(
        Role::Root,
        &[
            (Role::Pac, "soc/espressif/esp32s31/pac", true),
            (Role::ChipPlatform, "soc/espressif/esp32s31/platform", true),
            (
                Role::PlatformContract,
                "soc/espressif/family/contracts/platform",
                true,
            ),
            (Role::HardwareDriver, "soc/espressif/family/boot", true),
            (
                Role::HardwareDriver,
                "soc/espressif/esp32s31/drivers/radio/phy",
                false,
            ),
            (
                Role::ChipAdapter,
                "soc/espressif/esp32s31/drivers/radio/ieee80211",
                false,
            ),
            (
                Role::Platform,
                "soc/espressif/family/platform/runtime",
                false,
            ),
            (Role::HostLink, "protocols/host-link/wire", false),
            (
                Role::SharedVocabulary,
                "protocols/radio/contracts/installation",
                false,
            ),
            (
                PROTOCOL_PORT,
                "protocols/ieee80211/contracts/lower-mac",
                false,
            ),
        ],
    );
}

/// A line and its frame are formats that the early writer takes; the link itself is above it.
#[test]
fn the_early_writer_takes_a_line_and_no_link() {
    for role in [Role::PlatformContract, Role::HardwareDriver, Role::Platform] {
        assert_role_cases(
            role,
            &[
                (Role::HostLink, "protocols/host-link/line", true),
                (Role::HostLink, "protocols/host-link/wire", true),
                (Role::HostLink, "protocols/host-link/device", false),
            ],
        );
    }
}

#[test]
fn a_port_s_part_knows_the_port_and_no_chip() {
    assert_role_cases(
        Role::Protocol(ProtocolRole::PortPart),
        &[
            (
                PROTOCOL_PORT,
                "protocols/ieee80211/contracts/lower-mac",
                true,
            ),
            (PROTOCOL_WIRE, "protocols/ieee80211/wire", true),
            (Role::Portable, "portable/memory/dma", true),
            (PROTOCOL_CORE, "protocols/ieee80211/core/datapath", false),
            (Role::Unit, "ip/espressif/wifi-mac/block", false),
            (Role::Root, "soc/espressif/esp32s31/root", false),
        ],
    );
}

#[test]
fn drivers_and_adapters_stand_on_the_root_and_the_port_never_above_it() {
    let below = [
        (Role::Root, "soc/espressif/esp32s31/root", true),
        (
            Role::HardwareDriver,
            "soc/espressif/family/radio/coex",
            true,
        ),
        (
            Role::Protocol(ProtocolRole::PortPart),
            "protocols/ieee80211/transmit-book",
            true,
        ),
        (
            Role::PlatformContract,
            "soc/espressif/family/interrupt-table",
            true,
        ),
        (
            Role::ObservationContract,
            "protocols/radio/instrumentation",
            true,
        ),
        (
            PROTOCOL_PORT,
            "protocols/ieee80211/contracts/lower-mac",
            true,
        ),
        (PROTOCOL_WIRE, "protocols/ieee80211/wire", true),
        (PROTOCOL_CORE, "protocols/ieee80211/core/roles/sta", false),
        (PROTOCOL_RUNTIME, "protocols/ieee80211/runtime", false),
        (
            Role::CoreSidePolicy,
            "soc/espressif/family/radio/ieee80211/policy",
            false,
        ),
        (Role::Pac, "soc/espressif/esp32s31/pac", false),
        // For the name of the chip's places alone: a driver forbids `unsafe`, so it makes no block over one.
        (Role::HardwareAccess, "portable/machine/mmio", true),
        (Role::HardwareAccess, "portable/machine/riscv", false),
        (
            Role::Platform,
            "soc/espressif/family/platform/runtime",
            false,
        ),
        (
            Role::Composition,
            "soc/espressif/esp32s31/composition",
            false,
        ),
        (Role::HilAgent, "protocols/hil/agent", false),
    ];
    for from in [Role::HardwareDriver, Role::ChipAdapter] {
        for (to, path, allowed) in below {
            assert_eq!(role_allows(from, to, path), allowed, "{from:?} -> {path}");
        }
    }
    assert!(role_allows(
        Role::ChipAdapter,
        Role::ChipAdapter,
        "soc/espressif/esp32s31/drivers/radio/ieee80211"
    ));
}

#[test]
fn core_side_policy_stays_with_the_cores_and_the_platform_reaches_no_chip_root() {
    assert_role_cases(
        Role::CoreSidePolicy,
        &[
            (PROTOCOL_CORE, "protocols/ieee80211/core/upper-mac", true),
            (PROTOCOL_RUNTIME, "protocols/ieee80211/runtime", false),
            (Role::Root, "soc/espressif/esp32s31/root", false),
        ],
    );
    assert_role_cases(
        Role::Platform,
        &[
            (
                Role::PlatformContract,
                "soc/espressif/family/contracts/platform",
                true,
            ),
            (Role::HardwareDriver, "soc/espressif/family/boot", true),
            (
                Role::HardwareDriver,
                "soc/espressif/esp32s31/drivers/radio/phy",
                false,
            ),
            (Role::Root, "soc/espressif/esp32s31/root", false),
            (
                Role::ChipAdapter,
                "soc/espressif/esp32s31/drivers/radio/ieee80211",
                false,
            ),
            (
                PROTOCOL_PORT,
                "protocols/ieee80211/contracts/lower-mac",
                false,
            ),
        ],
    );
}

#[test]
fn an_operation_of_the_chip_joins_its_drivers_and_no_radio_stands_on_it() {
    assert_eq!(
        role("soc/espressif/esp32s31/sleep"),
        Some(Role::ChipOperation)
    );
    assert_role_cases(
        Role::ChipOperation,
        &[
            (Role::Root, "soc/espressif/esp32s31/root", true),
            (Role::IpDriver, "soc/espressif/esp32s31/drivers/psram", true),
            (Role::ChipBlock, "soc/espressif/esp32s31/ip/pmu/block", true),
            (Role::UnitOrder, "ip/espressif/systimer/access-order", true),
            (Role::HardwareDriver, "soc/espressif/family/boot", true),
            (Role::Pac, "soc/espressif/esp32s31/pac", false),
            (
                Role::HardwareDriver,
                "soc/espressif/esp32s31/drivers/radio/phy",
                false,
            ),
            (
                Role::ChipAdapter,
                "soc/espressif/esp32s31/drivers/radio/session",
                false,
            ),
            (PROTOCOL_WIRE, "protocols/ieee80211/wire", false),
            (
                Role::Platform,
                "soc/espressif/family/platform/executor",
                false,
            ),
            (
                Role::Composition,
                "soc/espressif/esp32s31/composition",
                false,
            ),
        ],
    );
    const SLEEP: &str = "soc/espressif/esp32s31/sleep";
    for from in [Role::Composition, Role::Application] {
        assert!(role_allows(from, Role::ChipOperation, SLEEP), "{from:?}");
    }
    for from in [
        Role::ChipAdapter,
        Role::HardwareDriver,
        Role::IpDriver,
        Role::Root,
        Role::Platform,
    ] {
        assert!(!role_allows(from, Role::ChipOperation, SLEEP), "{from:?}");
    }
}

#[test]
fn only_a_composition_assembles_runtimes_and_backends() {
    assert_role_cases(
        Role::Composition,
        &[
            (PROTOCOL_RUNTIME, "protocols/ieee80211/runtime", true),
            (PROTOCOL_CORE, "protocols/ieee80211/core/roles/sta", true),
            (
                Role::ChipAdapter,
                "soc/espressif/esp32s31/drivers/radio/ieee80211",
                true,
            ),
            (
                Role::Platform,
                "soc/espressif/family/platform/executor",
                true,
            ),
            (Role::Pac, "soc/espressif/esp32s31/pac", false),
            (Role::HilAgent, "protocols/hil/agent", false),
            (Role::HilImage, "hil/images/aes", false),
            (Role::Image, "hil/probes/esp32s31-flash-reset", false),
        ],
    );
    assert!(!keeps_the_backend_rule(Role::Composition));
    for keeps in [
        Role::Facts,
        Role::Pac,
        Role::Root,
        Role::HardwareDriver,
        Role::ChipAdapter,
        Role::PlatformContract,
        Role::Platform,
        Role::ObservationContract,
        Role::Protocol(ProtocolRole::Conformance),
        Role::Protocol(ProtocolRole::Model),
    ] {
        assert!(keeps_the_backend_rule(keeps), "{keeps:?}");
    }
    let roles = BTreeMap::from([
        ("adapter".into(), Role::ChipAdapter),
        ("driver".into(), Role::HardwareDriver),
        ("composition".into(), Role::Composition),
        ("runtime".into(), PROTOCOL_RUNTIME),
    ]);
    let graph = BTreeMap::from([
        ("adapter".into(), BTreeSet::from(["driver".into()])),
        ("driver".into(), BTreeSet::from(["runtime".into()])),
        (
            "composition".into(),
            BTreeSet::from(["adapter".into(), "runtime".into()]),
        ),
    ]);
    let violations = roles
        .iter()
        .filter(|(_, role)| keeps_the_backend_rule(**role))
        .flat_map(|(name, _)| backend_core_paths(&graph, &roles, name))
        .collect::<Vec<_>>();
    assert_eq!(
        violations,
        ["adapter -> driver -> runtime", "driver -> runtime"]
    );
}

#[test]
fn an_observation_contract_names_values_and_no_owner() {
    assert_role_cases(
        Role::ObservationContract,
        &[
            (Role::Portable, "portable/records/trace", true),
            (PROTOCOL_WIRE, "protocols/ieee80211/wire", true),
            (PROTOCOL_CORE, "protocols/ieee80211/core/roles/sta", false),
            (PROTOCOL_RUNTIME, "protocols/ieee80211/runtime", false),
            (Role::Root, "soc/espressif/esp32s31/root", false),
            (
                Role::ChipAdapter,
                "soc/espressif/esp32s31/drivers/radio/ieee80211",
                false,
            ),
            (
                Role::Platform,
                "soc/espressif/family/platform/runtime",
                false,
            ),
        ],
    );
}

#[test]
fn hil_roles_keep_radio_out_of_the_framework_and_images_on_oer() {
    assert_role_cases(
        Role::HilProtocol,
        &[
            (Role::Portable, "portable/memory/placement", true),
            (Role::HostLink, "protocols/host-link/wire", true),
            (
                PROTOCOL_PORT,
                "protocols/ieee80211/contracts/lower-mac",
                false,
            ),
            (Role::Root, "soc/espressif/esp32s31/root", false),
        ],
    );
    assert_role_cases(
        Role::HilAgent,
        &[
            (Role::HilProtocol, "protocols/hil/protocol", true),
            (Role::Portable, "portable/records/trace", true),
            (PROTOCOL_WIRE, "protocols/ieee80211/wire", false),
            (
                Role::ChipAdapter,
                "soc/espressif/esp32s31/drivers/radio/ieee80211",
                false,
            ),
            (Role::HardwareAccess, "portable/machine/mmio", false),
        ],
    );
    assert_role_cases(
        Role::HilChipAgent,
        &[
            (Role::Application, "oer", false),
            (Role::HilAgent, "protocols/hil/agent", true),
            (
                Role::Composition,
                "soc/espressif/esp32s31/composition",
                true,
            ),
            (
                Role::Platform,
                "soc/espressif/family/platform/runtime",
                true,
            ),
            (Role::HardwareAccess, "portable/machine/riscv", true),
            (Role::HardwareAccess, "portable/machine/mmio", false),
            (Role::HilBinding, "hil/services/example", false),
            (Role::Root, "soc/espressif/esp32s31/root", false),
        ],
    );
    assert_role_cases(
        Role::HilBinding,
        &[
            (Role::HilAgent, "protocols/hil/agent", true),
            (PROTOCOL_RUNTIME, "protocols/ieee80211/runtime", true),
            (Role::Portable, "portable/memory/placement", true),
            (Role::Portable, "portable/time/values", true),
            (Role::Portable, "portable/time/contracts/clock", false),
            (Role::Root, "soc/espressif/esp32s31/root", false),
            (
                Role::ChipAdapter,
                "soc/espressif/esp32s31/drivers/radio/ieee80211",
                false,
            ),
        ],
    );
    assert_role_cases(
        Role::HilPlan,
        &[
            (Role::SharedVocabulary, "protocols/network/core", true),
            (Role::SharedVocabulary, "protocols/network/runtime", true),
            (Role::SharedVocabulary, "protocols/radio/regulatory", false),
            (Role::Portable, "portable/time/values", true),
            (Role::Application, "oer", false),
            (Role::HilLibrary, "hil/echo", false),
            (
                Role::Composition,
                "soc/espressif/esp32s31/composition",
                false,
            ),
        ],
    );
    assert_role_cases(Role::HilLibrary, &[(Role::HilPlan, "hil/plan", true)]);
    assert_role_cases(
        Role::HilImage,
        &[
            (Role::Application, "oer", true),
            (Role::HilPlan, "hil/plan", false),
            (Role::HilBinding, "protocols/ieee80211/hil", true),
            (Role::HilChipAgent, "hil/agent", true),
            (
                Role::Composition,
                "soc/espressif/esp32s31/composition",
                false,
            ),
            (
                Role::Platform,
                "soc/espressif/family/platform/executor",
                false,
            ),
            (
                Role::ObservationContract,
                "protocols/radio/instrumentation",
                false,
            ),
            (Role::Root, "soc/espressif/esp32s31/root", false),
            (Role::Pac, "soc/espressif/esp32s31/pac", false),
            (
                Role::HardwareDriver,
                "soc/espressif/esp32s31/drivers/radio/phy",
                false,
            ),
            (
                Role::ChipAdapter,
                "soc/espressif/esp32s31/drivers/radio/ieee80211",
                false,
            ),
            (PROTOCOL_CORE, "protocols/ieee80211/core/roles/sta", false),
            (
                PROTOCOL_PORT,
                "protocols/ieee80211/contracts/lower-mac",
                false,
            ),
            (PROTOCOL_WIRE, "protocols/ieee80211/wire", false),
            (Role::Image, "hil/probes/esp32s31-flash-reset", false),
        ],
    );
}

#[test]
fn the_role_rule_judges_listed_packages_by_their_optional_target_and_aliased_edges() {
    let manifest = |dependencies: &str| -> BTreeSet<String> {
        let manifest: toml::Value = toml::from_str(dependencies).expect("manifest");
        let workspace: toml::Value = toml::from_str("[dependencies]").expect("workspace");
        normal_dependencies(&manifest, &workspace)
    };
    let members = [
        Member {
            dependencies: manifest(
                r#"
[dependencies]
pac = { package = "oer-soc-espressif-esp32s31-pac", version = "1" }
[target.'cfg(target_arch = "riscv32")'.dependencies]
phy = { package = "oer-soc-espressif-esp32s31-drivers-radio-phy", version = "1", optional = true }
[dev-dependencies]
adapter = { package = "oer-soc-espressif-esp32s31-drivers-radio-ieee80211", version = "1" }
"#,
            ),
            ..member(
                "soc/espressif/esp32s31/root",
                "oer-soc-espressif-esp32s31-root",
                Built::Library,
                &[],
            )
        },
        member(
            "soc/espressif/esp32s31/pac",
            "oer-soc-espressif-esp32s31-pac",
            Built::Library,
            &[],
        ),
        member(
            "soc/espressif/esp32s31/drivers/radio/phy",
            "oer-soc-espressif-esp32s31-drivers-radio-phy",
            Built::Library,
            &[],
        ),
        member(
            "protocols/ieee80211/runtime",
            "oer-protocols-ieee80211-runtime",
            Built::Library,
            &[],
        ),
        member(
            "hil/images/aes",
            "oer-firmware-hil-esp32s31",
            Built::Executable,
            &["oer-soc-espressif-esp32s31-root"],
        ),
        // A package without a listed role is the completeness rule's failure,
        // not an allowed edge.
        member(
            "soc/espressif/esp32s31/unlisted",
            "oer-esp32s31-unlisted",
            Built::Library,
            &["oer-protocols-ieee80211-runtime"],
        ),
    ];
    let edge = |from: &str, to: &str| (from.to_owned(), to.to_owned());
    assert_eq!(
        forbidden_edges(&members, outside_its_role),
        BTreeSet::from([
            edge(
                "soc/espressif/esp32s31/root",
                "soc/espressif/esp32s31/drivers/radio/phy"
            ),
            edge("hil/images/aes", "soc/espressif/esp32s31/root"),
        ])
    );
}

#[test]
fn a_bridge_stands_on_the_borders_of_its_two_sides_and_on_neither_side() {
    let takes = |path: &str| role_allows(Role::Bridge, role(path).expect(path), path);
    for border in [
        "protocols/ieee802/wire",
        "protocols/ieee80211/wire",
        "protocols/ieee80211/contracts/lower-mac",
        "protocols/ieee80211/core/datapath",
        "protocols/network/wire",
        "protocols/network/contracts/ethernet",
        "portable/memory/hand-over",
        "portable/values/bounded",
    ] {
        assert!(takes(border), "{border}");
    }
    for side in [
        "protocols/ieee80211/core/roles/sta",
        "protocols/ieee80211/core/upper-mac",
        "protocols/ieee80211/core/installation",
        "protocols/ieee80211/runtime",
        "protocols/network/core",
        "protocols/network/runtime",
        "soc/espressif/esp32s31/root",
        "soc/espressif/family/interrupt-table",
        "soc/espressif/family/platform/executor",
        "soc/espressif/esp32s31/composition",
    ] {
        assert!(!takes(side), "{side}");
    }
    let bridge = "oer-protocols-bridges-ieee80211-ethernet";
    let of_it: Vec<_> = crate::tree::packages(&crate::tree::root())
        .into_iter()
        .filter(|(path, manifest)| {
            path.starts_with("protocols/")
                && toml::to_string(manifest)
                    .expect("a manifest")
                    .contains(bridge)
        })
        .map(|(path, _)| path)
        .collect();
    assert_eq!(
        of_it,
        ["protocols/bridges/ieee80211-ethernet"],
        "neither side names it"
    );
}
