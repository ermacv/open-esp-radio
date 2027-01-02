//! The one OpenOCD: located in the ESP-IDF tools of the shared
//! cache, it resets a chip through its builtin USB-JTAG and reads a halted
//! hart's registers and words.
//!
//! A USB Serial/JTAG reset restarts only the HP system, and some chips then
//! misbehave (see `docs/hardware-errata.md`).
//! OpenOCD reaches the same USB device's JTAG interface and resets the CPU
//! through the debug module, which none of those faults affect. A board is named by its MAC (`adapter serial`).

use oer_portable_values_address_space::{Address, Image};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

/// Longest a reset may take.
pub const RESET_TIMEOUT: Duration = Duration::from_secs(60);

/// The OpenOCD build that reaches a chip's builtin USB-JTAG, started under
/// `parent`.
#[derive(Clone, Debug)]
pub struct Openocd {
    parent: oer_host_os_process::Parent,
    pub program: PathBuf,
    pub scripts: PathBuf,
}

impl Openocd {
    /// The newest OpenOCD of the ESP-IDF tools in the shared cache, which any
    /// ESP-IDF catalog build installs.
    pub fn locate(parent: oer_host_os_process::Parent) -> crate::Result<Self> {
        Self::locate_in(
            &oer_host_os_files::Host,
            parent,
            &oer_build_pins_artifacts::esp_idf::cache()?.join("idf-tools"),
        )
    }

    /// [`Openocd::locate`] in the ESP-IDF tools `idf_tools` of `fs`.
    fn locate_in(
        fs: &dyn oer_host_os_files::FileSystem,
        parent: oer_host_os_process::Parent,
        idf_tools: &Path,
    ) -> crate::Result<Self> {
        let tools = idf_tools.join("tools/openocd-esp32");
        let entries = crate::host::entries_if_present(fs, &tools)?.ok_or_else(|| {
            format!(
                "no OpenOCD in {}; build any ESP-IDF catalog image once (`cargo fw idf \
                 build IMAGE`) to install the tools",
                tools.display()
            )
        })?;
        let mut versions = Vec::new();
        for entry in entries {
            let root = tools.join(entry).join("openocd-esp32");
            // A version without the program is not a build; one that cannot
            // be read refuses.
            let program = root.join("bin/openocd");
            if crate::host::present(&program, fs.metadata(&program))?
                .is_some_and(|program| program.kind == oer_host_os_files::Kind::File)
            {
                versions.push(root);
            }
        }
        versions.sort();
        let root = versions
            .pop()
            .ok_or("the ESP-IDF tools hold no OpenOCD build")?;
        Ok(Self {
            parent,
            program: root.join("bin/openocd"),
            scripts: root.join("share/openocd/scripts"),
        })
    }

    fn board(&self, chip: &str, mac: &str) -> Vec<String> {
        vec![
            String::from("-s"),
            self.scripts.display().to_string(),
            String::from("-f"),
            format!("board/{chip}-builtin.cfg"),
            String::from("-c"),
            format!("adapter serial {mac}"),
        ]
    }

    /// The arguments of a `reset run` of the board of `chip` with `mac`.
    pub fn reset_arguments(&self, chip: &str, mac: &str) -> Vec<String> {
        let mut arguments = self.board(chip, mac);
        for command in ["init", "reset run", "shutdown"] {
            arguments.extend([String::from("-c"), String::from(command)]);
        }
        arguments
    }

    /// Reset the chip through its builtin USB-JTAG and let it run. On a
    /// staged chip this is a software system reset (`rst:0x3`) that also clears
    /// low-power and PMU state which an RTS reset through the USB
    /// Serial/JTAG port, and a reflash, leave in place (a powered-down MPLL
    /// kept the second-stage bootloader in a watchdog loop until it).
    pub fn reset(&self, chip: &str, mac: &str) -> crate::Result<()> {
        self.run(&self.reset_arguments(chip, mac), RESET_TIMEOUT)
            .map(drop)
    }

    /// The arguments that halt the chip, print `registers` and let it run
    /// on, with no reset and no debugger server listening.
    pub fn register_arguments(&self, chip: &str, mac: &str, registers: &[&str]) -> Vec<String> {
        let mut commands = String::from("init; halt");
        for register in registers {
            commands.push_str(&format!("; echo \"{register} [reg {register}]\""));
        }
        commands.push_str("; resume; shutdown");
        let mut arguments = vec![
            String::from("-s"),
            self.scripts.display().to_string(),
            String::from("-c"),
            String::from("gdb_port disabled; telnet_port disabled; tcl_port disabled"),
        ];
        arguments.extend(self.board(chip, mac).into_iter().skip(2));
        arguments.extend([String::from("-c"), commands]);
        arguments
    }

