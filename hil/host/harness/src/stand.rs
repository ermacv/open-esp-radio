//! The scenario's session on its boards: its image built, its board held
//! and written, and the link on the board's console. Which way the boards are reached, directly or
//! through a laboratory's service, is `oer-lab-access`'s, and the same for all below.
//! [`Session::finish`] checks the device under test at the end of the
//! cases and [`Session::release`] lets the boards go, with what a laboratory reports of
//! their end; dropping the session releases the link
//! and the boards without that report, also when a stage of opening failed.

use std::{num::NonZeroU32, path::Path, path::PathBuf, rc::Rc, time::Duration};

use oer_board_host_link::Link;
use oer_build_image_build::images;
use oer_build_image_bundle::ImageBundle;
use oer_lab_access::{
    Asked, Beside, Held, Program, Reset, Start, Uses, Way,
    laboratory::{AIR, Claim, Operation},
};

use crate::finish::{self, Cleanup, Ending, Waits};
use crate::operate::{Equipment, Started, Watch};
use crate::{Need, Scenario};

pub(crate) type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// How finishing waits for the device under test.
pub(crate) const WAITS: Waits = Waits {
    probe: Duration::from_secs(2),
};

/// What the command line names of [`oer_build_image_build::Level`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, clap::ValueEnum)]
pub(crate) enum LevelArg {
    Size,
    Speed,
}

impl From<LevelArg> for oer_build_image_build::Level {
    fn from(level: LevelArg) -> Self {
        match level {
            LevelArg::Size => Self::Size,
            LevelArg::Speed => Self::Speed,
        }
    }
}

/// The features a scenario asks of its images, by role, in Cargo's words.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Choice {
    pub(crate) features: crate::build::RoleFeatures,
    pub(crate) default_features: bool,
    /// What becomes of a check that an image breaks: a refusal before any board is held, or
    /// its name in the run's last line.
    pub(crate) broken: images::WhenBroken,
    /// What every image's code is optimised for.
    pub(crate) level: oer_build_image_build::Level,
    /// The seed every image is shuffled by.
    pub(crate) layout_seed: Option<NonZeroU32>,
}

/// What a run takes of the stand: each role's board, as the command line names it, and what
/// its cases need.
#[derive(Clone, Debug)]
pub(crate) struct Selection {
    /// `role=board`, or a bare board for a scenario of one device.
    pub(crate) boards: Vec<String>,
    /// What the run's cases need beside the boards.
    pub(crate) needs: Vec<Need>,
    /// Which way the boards are reached.
    pub(crate) asked: Asked,
}

/// One device under test of the session. Declared in drop order: the link
/// closes its console before its board is let go.
pub(crate) struct SessionDevice {
    link: Option<Link>,
    image_crc32: u32,
    /// What the image was built with, as its bundle records it.
    built: oer_build_image_bundle::BuildChoice,
    /// The seed the image was shuffled by, as its bundle records it.
    layout_seed: Option<NonZeroU32>,
    board: StandBoard,
    /// The board's name: its stand-file id, or its MAC.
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

