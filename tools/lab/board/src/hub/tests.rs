use std::path::Path;

use oer_tools_os_durable::{FileSystem, Memory};

use super::*;

/// `uhubctl` on a made-up stand: a USB 2 hub `3-8.3` behind `3-8`, a hub
/// `3-8.3.4` on its port 4, and their USB 3 companions on bus 4.
const STATUS: &str = "\
Current status for hub 4-1.3.4 [0bda:0411 Generic USB3.2 Hub, USB 3.20, 4 ports, ppps]
  Port 4: 02a0 power 5gbps Rx.Detect
Current status for hub 3-8.3.4 [0bda:5411 Generic USB2.1 Hub, USB 2.10, 4 ports, ppps]
  Port 1: 0100 power
  Port 2: 0000 off
  Port 3: 0100 power
  Port 4: 0103 power enable connect [303a:1001 Espressif USB JTAG/serial debug unit 02:00:00:00:01:D0]
Current status for hub 3-8.3 [0bda:5411 Generic USB2.1 Hub, USB 2.10, 4 ports, ppps]
  Port 2: 0103 power enable connect [303a:1001 Espressif USB JTAG/serial debug unit 02:00:00:00:02:64]
  Port 4: 0503 power highspeed enable connect [0bda:5411 Generic USB2.1 Hub, USB 2.10, 4 ports, ppps]
Current status for hub 3-9 [1a40:0101 Generic USB 2.0 Hub, USB 2.00, 4 ports, nops]
  Port 1: 0103 power enable connect [303a:1001 Espressif USB JTAG/serial debug unit 02:00:00:00:03:00]
";

/// What one path of a made-up sysfs holds.
#[derive(Clone)]
enum Entry {
    Directory,
    File(Vec<u8>),
    Link(PathBuf),
}

/// A made-up sysfs USB device directory at [`DEVICES`]: `hub`'s ports
/// 1..=4 (interface `<hub>:1.0`) and `device` linking a port to what it
/// carries. Each test changes it and reads it through [`Tree::fs`].
struct Tree(std::cell::RefCell<std::collections::BTreeMap<PathBuf, Entry>>);

/// Where the made-up sysfs lies.
const DEVICES: &str = "/sys/bus/usb/devices";

impl Tree {
    fn new() -> Self {
        let tree = Self(std::cell::RefCell::default());
        tree.directory(Path::new(DEVICES));
        tree
    }

    fn root(&self) -> &Path {
        Path::new(DEVICES)
    }

    /// The tree as a file system.
    fn fs(&self) -> Memory {
        let fs = Memory::new();
        for (path, entry) in self.0.borrow().iter() {
            match entry {
                Entry::Directory => {
                    let mut ancestors: Vec<&Path> = path.ancestors().collect();
                    ancestors.reverse();
                    for directory in ancestors {
                        if fs.kind(directory).unwrap().is_none() {
                            fs.create_dir(directory).unwrap();
                        }
                    }
                }
                Entry::File(bytes) => fs.put(path, bytes).unwrap(),
                Entry::Link(target) => fs.symlink(target, path).unwrap(),
            }
        }
        fs
    }

    fn set(&self, path: &Path, entry: Entry) -> &Self {
        self.0.borrow_mut().insert(path.to_owned(), entry);
        self
    }

    fn directory(&self, path: &Path) -> &Self {
        self.set(path, Entry::Directory)
    }

    fn file(&self, path: &Path, bytes: &[u8]) -> &Self {
        self.set(path, Entry::File(bytes.to_vec()))
    }

    fn link(&self, target: &Path, link: &Path) -> &Self {
        self.set(link, Entry::Link(target.to_owned()))
    }

    /// Take `path` and everything below it away.
    fn remove(&self, path: &Path) -> &Self {
        self.0
            .borrow_mut()
            .retain(|kept, _| !kept.starts_with(path));
        self
    }

    /// Replace the file, link or directory at `path` by a regular file: a
    /// read of a directory or a link there then fails for another reason
    /// than its absence.
    fn replace_by_a_file(&self, path: &Path) -> &Self {
        self.remove(path).file(path, b"")
    }