    /// Halt the chip, read `registers` of its current hart and let it run
    /// on: what a target that stopped answering was doing, without the reset
    /// that would erase it.
    pub fn registers(
        &self,
        chip: &str,
        mac: &str,
        registers: &[&str],
        timeout: Duration,
    ) -> crate::Result<Vec<(String, u32)>> {
        let mut command = oer_host_os_process::Program::new(&self.program);
        command.args(self.register_arguments(chip, mac, registers));
        let output = oer_host_os_process::output(self.parent, &mut command, timeout)?;
        let log = String::from_utf8_lossy(&output.stderr).into_owned()
            + &String::from_utf8_lossy(&output.stdout);
        let values = parse_registers(&log, registers);
        if values.is_empty() {
            return Err(format!(
                "OpenOCD read no register ({}):\n{}",
                output.status,
                tail(&log, 12)
            )
            .into());
        }
        Ok(values)
    }

    /// The arguments that halt the chip, print the 32-bit word at `address`
    /// and let it run on, with no reset and no debugger server listening.
    pub fn word_arguments(&self, chip: &str, mac: &str, address: Address<Image>) -> Vec<String> {
        let mut arguments = vec![
            String::from("-s"),
            self.scripts.display().to_string(),
            String::from("-c"),
            String::from("gdb_port disabled; telnet_port disabled; tcl_port disabled"),
        ];
        arguments.extend(self.board(chip, mac).into_iter().skip(2));
        arguments.extend([
            String::from("-c"),
            format!("init; halt; echo \"{WORD} [mdw {address:#010x}]\"; resume; shutdown"),
        ]);
        arguments
    }

    /// Halt the chip, read the 32-bit word at `address` and let it run on.
    pub fn read_word(
        &self,
        chip: &str,
        mac: &str,
        address: Address<Image>,
        timeout: Duration,
    ) -> crate::Result<u32> {
        let mut command = oer_host_os_process::Program::new(&self.program);
        command.args(self.word_arguments(chip, mac, address));
        let output = oer_host_os_process::output(self.parent, &mut command, timeout)?;
        let log = String::from_utf8_lossy(&output.stderr).into_owned()
            + &String::from_utf8_lossy(&output.stdout);
        parse_word(&log, address).ok_or_else(|| {
            format!(
                "OpenOCD read no word at {address:#010x} ({}):\n{}",
                output.status,
                tail(&log, 12)
            )
            .into()
        })
    }

    /// The arguments that halt the chip, read each hart's [`EXAMINED`]
    /// registers and each word of `words`, and let every hart run on, with
    /// no reset and no debugger server listening. A hart that cannot be
    /// halted or read is named with OpenOCD's error, not skipped.
    pub fn examine_arguments(
        &self,
        chip: &str,
        mac: &str,
        words: &[Address<Image>],
    ) -> Vec<String> {
        let registers = EXAMINED.join(" ");
        let mut commands = format!(
            "init; foreach t [target names] {{ targets $t; \
             if {{[catch {{halt}} e]}} {{ echo \"{HART} $t {UNEXAMINED} [string map {{\\n {{ }}}} $e]\"; continue }}; \
             set line \"{HART} $t\"; \
             foreach r {{{registers}}} {{ if {{[catch {{reg $r}} v]}} {{ append line \" $r=?\" }} else {{ append line \" $r=[lindex $v end]\" }} }}; \
             echo $line }}"
        );
        for address in words {
            commands.push_str(&format!(
                "; if {{[catch {{mdw {address:#010x}}} v]}} {{ echo \"{WORD} {address:#010x}: ?\" }} else {{ echo \"{WORD} $v\" }}"
            ));
        }
        commands.push_str("; foreach t [target names] { targets $t; catch resume }; shutdown");
        let mut arguments = vec![
            String::from("-s"),
            self.scripts.display().to_string(),
            String::from("-c"),
            String::from("gdb_port disabled; telnet_port disabled; tcl_port disabled"),
        ];
        arguments.extend(self.board(chip, mac).into_iter().skip(2));
        arguments.extend([String::from("-c"), commands]);
        arguments
    }

