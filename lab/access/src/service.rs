//! The service's way: a lease of the board from the laboratory's service, which runs every operation on it.

use std::path::Path;

use oer_board_device::Receipt;
use oer_board_identity::DeviceId;
use oer_build_image_bundle::ImageBundle;
use oer_lab_client::{
    client::Client,
    protocol::{LEASE_ENV, LeaseRequest, Operation},
    shown::Shown,
};
use oer_lab_model::{BoardRole, Stand};
use oer_lab_records::{
    claims::Claim,
    journal::ImageIdentity,
    maintenance::{Maintenance, STAND_SERVICE},
    readiness::Readiness,
    status::{Status, format_duration},
};

use crate::{
    ANY, Beside, Board, Program, Result, Which,
    select::{Listed, Now, Uses, select},
};

/// The stand file, which a laboratory has.
fn stand() -> Result<Stand> {
    Stand::load(&oer_host_os_files::Host, &oer_lab_model::path()?)
}

/// The attached boards as the service finds them, by the names and the chips of the stand file.
pub(crate) fn boards(program: &Program) -> Result<Vec<Listed>> {
    let stand = stand()?;
    let mut client = Client::open(program.parent, &program.command)?;
    // Inside a lease its boards are this command's own.
    let report = match std::env::var_os(LEASE_ENV) {
        Some(_) => None,
        None => Some(client.report()?),
    };
    // A list needs no owner: without one, all that somebody keeps is out of service.
    let owner = oer_lab_client::owner::from_environment()
        .map(|owner| owner.to_string())
        .unwrap_or_default();
    let mut boards = Vec::new();
    for board in client.inventory()? {
        if let Some(warning) = &board.warning {
            eprintln!("warning: {warning}");
        }
        let now = report
            .as_ref()
            .map_or(Now::Free, |report| now(report, &board.mac, &owner));
        boards.push(Listed {
            chip: stand
                .board_by_mac(&board.mac)
                .map(|entry| entry.chip.clone()),
            id: board.id,
            mac: DeviceId::parse(&board.mac)?,
            port: board.tty,
            now,
        });
    }
    Ok(boards)
}

/// What the board `mac` does now as `report` has it, for a request of `owner`.
fn now(report: &Status, mac: &str, owner: &str) -> Now {
    let kept = |entry: &&Maintenance| {
        entry.owner != owner && (entry.mac == mac || entry.mac == STAND_SERVICE)
    };
    if let Some(kept) = report.maintenance.iter().find(kept) {
        return Now::OutOfService(format!("{} keeps it: {}", kept.owner, kept.reason));
    }
    let resource = format!("board:{mac}");
    let found = report.resources.iter().find(|(name, _)| *name == resource);
    let Some((_, readiness)) = found else {
        return Now::Free;
    };
    match readiness {
        Readiness::Ready { .. } => Now::Free,
        Readiness::InUse { lease, .. } => {
            let holder = report.holders.iter().find(|holder| holder.id == *lease);
            Now::Used(holder.map_or_else(
                || "somebody who lets it go now".to_owned(),
                |holder| {
                    format!(
                        "{} for `{}`, {} of about {}",
                        holder.owner,
                        holder.work,
                        format_duration(holder.elapsed),
                        format_duration(holder.estimate)
                    )
                },
            ))
        }
        Readiness::Recovering { .. } => {
            Now::Used("the laboratory, which resets it after its last use".to_owned())
        }
        Readiness::Unavailable { reason, .. } => Now::OutOfService(reason.clone()),
    }
}

/// The board that `named` names in the stand file, on USB or not: the service may bring it back. Any other name,
/// and none, is looked for among the attached ones.
pub(crate) fn board(program: &Program, named: Option<&str>, uses: Uses) -> Result<Listed> {
    // Whom it is lent to is asked before a build of minutes too.
    oer_lab_client::owner::from_environment()?;
    let stand = stand()?;
    let Some(entry) = named.and_then(|name| stand.board(name)) else {
        return Ok(select(&boards(program)?, named, uses, &program.command)?);
    };
    if !uses.takes(Some(&entry.chip)) {
        return Err(uses.refuses(&entry.id, &entry.chip).into());
    }
    listed(entry)
}

/// The one attached or named board that may be a scenario's device under test: `named`, or the only board of `chips`
/// that the stand file gives that role.
pub(crate) fn device(
    program: &Program,
    named: Option<&str>,
    chips: &'static [&'static str],
) -> Result<Listed> {
    match named {
        Some(_) => board(program, named, Uses::Changes(chips)),
        None => Ok(listed(under_test(&stand()?, chips)?)?),
    }
}

/// The attached boards that the stand file lets be a scenario's device under test.
pub(crate) fn under_test_now(program: &Program) -> Result<Vec<Listed>> {
    oer_lab_client::owner::from_environment()?;
    let stand = stand()?;
    let mut boards = boards(program)?;
    boards.retain(|board| {
        let entry = stand.board_by_mac(board.mac.as_str());
        entry.is_some_and(|entry| entry.has_role(BoardRole::Dut))
    });
    Ok(boards)
}