    fn device(&self, location: &str, class: &str) -> &Self {
        let device = self.root().join(location);
        self.directory(&device).file(
            &device.join("bDeviceClass"),
            format!("{class}\n").as_bytes(),
        )
    }

    fn hub(&self, location: &str) -> &Self {
        self.device(location, HUB_CLASS);
        for port in 1..=4 {
            self.directory(&self.port(location, port));
        }
        self
    }

    fn port(&self, hub: &str, port: u8) -> PathBuf {
        self.root()
            .join(hub)
            .join(format!("{hub}:1.0"))
            .join(format!("{hub}-port{port}"))
    }

    /// `hub`'s `port` carries `location`.
    fn plug(&self, hub: &str, port: u8, location: &str) -> &Self {
        self.link(
            Path::new(&format!("../../../{location}")),
            &self.port(hub, port).join("device"),
        )
    }

    /// `hub`'s `port` and `companion`'s are USB 2 and USB 3 peers.
    fn peer(&self, hub: &str, companion: &str, port: u8) -> &Self {
        self.link(
            Path::new(&format!(
                "../../../{companion}/{companion}:1.0/{companion}-port{port}"
            )),
            &self.port(hub, port).join("peer"),
        )
    }
}

/// The made-up stand's tree: the board `3-8.3.4.4` alone on its port.
fn stand_tree() -> Tree {
    let tree = Tree::new();
    tree.hub("3-8.3").hub("3-8.3.4").hub("4-1.3.4");
    tree.device("3-8.3.4.4", "ef")
        .plug("3-8.3.4", 4, "3-8.3.4.4");
    tree.plug("3-8.3", 4, "3-8.3.4");
    tree.peer("3-8.3.4", "4-1.3.4", 4);
    tree
}

/// The policy refusal of `result`, which must be one.
fn refused(result: Result<PowerPort, Refusal>) -> String {
    match result {
        Err(Refusal::Refused(why)) => why,
        other => panic!("not a policy refusal: {other:?}"),
    }
}

/// The unreadable path `result` refuses on, which must be one.
fn unreadable(result: Result<PowerPort, Refusal>) -> PathBuf {
    match result {
        Err(Refusal::Unreadable(oer_board_device::host::Unreadable::Path { path, .. })) => path,
        other => panic!("not an unreadable refusal: {other:?}"),
    }
}

fn stand(hub: &str) -> Stand {
    Stand::parse(&format!(
        "schema = 2\n[[hub]]\nid = \"bottom\"\nusb2 = \"3-8.3.4\"\n{hub}"
    ))
    .unwrap()
}

#[test]
fn the_board_alone_on_a_switching_port_is_found_there() {
    let tree = stand_tree();
    let report = oer_tools_lab_model::hubs::parse(STATUS).unwrap();
    let port = power_port(&tree.fs(), tree.root(), &report, None, "3-8.3.4.4").unwrap();
    assert_eq!(
        port,
        PowerPort {
            hub: "3-8.3.4".to_owned(),
            port: 4,
            hub_id: None
        }
    );
    // The stand file names the hub; nothing about the board's port.
    let port = power_port(
        &tree.fs(),
        tree.root(),
        &report,
        Some(&stand("")),
        "3-8.3.4.4",
    )
    .unwrap();
    assert_eq!(port.to_string(), "bottom (3-8.3.4) port 4");
}