    /// Halt the chip without a reset, read every hart's [`EXAMINED`]
    /// registers and the words at `words`, and let it run on: what a board
    /// that stopped answering was doing. An OpenOCD that did not run is an
    /// error; a hart or a word it could not read is in the answer.
    pub fn examine(
        &self,
        chip: &str,
        mac: &str,
        words: &[Address<Image>],
        timeout: Duration,
    ) -> crate::Result<Examination> {
        let mut command = oer_host_os_process::Program::new(&self.program);
        command.args(self.examine_arguments(chip, mac, words));
        let output = oer_host_os_process::output(self.parent, &mut command, timeout)?;
        let log = String::from_utf8_lossy(&output.stderr).into_owned()
            + &String::from_utf8_lossy(&output.stdout);
        let examination = parse_examination(&log, words);
        if examination.harts.is_empty() {
            return Err(format!(
                "OpenOCD named no hart ({}):\n{}",
                output.status,
                tail(&log, 12)
            )
            .into());
        }
        Ok(examination)
    }

    /// Run OpenOCD with `arguments`, terminating it after `timeout`: a debug
    /// session on a wedged target can block forever, even against `SIGTERM`.
    /// Its log is shown only when it fails.
    fn run(&self, arguments: &[String], timeout: Duration) -> crate::Result<std::process::Output> {
        let mut command = oer_host_os_process::Program::new(&self.program);
        command.args(arguments);
        let output =
            oer_host_os_process::output(self.parent, &mut command, timeout).map_err(|error| {
                if error.is::<oer_host_os_process::owned::DeadlineExceeded>() {
                    format!(
                        "OpenOCD did not finish within {}s and was stopped",
                        timeout.as_secs()
                    )
                    .into()
                } else {
                    error
                }
            })?;
        if !output.status.success() {
            return Err(format!(
                "OpenOCD failed with {}:\n{}",
                output.status,
                tail(&String::from_utf8_lossy(&output.stderr), 20)
            )
            .into());
        }
        Ok(output)
    }
}

fn tail(log: &str, lines: usize) -> String {
    let mut tail = log.lines().rev().take(lines).collect::<Vec<_>>();
    tail.reverse();
    tail.join("\n")
}

/// The registers [`Openocd::examine`] reads of each hart.
pub const EXAMINED: [&str; 4] = ["pc", "mcause", "mepc", "mtval"];

/// The label of a hart's line [`Openocd::examine_arguments`] echoes.
const HART: &str = "hart";
/// The word of a hart's line that OpenOCD could not halt or read.
const UNEXAMINED: &str = "unexamined";

/// What [`Openocd::examine`] read: each hart, then each word asked.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Examination {
    pub harts: Vec<HartView>,
    /// Each word asked, with its value when it was read.
    pub words: Vec<(Address<Image>, Option<u32>)>,
}

/// One hart as the debugger saw it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HartView {
    /// OpenOCD's name of the hart's target.
    pub target: String,
    pub state: HartState,
}

/// Whether a hart could be examined, and what it held.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HartState {
    /// Halted and read: each of [`EXAMINED`], with its value when it was
    /// read.
    Examined(Vec<(String, Option<u32>)>),
    /// Not halted or not read: OpenOCD's error, a finding of its own.
    Unexamined(String),
}

/// The harts and words of an [`Openocd::examine`] log.
fn parse_examination(log: &str, words: &[Address<Image>]) -> Examination {
    let harts = log
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix(&format!("{HART} ")))
        .filter_map(|line| {
            let (target, rest) = line.split_once(' ')?;
            let state = match rest.strip_prefix(&format!("{UNEXAMINED} ")) {
                Some(reason) => HartState::Unexamined(reason.trim().to_owned()),
                None => HartState::Examined(
                    EXAMINED
                        .iter()
                        .map(|register| {
                            let value = rest.split_whitespace().find_map(|pair| {
                                let value = pair.strip_prefix(&format!("{register}="))?;
                                u32::from_str_radix(value.strip_prefix("0x")?, 16).ok()
                            });
                            ((*register).to_owned(), value)
                        })
                        .collect(),
                ),
            };
            Some(HartView {
                target: target.to_owned(),
                state,
            })
        })
        .collect();
    let words = words
        .iter()
        .map(|address| (*address, parse_word(log, *address)))
        .collect();
    Examination { harts, words }
}

/// The label of the line [`Openocd::word_arguments`] echoes.
const WORD: &str = "word";