    /// The board's name: its stand-file id, or its MAC.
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
    /// Find each role's board (the one device under test of the image's
    /// chip for a scenario of one) and whether the way to it has what the run's cases need, then
    /// build each role's image, hold the boards, write each image unless its
    /// board runs it, and open each link with a reset. What cannot be had
    /// fails before the build. Git and the
    /// image pipeline start under `parent`.
    pub(crate) fn open(
        parent: oer_host_os_process::Parent,
        scenario: &Scenario,
        selection: &Selection,
        choice: &Choice,
    ) -> Result<Self> {
        let root = oer_build_repository_checkout::Checkout::discover("HIL scenario")?.root;
        // Read before the build: the images are built from this checkout.
        let source = crate::source::Source::read(parent, &root)?;
        let way = Way::choose(
            Program {
                parent,
                root: root.clone(),
                name: "hil",
                command: format!("cargo hil run {}", scenario.name),
            },
            selection.asked,
        )?;
        let beside = beside(scenario, &selection.needs);
        way.has(scenario.roles().len(), &beside)?;
        let boards = resolve(scenario, &selection.boards, |named| match named {
            Named::Any(named) => way.device(named, &[images::CHIP]),
            Named::Role(name) => way.board(Some(name), Uses::Changes(&[images::CHIP])),
        })?;
        let run = run_folder(&root, scenario);
        let mut bundles = Vec::with_capacity(boards.len());
        for role in scenario.roles() {
            let features = choice
                .features
                .of(role.name)
                .ok_or_else(|| format!("the run's features have no role `{}`", role.name))?;
            let (bundle, broken, bounds) = build(parent, &root, role.image, features, choice)?;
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
        let guest = scenario
            .guest
            .map(|image| guest(parent, &root, image))
            .transpose()?
            .map(Rc::new);
        let held = Rc::new(way.session(&boards, &beside)?);
        let mut devices = Vec::with_capacity(boards.len());
        for ((held, role), (bundle, built, image_crc32, elfs, texts, broken, bounds)) in
            held.boards().iter().zip(scenario.roles()).zip(bundles)
        {
            let (layout_seed, chip) = (bundle.layout_seed, bundle.chip.clone());
            let stand_board = StandBoard {
                held: held.clone(),
                own: (role.image, bundle),
                guest: guest.clone(),
            };
            stand_board.write(&stand_board.own)?;
            let link = stand_board.link(Start::Resets)?;
            devices.push(SessionDevice {
                link: Some(link),
                image_crc32,
                built,
                layout_seed,
                board: stand_board,
                board_id: held.name().to_owned(),
                images: images(&elfs),
                texts,
                chip,
                elfs,
                broken,
                bounds,
            });
        }
        let equipment = StandEquipment { held, run };
        Ok(Self {
            devices,
            equipment,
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

    /// Close the links and let the boards go: a laboratory's service stops its operations and resets
    /// the boards, or says what it left unavailable.
    pub(crate) fn release(&mut self) -> std::result::Result<(), String> {
        for device in &mut self.devices {
            drop(device.link.take());
        }
        self.equipment.held.end()
    }
}

/// An image as its bundle, and its name.
type Image = (&'static str, ImageBundle);

/// The bundle of the ESP-IDF catalog's `image`, built where its build is not current.
fn guest(parent: oer_host_os_process::Parent, root: &Path, image: &'static str) -> Result<Image> {
    eprintln!("hil: building {image}");
    let bundle = oer_build_image_build::esp_idf::catalog::bundle_of(parent, root, image)?
        .ok_or_else(|| format!("the ESP-IDF catalog has no image `{image}`"))?;
    Ok((image, bundle))
}

/// A board that the session holds, and what goes on it.
pub(crate) struct StandBoard {
    held: Held,
    /// The scenario's image of its role.
    own: Image,
    guest: Option<Rc<Image>>,
}

impl StandBoard {
    /// Write the image unless the board runs it.
    fn write(&self, (image, bundle): &Image) -> Result<()> {
        eprintln!("hil: writing {image} unless the board runs it");
        if !self.held.carry(image, bundle)? {
            eprintln!("hil: the board runs {image} already");
        }
        Ok(())
    }

    /// A link on the board's console, opened as `start` says.
    fn link(&self, start: Start) -> std::result::Result<Link, String> {
        let line = oer_lab_access::console::line(self.held.console(start)?)
            .map_err(|error| error.to_string())?;
        Link::start(
            Box::new(line),
            std::sync::Arc::new(oer_host_os_clock::HostClock::new()),
        )
        .map_err(|error| error.to_string())
    }

    fn reset_by(&self, reset: Reset) -> std::result::Result<(), String> {
        self.held
            .reset(reset)
            .map(drop)
            .map_err(|error| error.to_string())
    }
}

impl finish::Board for StandBoard {
    fn examine(&self) -> std::result::Result<serde_json::Value, String> {
        self.held.examine().map_err(|error| error.to_string())
    }

    fn reset(&self) -> std::result::Result<(), String> {
        self.reset_by(Reset::First)
    }

    fn power_cycle(&self) -> std::result::Result<(), String> {
        self.reset_by(Reset::Power)
    }

    fn connect(&self) -> std::result::Result<Link, String> {
        self.link(Start::Joins)
    }

    fn takes_its_guest(&self) -> std::result::Result<Box<dyn crate::guest::Wire>, String> {
        let guest = self
            .guest
            .as_deref()
            .ok_or("the scenario has no guest (Scenario::visited_by)")?;
        self.write(guest).map_err(|error| error.to_string())?;
        // Its first line says that it is ready, so it starts with somebody at the console.
        let console = self.held.console(Start::Resets)?;
        Ok(Box::new(console))
    }

    fn takes_its_own(&self) -> std::result::Result<(), String> {
        self.write(&self.own).map_err(|error| error.to_string())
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

/// The results file and the source of a run of `scenario` that got no device.
///
/// # Errors
/// There is no checkout to keep it in, or Git does not say what the source is.
pub(crate) fn unopened(
    parent: oer_host_os_process::Parent,
    scenario: &Scenario,
) -> Result<(PathBuf, crate::source::Source)> {
    let root = oer_build_repository_checkout::Checkout::discover("HIL scenario")?.root;
    let source = crate::source::Source::read(parent, &root)?;
    Ok((run_folder(&root, scenario).join("results.json"), source))
}

/// The operations on what the session holds beside its boards, and the run's folder.
pub(crate) struct StandEquipment {
    held: Rc<oer_lab_access::Session>,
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
        let mut running = self.held.start(operation)?;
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

    fn clock(&self) -> std::sync::Arc<dyn oer_host_os_clock::WaitClock> {
        std::sync::Arc::new(oer_host_os_clock::HostClock::new())
    }

    fn watch(&self, case: &'static str, within: Duration) -> Watch {
        Watch::begins(case, within)
    }
}

/// What a run of `scenario` takes beside its boards:
/// what its cases need, and the air as the scenario uses it.
fn beside(scenario: &Scenario, needs: &[Need]) -> Beside {
    let mut claims = needs
        .iter()
        .flat_map(|need| need.claims())
        .collect::<Vec<_>>();
    if let Some(mode) = scenario.air {
        claims.push(Claim {
            resource: AIR.to_owned(),
            mode,
        });
    }
    Beside {
        scenario: Some(scenario.name),
        equipment: needs.iter().filter_map(|need| need.resource()).collect(),
        claims,
    }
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
    parent: oer_host_os_process::Parent,
    root: &Path,
    image: &str,
    features: &[String],
    choice: &Choice,
) -> Result<(ImageBundle, Vec<crate::run::Broken>, crate::stacks::Bounds)> {
    eprintln!("hil: building {image}");
    // The tree is the host's.
    let profile = oer_build_image_build::profile(&oer_host_os_files::Host, root, images::CHIP)?;
    let mut spec = images::spec(
        &oer_host_os_files::Host,
        root,
        &profile,
        image,
        choice.broken,
        choice.level,
        choice.layout_seed,
    )?;
    spec.output = output_of(&spec.output, features);
    spec.application.features.extend(features.iter().cloned());
    spec.application.default_features = choice.default_features;
    let oer_build_image_build::Built {
        bundle,
        report,
        harts,
        ..
    } = oer_build_image_build::build(parent, &spec).map_err(|error| format!("{image}: {error}"))?;
    for warning in report.warnings() {
        eprintln!("warning: {warning}");
    }
    let runtime = report
        .memory
        .elfs
        .get("runtime")
        .ok_or_else(|| format!("{image}: its report has no measure of the program"))?;
    let bounds = crate::stacks::Bounds::of(runtime, &harts);
    Ok((bundle, crate::run::Broken::of(&report), bounds))
}

/// How the command line names a device's board.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Named<'a> {
    /// The one device of a scenario, named or not.
    Any(Option<&'a str>),
    /// The device of a role.
    Role(&'a str),
}

/// Each role's board, in the scenario's order, as `boards` of the command line name them and `find` finds them.
fn resolve<B>(
    scenario: &Scenario,
    boards: &[String],
    mut find: impl FnMut(Named<'_>) -> Result<B>,
) -> Result<Vec<B>> {
    let roles = scenario.roles();
    match (roles, boards) {
        ([_], []) => return Ok(vec![find(Named::Any(None))?]),
        ([_], [board]) if !board.contains('=') => {
            return Ok(vec![find(Named::Any(Some(board)))?]);
        }
        _ => {}
    }
    let of = |role: &crate::Role| {
        boards.iter().find_map(|board| {
            board
                .split_once('=')
                .filter(|(name, _)| *name == role.name)
                .map(|(_, board)| board)
        })
    };
    let mut found = Vec::with_capacity(roles.len());
    for role in roles {
        let Some(board) = of(role) else {
            return Err(format!(
                "name the board of the role `{}` with --board {}=<board>",
                role.name, role.name
            )
            .into());
        };
        if board == oer_lab_access::ANY && roles.len() > 1 {
            return Err(format!(
                "`{board}` is for a scenario of one board; name the board of the role `{}`",
                role.name
            )
            .into());
        }
        found.push(find(Named::Role(board))?);
    }
    if let Some(unknown) = boards.iter().find(|board| {
        !roles
            .iter()
            .any(|role| board.starts_with(&format!("{}=", role.name)))
    }) {
        return Err(format!("the scenario has no role for --board {unknown}").into());
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: Scenario = Scenario::new("aes", "hil-aes", &[]);
    const PAIR_ROLES: &[crate::Role] = &[
        crate::Role::new("receiver", "esp32s31-port", &[]),
        crate::Role::new("sender", "esp32s31-timer-facts", &[]),
    ];
    const PAIR: Scenario = Scenario::with_roles("pair", PAIR_ROLES);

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

    /// The boards of `scenario` as its command line `boards` names them, each as it is asked for.
    fn asked(scenario: &Scenario, boards: &[&str]) -> Result<Vec<String>> {
        let boards = boards
            .iter()
            .map(|&board| board.to_owned())
            .collect::<Vec<_>>();
        resolve(scenario, &boards, |named| Ok(format!("{named:?}")))
    }

    #[test]
    fn one_device_is_named_or_the_only_one() {
        assert_eq!(asked(&ONE, &[]).unwrap(), ["Any(None)"]);
        assert_eq!(asked(&ONE, &["dut-1"]).unwrap(), ["Any(Some(\"dut-1\"))"]);
        assert_eq!(asked(&ONE, &["dut=dut-1"]).unwrap(), ["Role(\"dut-1\")"]);
        let refused = resolve::<()>(&ONE, &[], |_| Err("several boards".into()));
        assert!(refused.unwrap_err().to_string().contains("several boards"));
    }

    #[test]
    fn each_role_names_its_board() {
        assert_eq!(
            asked(&PAIR, &["sender=dut-1", "receiver=dut-0"]).unwrap(),
            ["Role(\"dut-0\")", "Role(\"dut-1\")"],
            "the scenario's order"
        );
        for (boards, expected) in [
            (&["receiver=dut-0"][..], "--board sender=<board>"),
            (&[], "--board receiver=<board>"),
            (
                &["receiver=dut-0", "sender=dut-1", "other=dut-2"],
                "no role for --board other=dut-2",
            ),
            (
                &["receiver=dut-0", "sender=any"],
                "is for a scenario of one board",
            ),
        ] {
            let error = asked(&PAIR, boards).unwrap_err();
            assert!(error.to_string().contains(expected), "{error}");
        }
    }

    #[test]
    fn a_run_takes_the_air_only_for_a_scenario_that_turns_a_radio_on() {
        let quiet = Scenario::new("aes", "hil-aes", &[]);
        assert_eq!(beside(&quiet, &[]).claims, []);
        assert_eq!(beside(&quiet.using_air(), &[]).claims, [Claim::shared(AIR)]);
        assert_eq!(
            beside(&quiet.using_air_exclusively(), &[]).claims,
            [Claim::exclusive(AIR)]
        );
    }

    #[test]
    fn a_pair_takes_what_its_cases_need_and_the_air() {
        let taken = beside(&PAIR.using_air_exclusively(), &[Need::Exclusive("router")]);
        assert_eq!(
            taken.claims,
            [Claim::exclusive("router"), Claim::exclusive(AIR)]
        );
        assert_eq!(taken.equipment, ["router"]);
        assert_eq!(taken.scenario, Some("pair"));
    }
}