fn under_test<'s>(
    stand: &'s Stand,
    chips: &[&str],
) -> std::result::Result<&'s oer_lab_model::Board, String> {
    let mut fit = stand
        .boards
        .iter()
        .filter(|board| chips.contains(&board.chip.as_str()) && board.has_role(BoardRole::Dut));
    let chips = chips.join(" or ");
    match (fit.next(), fit.next()) {
        (Some(board), None) => Ok(board),
        (None, _) => Err(format!(
            "the stand file has no {chips} board with the dut role"
        )),
        (Some(_), Some(_)) => Err(format!(
            "the stand file has several {chips} boards with the dut role; name one with --board"
        )),
    }
}

fn listed(entry: &oer_lab_model::Board) -> Result<Listed> {
    Ok(Listed {
        id: Some(entry.id.clone()),
        mac: entry.device_id()?,
        chip: Some(entry.chip.clone()),
        port: None,
        now: Now::Free,
    })
}

/// Whether the laboratory has all that a session takes, and an owner to lend it to: before anything is built.
pub(crate) fn has(beside: &Beside) -> Result<()> {
    let resources = oer_lab_records::readiness::resources(&stand()?);
    missing(&resources, beside)?;
    oer_lab_client::owner::from_environment()?;
    Ok(())
}

fn missing(resources: &[String], beside: &Beside) -> std::result::Result<(), String> {
    match beside
        .equipment
        .iter()
        .find(|name| !resources.iter().any(|resource| resource == *name))
    {
        Some(name) => Err(format!(
            "the stand file names no `{name}`, which the run's cases need"
        )),
        None => Ok(()),
    }
}

/// One lease of `boards` and of what `beside` names, and which boards it has: a command waits for its turn, and is told
/// for whom.
pub(crate) fn lease(
    program: &Program,
    boards: &[&Board],
    beside: &Beside,
) -> Result<(Client, Vec<Listed>)> {
    let mut client = Client::open(program.parent, &program.command)?;
    let (claims, one_of) = claims(boards, beside)?;
    oer_lab_client::client::prepare(program.parent, &claims)?;
    let mut shown = Shown::new(program.name);
    let granted = client.acquire(
        LeaseRequest {
            owner: oer_lab_client::owner::from_environment()?.to_string(),
            work: program.command.clone(),
            scenarios: beside.scenario.map(str::to_owned).into_iter().collect(),
            run: None,
            claims,
            one_of,
            maintenance: None,
            divisible: false,
        },
        &mut |waited| shown.hears(waited),
    )?;
    drop(shown);
    let held = boards
        .iter()
        .map(|board| given(board, &granted.claims))
        .collect::<std::result::Result<_, _>>()?;
    Ok((client, held))
}

/// Which board `claims`, those of the lease, have for `board`.
fn given(board: &Board, claims: &[Claim]) -> std::result::Result<Listed, String> {
    board
        .boards()
        .iter()
        .find(|listed| claims.contains(&Claim::board(listed.mac.as_str())))
        .cloned()
        .ok_or_else(|| format!("the service granted a lease without {}", board.name()))
}

/// What a lease claims, the boards first, and the boards of which it takes one: an image's radio works only on its
/// command, so the air is claimed by who says that it uses it.
///
/// # Errors
/// More than one board is left to choose: a request has one choice.
fn claims(
    boards: &[&Board],
    beside: &Beside,
) -> std::result::Result<(Vec<Claim>, Vec<Claim>), String> {
    let (mut claims, mut one_of) = (Vec::new(), Vec::new());
    for board in boards {
        let each = board
            .boards()
            .iter()
            .map(|listed| Claim::board(listed.mac.as_str()));
        match board.which {
            Which::One(_) => claims.extend(each),
            Which::FirstFree(_) if one_of.is_empty() => one_of.extend(each),
            Which::FirstFree(_) => {
                return Err(format!("`{ANY}` is for one board of a run"));
            }
        }
    }
    claims.extend(beside.claims.iter().cloned());
    Ok((claims, one_of))
}

/// Write `bundle` into `board` by the service, which records its receipt, journals the write and starts the image;
/// with `skips`, unless the board runs it: its answer.
pub(crate) fn write(
    program: &Program,
    client: &mut Client,
    board: &DeviceId,
    (image, bundle, skips): (&str, &ImageBundle, bool),
) -> Result<Written> {
    let git = |arguments: &[&str]| {
        oer_build_repository_checkout::git::text(program.parent, &program.root, arguments).ok()
    };
    let mut answer = client.run(
        Operation::Flash {
            board: board.to_string(),
            bundle: bundle.directory().display().to_string(),
            image: ImageIdentity {
                name: image.to_owned(),
                sha256: String::new(),
                commit: git(&["rev-parse", "HEAD"]),
                dirty: git(&["status", "--porcelain"]).map(|status| !status.is_empty()),
                origin: std::env::args().collect::<Vec<_>>().join(" "),
            },
            owner: oer_lab_client::owner::from_environment()?.to_string(),
            skip_carried: skips,
        },
        &mut std::io::sink(),
        None,
    )?;
    let written = answer.get("written") != Some(&serde_json::Value::Bool(false));
    let receipt = answer
        .get_mut("receipt")
        .map(serde_json::Value::take)
        .ok_or("the service returned no receipt")?;
    Ok(Written {
        receipt: serde_json::from_value(receipt)?,
        written,
    })
}