/// The word of the `word 0x20701030: 00000003` line OpenOCD echoed for
/// `address`, among the lines of every word asked.
fn parse_word(log: &str, address: Address<Image>) -> Option<u32> {
    log.lines()
        .filter_map(|line| line.trim_start().strip_prefix(&format!("{WORD} ")))
        .find_map(|line| {
            let (at, value) = line.split_once(':')?;
            let at = u32::from_str_radix(at.trim().strip_prefix("0x")?, 16).ok()?;
            if Address::new(at) != address {
                return None;
            }
            u32::from_str_radix(value.split_whitespace().next()?, 16).ok()
        })
}

/// The `NAME name (/32): 0x…` lines OpenOCD echoed for `registers`.
fn parse_registers(log: &str, registers: &[&str]) -> Vec<(String, u32)> {
    registers
        .iter()
        .filter_map(|register| {
            let line = log
                .lines()
                .find(|line| line.trim_start().starts_with(&format!("{register} ")))?;
            let value = line.rsplit(':').next()?.trim();
            let value = u32::from_str_radix(value.strip_prefix("0x")?, 16).ok()?;
            Some((String::from(*register), value))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn openocd() -> Openocd {
        Openocd {
            parent: oer_host_os_process::Parent::test_owner(),
            program: "openocd".into(),
            scripts: "/scripts".into(),
        }
    }

    #[test]
    fn a_reset_names_the_board_by_its_mac_and_runs_it() {
        assert_eq!(
            openocd().reset_arguments("chip-a", "02:00:00:00:F6:D0"),
            [
                "-s",
                "/scripts",
                "-f",
                "board/chip-a-builtin.cfg",
                "-c",
                "adapter serial 02:00:00:00:F6:D0",
                "-c",
                "init",
                "-c",
                "reset run",
                "-c",
                "shutdown",
            ]
        );
    }

    #[test]
    fn registers_are_read_without_a_reset_and_a_missing_one_is_left_out() {
        let log = "Info : [chip-b] Target halted, PC=0x42010736\n\
                   pc pc (/32): 0x42010736\n\
                   mcause mcause (/32): 0x30000007\n\
                   Info : shutdown command invoked\n";
        assert_eq!(
            parse_registers(log, &["pc", "mcause", "mtval"]),
            [
                (String::from("pc"), 0x4201_0736),
                (String::from("mcause"), 0x3000_0007)
            ]
        );
        let arguments = openocd().register_arguments("chip-b", "02:00:00:00:25:64", &["pc"]);
        assert_eq!(
            &arguments[..4],
            [
                "-s",
                "/scripts",
                "-c",
                "gdb_port disabled; telnet_port disabled; tcl_port disabled"
            ]
        );
        assert!(arguments.contains(&String::from("adapter serial 02:00:00:00:25:64")));
        let commands = arguments.last().unwrap();
        // It reads without resetting and leaves the chip running.
        assert!(commands.contains("halt") && commands.ends_with("resume; shutdown"));
        assert!(!commands.contains("reset"));
    }

    #[test]
    fn an_examination_names_each_hart_read_or_not_and_each_word() {
        let log = "Info : [esp32s31.cpu0] Target halted, PC=0x2f81f5a2\n\
                   hart esp32s31.cpu0 pc=0x2f81f5a2 mcause=0x00000007 mepc=0x2f81f590 mtval=?\n\
                   hart esp32s31.cpu1 unexamined Target not examined yet\n\
                   word 0x20701030: 00000003 \n\
                   word 0x50000000: ?\n";
        let examination =
            parse_examination(log, &[Address::new(0x2070_1030), Address::new(0x5000_0000)]);
        assert_eq!(
            examination.harts,
            [
                HartView {
                    target: String::from("esp32s31.cpu0"),
                    state: HartState::Examined(vec![
                        (String::from("pc"), Some(0x2f81_f5a2)),
                        (String::from("mcause"), Some(7)),
                        (String::from("mepc"), Some(0x2f81_f590)),
                        (String::from("mtval"), None),
                    ]),
                },
                HartView {
                    target: String::from("esp32s31.cpu1"),
                    state: HartState::Unexamined(String::from("Target not examined yet")),
                },
            ]
        );
        assert_eq!(
            examination.words,
            [
                (Address::new(0x2070_1030), Some(3)),
                (Address::new(0x5000_0000), None)
            ]
        );
        // Each word is found at its own line, not only the first word's.
        let two = "word 0x20701030: 00000003 \nword 0x2e007fe4: b0070009 \n";
        assert_eq!(
            parse_examination(two, &[Address::new(0x2070_1030), Address::new(0x2e00_7fe4)]).words,
            [
                (Address::new(0x2070_1030), Some(3)),
                (Address::new(0x2e00_7fe4), Some(0xb007_0009))
            ]
        );
        let arguments = openocd().examine_arguments(
            "chip-b",
            "02:00:00:00:25:64",
            &[Address::new(0x2070_1030)],
        );
        assert!(arguments.contains(&String::from("adapter serial 02:00:00:00:25:64")));
        let commands = arguments.last().unwrap();
        // Every hart, every register, the word; no reset; every hart runs on.
        assert!(commands.contains("foreach t [target names]"));
        assert!(EXAMINED.iter().all(|register| commands.contains(register)));
        assert!(commands.contains("mdw 0x20701030"));
        assert!(!commands.contains("reset"));
        assert!(commands.ends_with("catch resume }; shutdown"));
    }

    #[test]
    fn a_word_is_read_without_a_reset_at_its_own_address() {
        let log = "Info : [esp32s31.cpu0] Target halted, PC=0x2f81f5a2\n\
                   word 0x20701030: 00000003 \n\
                   Info : shutdown command invoked\n";
        assert_eq!(parse_word(log, Address::new(0x2070_1030)), Some(3));
        assert_eq!(parse_word(log, Address::new(0x2070_1034)), None);
        assert_eq!(
            parse_word(
                "Error: Target not examined yet\n",
                Address::new(0x2070_1030)
            ),
            None
        );
        let arguments =
            openocd().word_arguments("chip-b", "02:00:00:00:25:64", Address::new(0x600b_0410));
        assert!(arguments.contains(&String::from("adapter serial 02:00:00:00:25:64")));
        let commands = arguments.last().unwrap();
        assert!(commands.contains("mdw 0x600b0410"), "{commands}");
        assert!(commands.ends_with("resume; shutdown") && !commands.contains("reset"));
    }

    /// Where the made-up ESP-IDF tools lie.
    const IDF_TOOLS: &str = "/cache/esp-idf/idf-tools";

    #[test]
    fn the_newest_openocd_of_the_idf_tools_is_located() {
        let fs = oer_host_os_files::Memory::new();
        let tools = Path::new(IDF_TOOLS);
        let locate = || Openocd::locate_in(&fs, oer_host_os_process::Parent::test_owner(), tools);
        assert!(locate().is_err());
        for version in [
            "v0.12.0-esp32-20250707",
            "v0.12.0-esp32-20240318",
            "v0.11.0-esp32-20991231",
        ] {
            let root = tools
                .join("tools/openocd-esp32")
                .join(version)
                .join("openocd-esp32");
            fs.put(&root.join("bin/openocd"), b"").unwrap();
        }
        // A version without the program is not a build.
        fs.put(
            &tools.join("tools/openocd-esp32/v0.13.0-esp32-20260101/openocd-esp32/README"),
            b"",
        )
        .unwrap();
        let located = locate().unwrap();
        assert!(
            located
                .program
                .to_string_lossy()
                .contains("v0.12.0-esp32-20250707")
        );
        assert!(located.scripts.ends_with("share/openocd/scripts"));
    }

    #[test]
    fn idf_tools_that_cannot_be_read_are_no_missing_openocd() {
        let tools = Path::new(IDF_TOOLS);
        let locate = |fs: &oer_host_os_files::Memory| {
            Openocd::locate_in(fs, oer_host_os_process::Parent::test_owner(), tools)
                .unwrap_err()
                .to_string()
        };
        // Absent: the tools are not installed.
        let fs = oer_host_os_files::Memory::new();
        assert!(locate(&fs).contains("no OpenOCD in"));
        // Not a directory, or a build whose program cannot be read: the
        // refusal names the path, not the install.
        let versions = tools.join("tools/openocd-esp32");
        fs.put(&versions, b"").unwrap();
        let refusal = locate(&fs);
        assert!(refusal.contains("could not be read"), "{refusal}");
        let fs = oer_host_os_files::Memory::new();
        let bin = versions.join("v0.12.0-esp32-20250707/openocd-esp32/bin");
        fs.symlink(&bin.join("openocd"), &bin.join("openocd"))
            .unwrap();
        let refusal = locate(&fs);
        assert!(
            refusal.contains("bin/openocd could not be read"),
            "{refusal}"
        );
    }
}
