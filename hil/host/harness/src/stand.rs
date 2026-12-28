//! The scenario's session on the stand: its image built, its board leased
//! from the LAB service and written, and the link on the board's console.
//! [`Session::finish`] checks the device under test at the end of the
//! cases and [`Session::release`] ends the lease with the LAB service's
//! report of the board's end state; dropping the session releases the link
//! and the lease without that report, also when a stage of opening failed.
//! The service owns the board throughout: every write, reset and console
//! goes through it, and it alone brings the board to its end state.

use std::{
    num::NonZeroU32,
    path::Path,
    path::PathBuf,
    sync::{Mutex, PoisonError},
    time::Duration,
};

use oer_board_host_link::Link;
use oer_build_image_build::images;
use oer_build_image_bundle::ImageBundle;
use oer_lab_client::{
    client::Client,
    protocol::{LeaseRequest, Operation},
};
use oer_lab_model::{BoardRole, Stand};
use oer_lab_records::{
    claims::{AIR, Claim},
    journal::ImageIdentity,
};

use crate::finish::{self, Cleanup, Ending, Waits};
use crate::operate::{Equipment, Started};
use crate::{Need, Scenario};

pub(crate) type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// How finishing waits for the device under test.
pub(crate) const WAITS: Waits = Waits {
    probe: Duration::from_secs(2),
};

/// The features a scenario asks of its images, by role, in Cargo's words.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Choice {
    pub(crate) features: crate::build::RoleFeatures,
    pub(crate) default_features: bool,
    /// What becomes of a check that an image breaks: a refusal before any board is leased, or
    /// its name in the run's last line.
    pub(crate) broken: images::WhenBroken,
    /// The seed every image is shuffled by.
    pub(crate) layout_seed: Option<NonZeroU32>,
}

/// What a run takes of the stand: each role's board, as the command line names it, and what
/// its cases need.
#[derive(Clone, Debug, Default)]
pub(crate) struct Selection {
    /// `role=board`, or a bare board for a scenario of one device.
    pub(crate) boards: Vec<String>,
    /// What the run's cases need beside the boards.
    pub(crate) needs: Vec<Need>,
}

/// One device under test of the session. Declared in drop order: the link
/// closes its console before the lease ends with the client.
pub(crate) struct SessionDevice {
    link: Option<Link>,
    image_crc32: u32,
    /// What the image was built with, as its bundle records it.
    built: oer_build_image_bundle::BuildChoice,
    /// The seed the image was shuffled by, as its bundle records it.
    layout_seed: Option<NonZeroU32>,
    board: StandBoard,
    /// The board's stand-file id.
    board_id: String,
    /// The functions of the images written, which name an examination's
    /// addresses.
    images: Vec<oer_board_host_link::Functions>,
    /// What the numbers of the image's log stand for.
    texts: Option<oer_build_image_bundle::texts::Texts>,
    /// The chip the image is for.
    chip: String,
    /// The run's copies of its ELF files, by what each is.
    elfs: Vec<(&'static str, PathBuf)>,
    /// The checks of the linked image that it broke.
    broken: Vec<crate::run::Broken>,
    /// The bounds of the image's stacks.
    bounds: crate::stacks::Bounds,
}

impl SessionDevice {
    /// The checks of the linked image that it broke.
    pub(crate) fn broken(&self) -> &[crate::run::Broken] {
        &self.broken
    }

    /// The bounds of the image's stacks, as its build proved them.
    pub(crate) fn bounds(&self) -> &crate::stacks::Bounds {
        &self.bounds
    }

    /// The chip the image is for.
    pub(crate) fn chip(&self) -> &str {
        &self.chip
    }