#[test]
fn a_port_carrying_more_than_the_board_is_refused() {
    let report = oer_tools_lab_model::hubs::parse(STATUS).unwrap();
    // A hub: the port of hub `3-8.3` that carries `3-8.3.4`.
    let tree = stand_tree();
    let error = refused(power_port(
        &tree.fs(),
        tree.root(),
        &report,
        None,
        "3-8.3.4",
    ));
    assert!(error.contains("is a hub"), "{error}");
    // Something behind the board.
    let tree = stand_tree();
    tree.device("3-8.3.4.4.1", "00");
    let error = refused(power_port(
        &tree.fs(),
        tree.root(),
        &report,
        None,
        "3-8.3.4.4",
    ));
    assert!(error.contains("3-8.3.4.4.1 hangs behind"), "{error}");
    // A device on the USB 3 companion of the port.
    let tree = stand_tree();
    tree.device("4-1.3.4.4", "00")
        .plug("4-1.3.4", 4, "4-1.3.4.4");
    let error = refused(power_port(
        &tree.fs(),
        tree.root(),
        &report,
        None,
        "3-8.3.4.4",
    ));
    assert!(error.contains("companion"), "{error}");
    // The port links another device than the board.
    let tree = stand_tree();
    tree.remove(&tree.port("3-8.3.4", 4).join("device"));
    tree.device("3-8.3.4.9", "00")
        .plug("3-8.3.4", 4, "3-8.3.4.9");
    let error = refused(power_port(
        &tree.fs(),
        tree.root(),
        &report,
        None,
        "3-8.3.4.4",
    ));
    assert!(error.contains("not the board"), "{error}");
}

#[test]
fn a_hub_without_per_port_power_or_the_port_is_refused() {
    let tree = stand_tree();
    let report = oer_tools_lab_model::hubs::parse(STATUS).unwrap();
    let error = refused(power_port(&tree.fs(), tree.root(), &report, None, "3-9.1"));
    assert!(error.contains("does not switch power per port"), "{error}");
    let error = refused(power_port(&tree.fs(), tree.root(), &report, None, "3-7.1"));
    assert!(error.contains("reports no hub 3-7"), "{error}");
    let error = refused(power_port(
        &tree.fs(),
        tree.root(),
        &report,
        None,
        "3-8.3.4.5",
    ));
    assert!(error.contains("has no port 5"), "{error}");
}

#[test]
fn the_stand_file_s_hub_policy_is_kept() {
    let tree = stand_tree();
    let report = oer_tools_lab_model::hubs::parse(STATUS).unwrap();
    for (hub, reason) in [
        ("protected = [4]\n", "is protected"),
        ("switchable = [1, 2]\n", "not in its switchable list"),
        ("keeps-power = [4]\n", "keeps its power"),
    ] {
        let error = refused(power_port(
            &tree.fs(),
            tree.root(),
            &report,
            Some(&stand(hub)),
            "3-8.3.4.4",
        ));
        assert!(error.contains(reason), "{reason}: {error}");
    }
    power_port(
        &tree.fs(),
        tree.root(),
        &report,
        Some(&stand("switchable = [4]\n")),
        "3-8.3.4.4",
    )
    .unwrap();
}

/// The made-up stand's tree, its board `3-8.3.4.4` an Espressif USB
/// Serial/JTAG port with the MAC `02:00:00:00:01:D0`.
fn attached_tree() -> Tree {
    let tree = stand_tree();
    let board = tree.root().join("3-8.3.4.4");
    for (file, value) in [
        ("idVendor", oer_board_device::boards::VENDOR),
        ("idProduct", oer_board_device::boards::PRODUCT),
        ("serial", "02:00:00:00:01:D0"),
    ] {
        tree.file(&board.join(file), format!("{value}\n").as_bytes());
    }
    tree
}

/// The stand file with hub `bottom` (`3-8.3.4`, its policy `hub`) and the
/// board on its port 4, whose ladder is `reset`.
fn stand_with_board(hub: &str, reset: &str) -> Stand {
    Stand::parse(&format!(
        "schema = 2\n[[hub]]\nid = \"bottom\"\nusb2 = \"3-8.3.4\"\n{hub}\
         [[board]]\nid = \"b\"\nusb-serial = \"02:00:00:00:01:D0\"\nchip = \"esp32s31\"\n\
         reset = {reset}\n"
    ))
    .unwrap()
}

/// What powers the stand's board `b` in `tree`, the report read from
/// `report`.
fn board_power(
    tree: &Tree,
    stand: &Stand,
    report: impl FnOnce() -> crate::power::Result<String>,
) -> crate::power::BoardPower {
    let board = stand.resolve("b").unwrap();
    crate::power::hub_port_in(&tree.fs(), tree.root(), report, stand, board)
}

