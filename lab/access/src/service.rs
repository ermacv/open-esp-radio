//! The service's way: a lease of the board from the laboratory's service, which runs every operation on it.

use std::path::Path;

use oer_board_device::Receipt;
use oer_board_identity::DeviceId;
use oer_build_image_bundle::ImageBundle;
use oer_lab_client::{
    client::{Client, Ended},
    protocol::{LEASE_ENV, LeaseRequest, Operation},
};
use oer_lab_model::{Stand, rom::ResetPath};
use oer_lab_records::{claims::Claim, journal::ImageIdentity, readiness::Readiness};

use crate::{
    Program, Result,
    console::{Console, of_service},
    select::{Listed, Uses, select},
};

/// The stand file, which a laboratory has.
fn stand() -> Result<Stand> {
    Stand::load(&oer_os_files::Host, &oer_lab_model::path()?)
}

/// The attached boards as the service finds them, by the names and the chips of the stand file.
pub(crate) fn boards(program: &Program<'_>) -> Result<Vec<Listed>> {
    let stand = stand()?;
    let mut client = Client::open(program.parent, &program.command)?;
    // Inside a lease its boards are this command's own.
    let resources = match std::env::var_os(LEASE_ENV) {
        Some(_) => Vec::new(),
        None => client.report()?.resources,
    };
    let mut boards = Vec::new();
    for board in client.inventory()? {
        if let Some(warning) = &board.warning {
            eprintln!("warning: {warning}");
        }
        let resource = format!("board:{}", board.mac);
        let free = !resources
            .iter()
            .any(|(name, now)| *name == resource && !matches!(now, Readiness::Ready { .. }));
        boards.push(Listed {
            chip: stand
                .board_by_mac(&board.mac)
                .map(|entry| entry.chip.clone()),
            id: board.id,
            mac: DeviceId::parse(&board.mac)?,
            port: board.tty,
            free,
        });
    }
    Ok(boards)
}

/// The board that `named` names in the stand file, on USB or not: the service may bring it back. Any other name,
/// and none, is looked for among the attached ones.
pub(crate) fn board(program: &Program<'_>, named: Option<&str>, uses: Uses) -> Result<Listed> {
    let stand = stand()?;
    let Some(entry) = named.and_then(|name| stand.board(name)) else {
        return Ok(select(&boards(program)?, named, uses)?);
    };
    if !uses.takes(Some(&entry.chip)) {
        return Err(format!("board {}: {}", entry.id, uses.refuses(&entry.chip)).into());
    }
    Ok(Listed {
        id: Some(entry.id.clone()),
        mac: entry.device_id()?,
        chip: Some(entry.chip.clone()),
        port: None,
        free: true,
    })
}

/// A board that the service lent to this command.
pub(crate) struct Lent {
    client: Client,
    mac: DeviceId,
}

impl Lent {
    /// Lease `board`: a command waits for its turn, and is told for whom.
    pub(crate) fn hold(program: &Program<'_>, board: &Listed) -> Result<Self> {
        let mut client = Client::open(program.parent, &program.command)?;
        client.acquire(
            LeaseRequest {
                owner: oer_lab_client::owner::from_environment()?.to_string(),
                work: program.command.clone(),
                scenarios: Vec::new(),
                run: None,
                // An image's radio works only on its command: the board alone.
                claims: vec![Claim::board(board.mac.as_str())],
                maintenance: None,
                divisible: false,
            },
            &mut |message| eprintln!("{}: {message}", program.name),
        )?;
        Ok(Self {
            client,
            mac: board.mac.clone(),
        })
    }

    /// The service records the board's receipt, journals the write and starts the image.
    pub(crate) fn write(
        &mut self,
        program: &Program<'_>,
        image: &str,
        bundle: &ImageBundle,
    ) -> Result<Receipt> {
        let git = |arguments: &[&str]| {
            oer_build_repository_checkout::git::text(program.parent, program.root, arguments).ok()
        };
        let mut written = self.client.run(
            Operation::Flash {
                board: self.mac.to_string(),
                bundle: bundle.directory().display().to_string(),
                image: ImageIdentity {
                    name: image.to_owned(),
                    sha256: String::new(),
                    commit: git(&["rev-parse", "HEAD"]),
                    dirty: git(&["status", "--porcelain"]).map(|status| !status.is_empty()),
                    origin: program.command.clone(),
                },
                owner: oer_lab_client::owner::from_environment()?.to_string(),
                skip_carried: false,
            },
            &mut std::io::sink(),
            None,
        )?;
        let receipt = written
            .get_mut("receipt")
            .map(serde_json::Value::take)
            .ok_or("the service returned no receipt")?;
        Ok(serde_json::from_value(receipt)?)
    }

    pub(crate) fn console(&mut self, resets: bool) -> std::result::Result<Console, String> {
        let board = self.mac.to_string();
        let reset = resets;
        self.client
            .start(Operation::Console { board, reset })
            .map(of_service)
    }

    pub(crate) fn reset(&mut self) -> Result<Option<String>> {
        let said = self.client.run(
            Operation::Reset {
                board: self.mac.to_string(),
                path: Some(ResetPath::Rts),
            },
            &mut std::io::sink(),
            None,
        )?;
        Ok(serde_json::from_value(said)?)
    }

    pub(crate) fn end(mut self) -> Ended {
        self.client.release()
    }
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
        match oer_lab_model::units::installed(&oer_os_files::Host, &home()?)? {
            true => Laboratory::Installed,
            false => Laboratory::None,
        },
    )
}

fn home() -> Result<std::path::PathBuf> {
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    Ok(Path::new(&home).to_owned())
}