    /// The run's copies of the image's ELF files, by what each is.
    pub(crate) fn elfs(&self) -> &[(&'static str, PathBuf)] {
        &self.elfs
    }

    /// What the image was built with.
    pub(crate) fn built(&self) -> &oer_build_image_bundle::BuildChoice {
        &self.built
    }

    /// The seed the image was shuffled by, as its bundle records it.
    pub(crate) fn layout_seed(&self) -> Option<NonZeroU32> {
        self.layout_seed
    }

    /// The board's stand-file id.
    pub(crate) fn board_id(&self) -> &str {
        &self.board_id
    }

    /// The link the session opened, for the cases.
    pub(crate) fn take_link(&mut self) -> Option<Link> {
        self.link.take()
    }

    /// The board, for resets during the cases.
    pub(crate) fn board(&self) -> &StandBoard {
        &self.board
    }

    /// The built image's identity, which the board must report.
    pub(crate) fn image_crc32(&self) -> u32 {
        self.image_crc32
    }

    /// The functions of the images written to the board.
    pub(crate) fn images(&self) -> &[oer_board_host_link::Functions] {
        &self.images
    }

    /// What the numbers of the image's log stand for.
    pub(crate) fn texts(&self) -> Option<&oer_build_image_bundle::texts::Texts> {
        self.texts.as_ref()
    }
}

/// The table of texts of `role`'s `bundle`, copied into the run's folder `run` as the ELF files
/// are. Without one the lines of the image's log are numbers, said on standard error; it decides
/// nothing.
fn texts(
    bundle: &ImageBundle,
    run: &Path,
    role: &str,
) -> Option<oer_build_image_bundle::texts::Texts> {
    let built = bundle.texts()?;
    let copy = run.join(format!("{role}-texts.json"));
    let read = || -> Result<_> {
        std::fs::create_dir_all(run)?;
        std::fs::copy(&built, &copy)?;
        Ok(serde_json::from_slice(&std::fs::read(&copy)?)?)
    };
    read()
        .inspect_err(|error| eprintln!("hil: {} is not in the run: {error}", built.display()))
        .ok()
}

/// The runtime and bootstrap ELF files of `role`'s `bundle`, copied into the
/// run's folder `run`: another build may write over the bundle while the run
/// waits for its board. One that cannot be copied is left out, said on
/// standard error; it decides nothing.
fn elfs(bundle: &ImageBundle, run: &Path, role: &str) -> Vec<(&'static str, PathBuf)> {
    let mut files = vec![("runtime", bundle.runtime_elf())];
    files.extend(bundle.bootstrap_elf().map(|path| ("bootstrap", path)));
    files
        .into_iter()
        .filter_map(|(label, built)| {
            let copy = run.join(format!("{role}-{label}.elf"));
            match std::fs::create_dir_all(run).and_then(|()| std::fs::copy(&built, &copy)) {
                Ok(_) => Some((label, copy)),
                Err(error) => {
                    eprintln!("hil: {} is not in the run: {error}", built.display());
                    None
                }
            }
        })
        .collect()
}

/// The functions of the image's ELF files `elfs`: an
/// examination names its addresses by them. A file that cannot be read
/// leaves its image out, said on standard error; it decides nothing.
fn images(elfs: &[(&'static str, PathBuf)]) -> Vec<oer_board_host_link::Functions> {
    elfs.iter()
        .filter_map(|(label, path)| {
            match std::fs::read(path)
                .map_err(|error| error.to_string())
                .and_then(|bytes| oer_board_host_link::Functions::of_elf(label, &bytes))
            {
                Ok(image) => Some(image),
                Err(error) => {
                    eprintln!("hil: {} names no function: {error}", path.display());
                    None
                }
            }
        })
        .collect()
}

pub(crate) struct Session {
    devices: Vec<SessionDevice>,
    equipment: StandEquipment,
    /// The lease's client, which every board of the session shares.
    client: std::rc::Rc<Mutex<Client>>,
    /// The checkout the scenario runs in.
    root: PathBuf,
    /// The checkout's source when the images were built.
    source: crate::source::Source,
}

/// The choice a scenario's image was built with: a HIL image is a
/// package of this workspace.
///
/// # Errors
///
/// The bundle is an ESP-IDF catalog build, which has no choice of features.
pub(crate) fn package_choice(
    build: &oer_build_image_bundle::Build,
) -> Result<oer_build_image_bundle::BuildChoice> {
    match build {
        oer_build_image_bundle::Build::Package(choice) => Ok(choice.clone()),
        oer_build_image_bundle::Build::EspIdf => Err(
            "the scenario's image is an ESP-IDF catalog build, not a package of this workspace"
                .into(),
        ),
    }
}

impl Session {
    /// Resolve each role's board (the one device under test of the image's
    /// chip for a scenario of one) and the stand owner, then
    /// build each role's image, lease the boards, write each image unless its
    /// board runs it, and open each link with a reset. A selection or an
    /// owner that cannot be resolved fails before the build. Git and the
    /// image pipeline start under `parent`.
    pub(crate) fn open(
        parent: oer_os_process::Parent,
        scenario: &Scenario,
        selection: &Selection,
        choice: &Choice,
    ) -> Result<Self> {
        let root = oer_build_repository_checkout::Checkout::discover("HIL scenario")?.root;
        // Read before the build: the images are built from this checkout.
        let source = crate::source::Source::read(parent, &root)?;
        let stand = Stand::load(&oer_os_files::Host, &oer_lab_model::path()?)?;
        let (boards, owner) = resolve(&stand, scenario, selection, || {
            Ok(oer_lab_client::owner::from_environment()?.to_string())
        })?;
        let run = run_folder(&root, scenario);
        let mut bundles = Vec::with_capacity(boards.len());
        for (at, role) in scenario.roles().iter().enumerate() {
            let (bundle, broken, bounds) =
                build(parent, &root, role.image, choice.features.of(at), choice)?;
            let built = package_choice(&bundle.build)?;
            let image_crc32 = bundle
                .staged
                .as_ref()
                .map(|staged| staged.runtime_crc32)
                .ok_or("the image is not staged: it has no identity to check")?;
            let elfs = elfs(&bundle, &run, role.name);
            let texts = texts(&bundle, &run, role.name);
            bundles.push((bundle, built, image_crc32, elfs, texts, broken, bounds));
        }
        let mut client = Client::open(parent, &format!("hil {}", scenario.name))?;
        let names = boards
            .iter()
            .map(|board| board.id.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        eprintln!("hil: waiting for {names}");
        let macs = boards
            .iter()
            .map(|board| board.mac.clone())
            .collect::<Vec<_>>();
        let claims = claims(&macs, scenario, &selection.needs);
        oer_lab_client::client::prepare(parent, &claims)?;
        client.acquire(
            LeaseRequest {
                owner: owner.clone(),
                work: format!("hil {}", scenario.name),
                scenarios: vec![scenario.name.to_owned()],
                run: None,
                claims,
                maintenance: None,
                divisible: false,
            },
            &mut |message| eprintln!("hil: {message}"),
        )?;
        let client = std::rc::Rc::new(Mutex::new(client));
        let mut devices = Vec::with_capacity(boards.len());
        for ((board, role), (bundle, built, image_crc32, elfs, texts, broken, bounds)) in
            boards.iter().zip(scenario.roles()).zip(bundles)
        {
            let stand_board = StandBoard {
                parent,
                client: std::rc::Rc::clone(&client),
                board: board.mac.clone(),
                owner: owner.clone(),
            };
            stand_board.write(&root, role.image, &bundle)?;
            let link = stand_board.link(true)?;
            devices.push(SessionDevice {
                link: Some(link),
                image_crc32,
                built,
                layout_seed: bundle.layout_seed,
                board: stand_board,
                board_id: board.id.clone(),
                images: images(&elfs),
                texts,
                chip: bundle.chip.clone(),
                elfs,
                broken,
                bounds,
            });
        }
        let equipment = StandEquipment {
            client: std::rc::Rc::clone(&client),
            run,
        };
        Ok(Self {
            devices,
            equipment,
            client,
            root,
            source,
        })
    }

    /// The checkout the scenario runs in.
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// The checkout's source the images were built from.
    pub(crate) fn source(&self) -> &crate::source::Source {
        &self.source
    }

    /// The equipment that the lease holds, and the run's files.
    pub(crate) fn equipment(&self) -> &StandEquipment {
        &self.equipment
    }

    /// The devices under test, in the scenario's order of roles.
    pub(crate) fn devices(&self) -> &[SessionDevice] {
        &self.devices
    }

    /// The same, to take their links.
    pub(crate) fn devices_mut(&mut self) -> &mut [SessionDevice] {
        &mut self.devices
    }

    /// How each device under test on its link ended the cases its ending
    /// describes; the links stay with the session until its lease ends. The
    /// first device left unclean is the session's cleanup.
    pub(crate) fn finish(&mut self, links: Vec<Option<Link>>, endings: &[Ending]) -> Cleanup {
        let mut cleanup = Cleanup::Clean;
        for ((device, link), ending) in self.devices.iter_mut().zip(links).zip(endings) {
            let ended = finish::finish(link.as_ref(), device.image_crc32, *ending, WAITS);
            device.link = link;
            if cleanup == Cleanup::Clean {
                cleanup = ended;
            }
        }
        cleanup
    }

    /// Close the links and finish the lease: the
    /// LAB service stops its operations and confirms the boards' end state,
    /// or says why not.
    pub(crate) fn release(&mut self) -> std::result::Result<(), String> {
        for device in &mut self.devices {
            drop(device.link.take());
        }
        self.client
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .release()
            .into_result()
    }
}

/// A leased board, reached through the service; its write asks Git under
/// `parent`.
pub(crate) struct StandBoard {
    parent: oer_os_process::Parent,
    client: std::rc::Rc<Mutex<Client>>,
    /// The board's MAC.
    board: String,
    owner: String,
}

impl StandBoard {
    fn client(&self) -> std::sync::MutexGuard<'_, Client> {
        self.client.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Run `operation` to its result, its output discarded.
    fn run(&self, operation: Operation) -> std::result::Result<serde_json::Value, String> {
        self.client().run(operation, &mut std::io::sink(), None)
    }

    /// Write `bundle` unless the board runs it; the service journals it.
    fn write(&self, root: &Path, image: &str, bundle: &ImageBundle) -> Result<()> {
        eprintln!("hil: writing {image} unless the board runs it");
        let git = |arguments: &[&str]| {
            oer_build_repository_checkout::git::text(self.parent, root, arguments).ok()
        };
        let written = self.run(Operation::Flash {
            board: self.board.clone(),
            bundle: bundle.directory().display().to_string(),
            image: ImageIdentity {
                name: image.to_owned(),
                sha256: String::new(),
                commit: git(&["rev-parse", "HEAD"]),
                dirty: git(&["status", "--porcelain"]).map(|status| !status.is_empty()),
                origin: std::env::args().collect::<Vec<_>>().join(" "),
            },
            owner: self.owner.clone(),
            skip_carried: true,
        })?;
        if written.get("written") == Some(&serde_json::Value::Bool(false)) {
            eprintln!("hil: the board runs {image} already");
        }
        Ok(())
    }

    /// A link on the board's console, opened with a reset into its image
    /// when `reset`.
    fn link(&self, reset: bool) -> std::result::Result<Link, String> {
        let console = self.client().start(Operation::Console {
            board: self.board.clone(),
            reset,
        })?;
        let line = oer_lab_client::line::bridge(console).map_err(|error| error.to_string())?;
        Link::start(
            Box::new(line),
            std::sync::Arc::new(oer_os_clock::HostClock::new()),
        )
        .map_err(|error| error.to_string())
    }
}

impl finish::Board for StandBoard {
    fn examine(&self) -> std::result::Result<serde_json::Value, String> {
        self.run(Operation::Examine {
            board: self.board.clone(),
        })
    }

    fn reset(&self) -> std::result::Result<(), String> {
        self.run(Operation::Reset {
            board: self.board.clone(),
            path: None,
        })
        .map(drop)
    }

    fn power_cycle(&self) -> std::result::Result<(), String> {
        self.run(Operation::Reset {
            board: self.board.clone(),
            path: Some(oer_lab_model::rom::ResetPath::Power),
        })
        .map(drop)
    }

    fn connect(&self) -> std::result::Result<Link, String> {
        self.link(false)
    }
}

/// The folder of the run of `scenario` that starts now, which stands by
/// itself: its results, the octets of the operations beside it and its images'
/// ELF files. The time is in nanoseconds: two runs never share one.
fn run_folder(root: &Path, scenario: &Scenario) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    root.join("target/hil/runs")
        .join(format!("{}-{nanos}", scenario.name))
}

/// The LAB service's operations under the run's lease, and the run's folder.
pub(crate) struct StandEquipment {
    client: std::rc::Rc<Mutex<Client>>,
    run: PathBuf,
}

impl StandEquipment {
    /// The run's results file.
    pub(crate) fn results(&self) -> PathBuf {
        self.run.join("results.json")
    }
}

/// The new file `path`, its directory made where it is missing.
pub(crate) fn new_file(path: &Path) -> std::io::Result<std::fs::File> {
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory)?;
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

impl Equipment for StandEquipment {
    fn start(&self, operation: Operation) -> std::result::Result<Started, String> {
        let mut running = self
            .client
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .start(operation)?;
        let input = running.input();
        Ok(Started {
            events: Box::new(move || running.event()),
            // An error is the service gone, whose operations end with it.
            stop: std::sync::Arc::new(move || drop(input.cancel())),
        })
    }

    fn file(
        &self,
        case: &str,
        name: &str,
    ) -> std::result::Result<(PathBuf, Box<dyn std::io::Write + Send>), String> {
        let path = self.run.join(format!("{case}-{name}"));
        let file = new_file(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        Ok((path, Box::new(file)))
    }

    fn clock(&self) -> std::sync::Arc<dyn oer_os_clock::WaitClock> {
        std::sync::Arc::new(oer_os_clock::HostClock::new())
    }
}

/// What a run of `scenario` on the boards with `macs` leases: the boards,
/// what its cases need, and the air as the scenario uses it.
fn claims(macs: &[String], scenario: &Scenario, needs: &[Need]) -> Vec<Claim> {
    let mut claims = macs
        .iter()
        .map(|mac| Claim::board(mac))
        .chain(needs.iter().flat_map(|need| need.claims()))
        .collect::<Vec<_>>();
    if let Some(mode) = scenario.air {
        claims.push(Claim {
            resource: AIR.to_owned(),
            mode,
        });
    }
    claims
}

/// Where an image built with `features` lies, `output` being its place without them: beside it, so
/// that of two roles with one image neither overwrites the other's.
fn output_of(output: &Path, features: &[String]) -> PathBuf {
    let mut name = output.file_name().unwrap_or_default().to_owned();
    for feature in features {
        name.push("+");
        name.push(feature.replace('/', "-"));
    }
    output.with_file_name(name)
}

/// Build `image` with `features` as `choice` says through the image pipeline into its bundle,
/// or refuse it by a check that it breaks; those that it broke and that did not refuse it are
/// given beside it, with the bounds of its stacks.
fn build(
    parent: oer_os_process::Parent,
    root: &Path,
    image: &str,
    features: &[String],
    choice: &Choice,
) -> Result<(ImageBundle, Vec<crate::run::Broken>, crate::stacks::Bounds)> {
    eprintln!("hil: building {image}");
    // The tree is the host's.
    let profile = oer_build_image_build::profile(&oer_os_files::Host, root, images::CHIP)?;
    let mut spec = images::spec(
        &oer_os_files::Host,
        root,
        &profile,
        image,
        choice.broken,
        oer_build_image_build::Level::Size,
        choice.layout_seed,
    )?;
    spec.output = output_of(&spec.output, features);
    spec.application.features.extend(features.iter().cloned());
    spec.application.default_features = choice.default_features;
    let oer_build_image_build::Built { bundle, report } =
        oer_build_image_build::build(parent, &spec).map_err(|error| format!("{image}: {error}"))?;
    for warning in report.warnings() {
        eprintln!("warning: {warning}");
    }
    let runtime = report
        .memory
        .elfs
        .get("runtime")
        .ok_or_else(|| format!("{image}: its report has no measure of the program"))?;
    let bounds = crate::stacks::Bounds::of(runtime);
    Ok((bundle, crate::run::Broken::of(&report), bounds))
}

/// Each role's board on `stand` as `selection` names it (the one device
/// under test of the image's chip for a scenario of one, named or not) and
/// the owner `owner` resolves, in that order: everything a run needs from
/// the stand before it builds anything.
type Resolved = (Vec<oer_lab_model::Board>, String);

fn resolve(
    stand: &Stand,
    scenario: &Scenario,
    selection: &Selection,
    owner: impl FnOnce() -> Result<String>,
) -> Result<Resolved> {
    let roles = scenario.roles();
    let resources = oer_lab_records::readiness::resources(stand);
    if let Some(missing) = selection
        .needs
        .iter()
        .filter_map(|need| need.resource())
        .find(|need| !resources.iter().any(|resource| resource == need))
    {
        return Err(
            format!("the stand file names no `{missing}`, which the run's cases need").into(),
        );
    }
    let named = |selector: &str| {
        stand
            .board(selector)
            .cloned()
            .ok_or_else(|| -> Box<dyn std::error::Error + Send + Sync> {
                format!("the stand file has no board `{selector}`").into()
            })
    };
    let boards = match (roles, selection.boards.as_slice()) {
        ([_], [selector]) if !selector.contains('=') => vec![named(selector)?],
        ([_], []) => vec![device_under_test(stand)?.clone()],
        _ => {
            let mut boards = Vec::with_capacity(roles.len());
            for role in roles {
                let prefix = format!("{}=", role.name);
                let Some(selector) = selection
                    .boards
                    .iter()
                    .find_map(|selector| selector.strip_prefix(prefix.as_str()))
                else {
                    return Err(format!(
                        "name the board of the role `{}` with --board {}=<board>",
                        role.name, role.name
                    )
                    .into());
                };
                boards.push(named(selector)?);
            }
            if let Some(unknown) = selection.boards.iter().find(|selector| {
                !roles
                    .iter()
                    .any(|role| selector.starts_with(&format!("{}=", role.name)))
            }) {
                return Err(format!("the scenario has no role for --board {unknown}").into());
            }
            boards
        }
    };
    Ok((boards, owner()?))
}

/// The one board of the image's chip that may be a device under test.
fn device_under_test(stand: &Stand) -> Result<&oer_lab_model::Board> {
    let candidates = stand
        .boards
        .iter()
        .filter(|board| board.chip == images::CHIP && board.has_role(BoardRole::Dut))
        .collect::<Vec<_>>();
    match candidates.as_slice() {
        [board] => Ok(board),
        [] => Err(format!(
            "the stand file has no {} board with the dut role",
            images::CHIP
        )
        .into()),
        _ => Err(format!(
            "the stand file has several {} boards with the dut role; name one with --board",
            images::CHIP
        )
        .into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand with `duts` boards of the image's chip that may be the
    /// device under test.
    fn stand_with(duts: usize) -> Stand {
        let mut text = String::from(
            "schema = 2\n[stand]\nid = \"t\"\nair = \"exclusive\"\n\
             [[hub]]\nid = \"h\"\nusb2 = \"1-1\"\n",
        );
        for index in 0..duts {
            text.push_str(&format!(
                "[[board]]\nid = \"dut-{index}\"\nusb-serial = \"02:00:00:00:25:6{index}\"\n\
                 chip = \"{chip}\"\nradios = [\"wifi-2g4\"]\nroles = [\"dut\", \"peer\"]\n\
                 port = {{ hub = \"h\", port = {port} }}\nreset = [\"jtag\"]\n",
                chip = images::CHIP,
                port = index + 1,
            ));
        }
        Stand::parse(&text).unwrap()
    }

    const ONE: Scenario = Scenario::new("aes", "hil-aes", &[]);
    const PAIR_ROLES: &[crate::Role] = &[
        crate::Role::new("receiver", "esp32s31-rx-ring", &[]),
        crate::Role::new("sender", "esp32s31-case-c-sender", &[]),
    ];
    const PAIR: Scenario = Scenario::with_roles("pair", PAIR_ROLES);

    fn selecting(boards: &[&str]) -> Selection {
        Selection {
            boards: boards.iter().map(|board| (*board).to_owned()).collect(),
            needs: Vec::new(),
        }
    }

    fn ids(boards: &[oer_lab_model::Board]) -> Vec<&str> {
        boards.iter().map(|board| board.id.as_str()).collect()
    }

    #[test]
    fn the_images_of_two_roles_that_differ_in_features_lie_apart() {
        let plain = Path::new("/repository/target/fw/port");
        let of = |features: &[&str]| {
            let features = features
                .iter()
                .map(|&one| one.to_owned())
                .collect::<Vec<_>>();
            super::output_of(plain, &features)
        };
        assert_eq!(of(&[]), plain);
        assert_eq!(
            of(&["ap", "oer/trace"]),
            Path::new("/repository/target/fw/port+ap+oer-trace")
        );
    }

    #[test]
    fn an_ambiguous_board_selection_fails_before_the_owner_or_the_build() {
        let stand = stand_with(2);
        let mut asked = false;
        let error = resolve(&stand, &ONE, &selecting(&[]), || {
            asked = true;
            Ok("owner".to_owned())
        })
        .unwrap_err();
        assert!(
            error.to_string().contains("name one with --board"),
            "{error}"
        );
        assert!(!asked, "the owner is asked only for a resolved board");
        let error = resolve(&stand, &ONE, &selecting(&["dut-9"]), || {
            Ok("owner".to_owned())
        })
        .unwrap_err();
        assert!(error.to_string().contains("no board `dut-9`"), "{error}");
    }

    #[test]
    fn a_named_or_single_board_resolves_with_its_owner() {
        let stand = stand_with(2);
        let (boards, owner) = resolve(&stand, &ONE, &selecting(&["dut-1"]), || {
            Ok("owner".to_owned())
        })
        .unwrap();
        assert_eq!((ids(&boards), owner.as_str()), (vec!["dut-1"], "owner"));
        let single = stand_with(1);
        let (boards, ..) =
            resolve(&single, &ONE, &selecting(&[]), || Ok("owner".to_owned())).unwrap();
        assert_eq!(ids(&boards), ["dut-0"]);
        let error = resolve(&single, &ONE, &selecting(&[]), || {
            Err("no stand owner is registered".into())
        })
        .unwrap_err();
        assert!(error.to_string().contains("no stand owner"), "{error}");
    }

    #[test]
    fn each_role_names_its_board() {
        let stand = stand_with(3);
        let owner = || Ok("owner".to_owned());
        let (boards, _) = resolve(
            &stand,
            &PAIR,
            &selecting(&["sender=dut-1", "receiver=dut-0"]),
            owner,
        )
        .unwrap();
        assert_eq!(ids(&boards), ["dut-0", "dut-1"], "the scenario's order");
        for (selection, expected) in [
            (selecting(&["receiver=dut-0"]), "--board sender=<board>"),
            (
                selecting(&["receiver=dut-0", "sender=dut-1", "other=dut-2"]),
                "no role for --board other=dut-2",
            ),
        ] {
            let error = resolve(&stand, &PAIR, &selection, owner).unwrap_err();
            assert!(error.to_string().contains(expected), "{error}");
        }
    }

    /// Before anything is built: the owner is not asked for yet.
    #[test]
    fn a_need_the_stand_file_does_not_name_is_refused() {
        let selection = Selection {
            needs: vec![Need::Exclusive("router")],
            ..selecting(&[])
        };
        let error = resolve(&stand_with(1), &ONE, &selection, || {
            panic!("the owner is asked for a run that cannot be")
        })
        .unwrap_err();
        assert!(error.to_string().contains("names no `router`"), "{error}");
    }

    #[test]
    fn a_run_leases_the_air_only_for_a_scenario_that_turns_a_radio_on() {
        let mac = "02:00:00:00:00:01";
        let macs = [mac.to_owned()];
        let quiet = Scenario::new("aes", "hil-aes", &[]);
        assert_eq!(claims(&macs, &quiet, &[]), [Claim::board(mac)]);
        assert_eq!(
            claims(&macs, &quiet.using_air(), &[]),
            [Claim::board(mac), Claim::shared(AIR)]
        );
        assert_eq!(
            claims(&macs, &quiet.using_air_exclusively(), &[]),
            [Claim::board(mac), Claim::exclusive(AIR)]
        );
    }

    #[test]
    fn a_pair_leases_both_boards_what_its_cases_need_and_the_air() {
        let macs = [
            "02:00:00:00:00:01".to_owned(),
            "02:00:00:00:00:02".to_owned(),
        ];
        let pair = PAIR.using_air_exclusively();
        assert_eq!(
            claims(&macs, &pair, &[Need::Exclusive("router")]),
            [
                Claim::board("02:00:00:00:00:01"),
                Claim::board("02:00:00:00:00:02"),
                Claim::exclusive("router"),
                Claim::exclusive(AIR)
            ]
        );
    }
}