#[test]
fn a_board_without_power_in_its_ladder_has_no_power_step_and_reads_no_report() {
    let tree = attached_tree();
    let stand = stand_with_board("", "[\"jtag\"]");
    let read = std::cell::Cell::new(false);
    let power = board_power(&tree, &stand, || {
        read.set(true);
        Ok(STATUS.to_owned())
    });
    assert_eq!(power, crate::power::BoardPower::NotInLadder);
    assert!(!read.get());
}

#[test]
fn a_board_with_power_in_its_ladder_is_given_its_switchable_port() {
    let tree = attached_tree();
    let stand = stand_with_board("", "[\"jtag\", \"power\"]");
    assert_eq!(
        board_power(&tree, &stand, || Ok(STATUS.to_owned())),
        crate::power::BoardPower::Port(crate::power::HubPower::new(crate::power::HubPort {
            location: "3-8.3.4".to_owned(),
            port: 4,
        }))
    );
}

#[test]
fn why_the_port_of_a_board_with_power_in_its_ladder_is_unknown_is_named() {
    use crate::power::{BoardPower, PortUnknown};
    let unknown = |power| match power {
        BoardPower::Unknown(why) => Some(why),
        BoardPower::NotInLadder | BoardPower::Port(_) => None,
    };
    let ladder = "[\"power\"]";
    // Not attached: the tree holds no board with its MAC.
    let tree = stand_tree();
    assert_eq!(
        unknown(board_power(&tree, &stand_with_board("", ladder), || Ok(
            STATUS.to_owned()
        ))),
        Some(PortUnknown::NotAttached)
    );
    let tree = attached_tree();
    // The report could not be read.
    let why = unknown(board_power(&tree, &stand_with_board("", ladder), || {
        Err("uhubctl failed: No compatible devices detected".into())
    }))
    .unwrap();
    assert!(
        matches!(&why, PortUnknown::Report(text)
            if text == "uhubctl's report could not be read: uhubctl failed: No compatible devices detected"),
        "{why:?}"
    );
    // The report holds a line it cannot read.
    let why = unknown(board_power(&tree, &stand_with_board("", ladder), || {
        Ok(format!("{STATUS}  Port 300: 0100 power\n"))
    }))
    .unwrap();
    assert!(
        matches!(&why, PortUnknown::Report(text) if text.contains("line 13") && text.contains("Port 300")),
        "{why:?}"
    );
    // The stand file's hub policy refuses the port.
    let why = unknown(board_power(
        &tree,
        &stand_with_board("protected = [4]\n", ladder),
        || Ok(STATUS.to_owned()),
    ))
    .unwrap();
    assert!(
        matches!(&why, PortUnknown::Refused(text) if text.contains("is protected")),
        "{why:?}"
    );
}

#[test]
fn a_sysfs_that_cannot_be_read_below_the_port_refuses_its_switch() {
    let report = oer_tools_lab_model::hubs::parse(STATUS).unwrap();
    let decide = |tree: &Tree| power_port(&tree.fs(), tree.root(), &report, None, "3-8.3.4.4");
    // The hub's node.
    let tree = stand_tree();
    let hub = tree.root().join("3-8.3.4");
    tree.replace_by_a_file(&hub);
    assert_eq!(unreadable(decide(&tree)), hub);
    // The port's node.
    let tree = stand_tree();
    let node = tree.port("3-8.3.4", 4);
    tree.remove(&node).link(&node, &node);
    assert_eq!(unreadable(decide(&tree)), node);
    // The port's `device` link.
    let tree = stand_tree();
    let device = tree.port("3-8.3.4", 4).join("device");
    tree.replace_by_a_file(&device);
    assert_eq!(unreadable(decide(&tree)), device);
    // The board's class, which every device node has: unreadable or missing.
    let tree = stand_tree();
    let class = tree.root().join("3-8.3.4.4/bDeviceClass");
    tree.remove(&class);
    assert_eq!(unreadable(decide(&tree)), class);
    tree.directory(&class);
    assert_eq!(unreadable(decide(&tree)), class);
    // The USB 3 companion's link, and what the companion carries.
    let tree = stand_tree();
    let peer = tree.port("3-8.3.4", 4).join("peer");
    tree.replace_by_a_file(&peer);
    assert_eq!(unreadable(decide(&tree)), peer);
    let tree = stand_tree();
    let companion = tree.port("4-1.3.4", 4).join("device");
    tree.file(&companion, b"");
    assert!(
        unreadable(decide(&tree)).ends_with("4-1.3.4-port4/device"),
        "{companion:?}"
    );
    // The device directory, which every host with USB has.
    let tree = stand_tree();
    let absent = tree.root().join("absent");
    assert!(matches!(
        names(&tree.fs(), &absent),
        Err(oer_board_device::host::Unreadable::Path { path, .. }) if path == absent
    ));
}