/// What a write came to.
pub(crate) struct Written {
    pub(crate) receipt: Receipt,
    /// Not so where the board ran it already.
    pub(crate) written: bool,
}

/// Whether the service answers: what came of one hello.
pub(crate) fn hello(command: &str) -> crate::choice::Answer {
    use crate::choice::Answer;
    match Client::stream() {
        Err(why) => Answer::Nobody(why),
        Ok(stream) => match Client::greet(stream, command, None) {
            Ok(_) => Answer::Answers,
            Err(why) => Answer::Silent(why),
        },
    }
}

/// Whether `cargo stand install` was here.
pub(crate) fn laboratory() -> Result<crate::choice::Laboratory> {
    use crate::choice::Laboratory;
    Ok(
        match oer_lab_model::units::installed(&oer_host_os_files::Host, &home()?)? {
            true => Laboratory::Installed,
            false => Laboratory::None,
        },
    )
}

fn home() -> Result<std::path::PathBuf> {
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    Ok(Path::new(&home).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_lab_records::claims::AIR;

    /// A stand with `duts` boards that may be the device under test.
    fn stand_with(duts: usize) -> Stand {
        let mut text = String::from(
            "schema = 2\n[stand]\nid = \"t\"\nair = \"exclusive\"\n[[hub]]\nid = \"h\"\nusb2 = \"1-1\"\n",
        );
        for index in 0..duts {
            text.push_str(&format!(
                "[[board]]\nid = \"dut-{index}\"\nusb-serial = \"02:00:00:00:25:6{index}\"\n\
                 chip = \"esp32s31\"\nradios = [\"wifi-2g4\"]\nroles = [\"dut\", \"peer\"]\n\
                 port = {{ hub = \"h\", port = {port} }}\nreset = [\"jtag\"]\n",
                port = index + 1,
            ));
        }
        Stand::parse(&text).unwrap()
    }

    #[test]
    fn the_only_board_of_the_role_is_the_device_and_of_several_none_is() {
        let one = stand_with(1);
        assert_eq!(under_test(&one, &["esp32s31"]).unwrap().id, "dut-0");
        assert!(
            under_test(&one, &["esp32c5"])
                .unwrap_err()
                .contains("no esp32c5")
        );
        let refused = under_test(&stand_with(2), &["esp32s31"]).unwrap_err();
        assert!(refused.contains("name one with --board"), "{refused}");
    }

    fn beside(claims: Vec<Claim>, equipment: Vec<&'static str>) -> Beside {
        Beside {
            scenario: Some("pair"),
            equipment,
            claims,
        }
    }

    #[test]
    fn a_lease_has_the_boards_and_what_stands_beside_them_and_nothing_else() {
        let listed = |last: u8| Listed {
            id: None,
            mac: DeviceId::parse(&format!("02:00:00:00:00:{last:02x}")).unwrap(),
            chip: None,
            port: None,
            now: Now::Free,
        };
        let of = |which| Board {
            which,
            uses: Uses::Watches,
        };
        let claim = |last: u8| Claim::board(listed(last).mac.as_str());
        let (a, b) = (of(Which::One(listed(1))), of(Which::One(listed(2))));
        assert_eq!(
            claims(&[&a], &Beside::default()),
            Ok((vec![claim(1)], vec![]))
        );
        let air = || {
            beside(
                vec![Claim::exclusive("router"), Claim::exclusive(AIR)],
                vec!["router"],
            )
        };
        assert_eq!(
            claims(&[&a, &b], &air()),
            Ok((
                vec![
                    claim(1),
                    claim(2),
                    Claim::exclusive("router"),
                    Claim::exclusive(AIR)
                ],
                vec![]
            ))
        );
        // Of several the service chooses, and says which.
        let any = of(Which::FirstFree(vec![listed(2), listed(3)]));
        assert_eq!(
            claims(&[&any], &Beside::default()),
            Ok((vec![], vec![claim(2), claim(3)]))
        );
        assert_eq!(given(&any, &[claim(3)]), Ok(listed(3)));
        assert!(given(&any, &[claim(1)]).is_err());
        assert!(claims(&[&any, &any], &Beside::default()).is_err());
    }

    #[test]
    fn equipment_that_the_stand_file_does_not_name_is_refused() {
        let resources = ["phone".to_owned()];
        assert_eq!(
            missing(&resources, &beside(Vec::new(), vec!["phone"])),
            Ok(())
        );
        let refused = missing(&resources, &beside(Vec::new(), vec!["phone", "router"]));
        assert!(refused.unwrap_err().contains("names no `router`"));
    }
}