#[test]
fn what_is_absent_where_its_absence_is_asked_stays_an_answer() {
    let report = oer_tools_lab_model::hubs::parse(STATUS).unwrap();
    // No hub node, and no node of the port: no port to switch.
    let tree = stand_tree();
    tree.remove(&tree.root().join("3-8.3.4"));
    let why = refused(power_port(
        &tree.fs(),
        tree.root(),
        &report,
        None,
        "3-8.3.4.4",
    ));
    assert!(why.contains("sysfs has no port 4 of hub 3-8.3.4"), "{why}");
    let tree = stand_tree();
    tree.remove(&tree.port("3-8.3.4", 4));
    let why = refused(power_port(
        &tree.fs(),
        tree.root(),
        &report,
        None,
        "3-8.3.4.4",
    ));
    assert!(why.contains("sysfs has no port 4"), "{why}");
    // No `device` link: the port carries nothing.
    let tree = stand_tree();
    tree.remove(&tree.port("3-8.3.4", 4).join("device"));
    let why = refused(power_port(
        &tree.fs(),
        tree.root(),
        &report,
        None,
        "3-8.3.4.4",
    ));
    assert!(why.contains("carries no device"), "{why}");
    // No companion: a USB 2 port alone, which may be switched.
    let tree = stand_tree();
    tree.remove(&tree.port("3-8.3.4", 4).join("peer"));
    power_port(&tree.fs(), tree.root(), &report, None, "3-8.3.4.4").unwrap();
}

#[test]
fn a_board_whose_sysfs_cannot_be_read_has_no_port_and_its_report_is_not_read() {
    use crate::power::{BoardPower, PortUnknown};
    let stand = stand_with_board("", "[\"power\"]");
    // The board's own node, then the port below its hub.
    for path in ["3-8.3.4.4/idVendor", "3-8.3.4.4/serial"] {
        let tree = attached_tree();
        let unread = tree.root().join(path);
        tree.remove(&unread).directory(&unread);
        let read = std::cell::Cell::new(false);
        let power = board_power(&tree, &stand, || {
            read.set(true);
            Ok(STATUS.to_owned())
        });
        assert!(
            matches!(&power, BoardPower::Unknown(PortUnknown::Unreadable(
                oer_board_device::host::Unreadable::Path { path, .. })) if *path == unread),
            "{path}: {power:?}"
        );
        assert!(!read.get(), "{path}: the report was read");
    }
    let tree = attached_tree();
    let device = tree.port("3-8.3.4", 4).join("device");
    tree.replace_by_a_file(&device);
    let power = board_power(&tree, &stand, || Ok(STATUS.to_owned()));
    let BoardPower::Unknown(why) = power else {
        panic!("a port to switch: {power:?}");
    };
    assert!(matches!(why, PortUnknown::Unreadable(_)), "{why:?}");
    // Its cause names the path; its next step is the read's, not the hub
    // policy's.
    assert!(why.to_string().contains("could not be read"), "{why}");
    assert!(why.fix().contains("readable"), "{}", why.fix());
}

/// `Memory` listing every directory in the reverse of its name order, as a
/// host's file system may: everything else is the tree's own.
struct Reversed(Memory);

impl FileSystem for Reversed {
    fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
        self.0.read(path)
    }

    fn open(&self, path: &Path) -> std::io::Result<Box<dyn oer_tools_os_durable::File>> {
        self.0.open(path)
    }

    fn metadata(&self, path: &Path) -> std::io::Result<oer_tools_os_durable::Metadata> {
        self.0.metadata(path)
    }

    fn symlink_metadata(&self, path: &Path) -> std::io::Result<oer_tools_os_durable::Metadata> {
        self.0.symlink_metadata(path)
    }

    fn canonicalize(&self, path: &Path) -> std::io::Result<PathBuf> {
        self.0.canonicalize(path)
    }

    fn read_dir(&self, path: &Path) -> std::io::Result<Vec<std::ffi::OsString>> {
        let mut names = self.0.read_dir(path)?;
        names.reverse();
        Ok(names)
    }

    fn read_link(&self, path: &Path) -> std::io::Result<PathBuf> {
        self.0.read_link(path)
    }

    fn create_dir(&self, path: &Path) -> std::io::Result<()> {
        self.0.create_dir(path)
    }

    fn remove_dir(&self, path: &Path) -> std::io::Result<()> {
        self.0.remove_dir(path)
    }

    fn remove_dir_all(&self, path: &Path) -> std::io::Result<()> {
        self.0.remove_dir_all(path)
    }

    fn create_symlink(&self, target: &Path, link: &Path) -> std::io::Result<()> {
        self.0.create_symlink(target, link)
    }

    fn set_mode(&self, path: &Path, mode: u32) -> std::io::Result<()> {
        self.0.set_mode(path, mode)
    }

    fn set_owner(&self, path: &Path, uid: u32, gid: u32) -> std::io::Result<()> {
        self.0.set_owner(path, uid, gid)
    }

    fn create_new(
        &self,
        path: &Path,
        mode: u32,
    ) -> std::io::Result<Box<dyn oer_tools_os_durable::File>> {
        self.0.create_new(path, mode)
    }

    fn create(
        &self,
        path: &Path,
        mode: u32,
    ) -> std::io::Result<Box<dyn oer_tools_os_durable::File>> {
        self.0.create(path, mode)
    }

    fn open_append(
        &self,
        path: &Path,
        creation: oer_tools_os_durable::Creation,
    ) -> std::io::Result<Box<dyn oer_tools_os_durable::File>> {
        self.0.open_append(path, creation)
    }

    fn copy(&self, from: &Path, to: &Path) -> std::io::Result<u64> {
        self.0.copy(from, to)
    }

    fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        self.0.rename(from, to)
    }

    fn remove_file(&self, path: &Path) -> std::io::Result<()> {
        self.0.remove_file(path)
    }

    fn sync_directory(&self, path: &Path) -> std::io::Result<()> {
        self.0.sync_directory(path)
    }
}

#[test]
fn the_answer_does_not_depend_on_the_order_the_file_system_lists_names_in() {
    let report = oer_tools_lab_model::hubs::parse(STATUS).unwrap();
    // The hub's second interface also has a port 4, which carries another
    // device: the first interface by name answers.
    let tree = stand_tree();
    let second = tree.root().join("3-8.3.4/3-8.3.4:2.0/3-8.3.4-port4");
    tree.directory(&second)
        .device("3-8.3.4.9", "00")
        .link(Path::new("../../../3-8.3.4.9"), &second.join("device"));
    for fs in [&tree.fs() as &dyn FileSystem, &Reversed(tree.fs())] {
        power_port(fs, tree.root(), &report, None, "3-8.3.4.4").unwrap();
    }
    // Two devices behind the board: the first by name is named.
    let tree = stand_tree();
    tree.device("3-8.3.4.4.1", "00").device("3-8.3.4.4.2", "00");
    for fs in [&tree.fs() as &dyn FileSystem, &Reversed(tree.fs())] {
        let error = refused(power_port(fs, tree.root(), &report, None, "3-8.3.4.4"));
        assert!(error.contains("3-8.3.4.4.1 hangs behind"), "{error}");
    }
}
