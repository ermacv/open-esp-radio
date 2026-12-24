//! `cargo stand router`: the lab router's airtime queue limits (mac80211's
//! AQL) through the LAB service, under the caller's lease or a lease of
//! their own. A set is journaled by the service, and the router's end state
//! after the lease restores mac80211's defaults.

use oer_lab_client::protocol::Operation;
use oer_lab_records::{
    claims::{AIR, Claim},
    readiness::ROUTER,
    router::{RouterAccessCategory, RouterOperation},
};

use crate::Result;

#[derive(clap::Parser)]
#[command(name = "cargo stand router", no_binary_name = true)]
pub(crate) struct RouterCli {
    #[command(subcommand)]
    command: RouterCommand,
}

#[derive(clap::Subcommand)]
enum RouterCommand {
    /// Hold the router and the air until `stop` exists; throwaway.
    Hold {
        #[arg(long)]
        token: std::path::PathBuf,
        #[arg(long)]
        stop: std::path::PathBuf,
    },
    /// Run the operation whose JSON comes on stdin; throwaway.
    Op {
        /// Where its output goes.
        #[arg(long)]
        output: Option<std::path::PathBuf>,
        /// Stop it so long after it is ready.
        #[arg(long)]
        seconds: Option<u64>,
        /// Beside whoever holds the air.
        #[arg(long)]
        beside: bool,
    },
    /// Print the AP radio's airtime limits per access category and its
    /// total threshold as JSON, and with `--station` that station's own
    /// limits and pending airtime.
    Airtime {
        #[arg(long, value_name = "MAC")]
        station: Option<String>,
    },
    /// Set one access category's airtime limits on the AP radio, and with
    /// `--station` that station's own limits too, and print what the router
    /// reads back as JSON. Needs the router exclusively; the lease's end
    /// returns every category to mac80211's defaults.
    SetAirtime {
        #[arg(long, value_name = "MAC")]
        station: Option<String>,
        #[arg(long, value_enum)]
        ac: Category,
        #[arg(long, value_name = "MICROSECONDS")]
        low_us: u32,
        #[arg(long, value_name = "MICROSECONDS")]
        high_us: u32,
    },
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum Category {
    Vo,
    Vi,
    Be,
    Bk,
}

pub(crate) fn router(owner: String, cli: RouterCli) -> Result<std::process::ExitCode> {
    let (request, router) = match cli.command {
        RouterCommand::Hold { token, stop } => {
            let mut client = crate::service::lease(
                owner,
                String::from("tasks/751, the smoke session: router, laptop, phone"),
                vec![Claim::exclusive(ROUTER), Claim::exclusive(AIR)],
            )?;
            std::fs::write(&token, client.token().ok_or("no token")?)?;
            while !stop.exists() {
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
            return Ok(crate::service::end_lease(
                &mut client,
                std::process::ExitCode::SUCCESS,
            ));
        }
        RouterCommand::Op {
            output,
            seconds,
            beside,
        } => return op(owner, output, seconds, beside),
        RouterCommand::Airtime { station } => (
            RouterOperation::AirtimeLimits { mac: station },
            Claim::shared(ROUTER),
        ),
        RouterCommand::SetAirtime {
            station,
            ac,
            low_us,
            high_us,
        } => {
            if !inside_lease() {
                return Err(
                    "a set airtime limit lasts until its lease ends, and a lease of its \
                            own would end at once: run it inside `cargo stand lease --stand -- …`"
                        .into(),
                );
            }
            (
                RouterOperation::SetAirtimeLimit {
                    ac: match ac {
                        Category::Vo => RouterAccessCategory::Vo,
                        Category::Vi => RouterAccessCategory::Vi,
                        Category::Be => RouterAccessCategory::Be,
                        Category::Bk => RouterAccessCategory::Bk,
                    },
                    low_us,
                    high_us,
                    station,
                },
                Claim::exclusive(ROUTER),
            )
        }
    };
    // Every router operation needs the air too; the service refuses one
    // without it.
    let mut client = crate::service::lease(
        owner,
        String::from("stand router airtime"),
        vec![router, Claim::shared(AIR)],
    )?;
    let answer = crate::service::run(&mut client, Operation::Router { request })?;
    println!("{}", serde_json::to_string_pretty(&answer)?);
    Ok(crate::service::end_lease(
        &mut client,
        std::process::ExitCode::SUCCESS,
    ))
}

/// Whether this command runs inside a lease it joins.
fn inside_lease() -> bool {
    std::env::var(oer_lab_client::protocol::LEASE_ENV).is_ok_and(|token| !token.is_empty())
}

fn op(
    owner: String,
    output: Option<std::path::PathBuf>,
    seconds: Option<u64>,
    beside: bool,
) -> Result<std::process::ExitCode> {
    use std::io::{Read as _, Write as _};
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text)?;
    let request: RouterOperation = serde_json::from_str(&text)?;
    let mut client = crate::service::lease(
        owner,
        String::from("stand router op"),
        if beside {
            vec![Claim::exclusive(ROUTER)]
        } else {
            vec![Claim::exclusive(ROUTER), Claim::exclusive(AIR)]
        },
    )?;
    let mut running = client.start(Operation::Router { request })?;
    let mut file = output.map(std::fs::File::create).transpose()?;
    let input = running.input();
    let answer = loop {
        use oer_lab_client::client::Event;
        match running.event() {
            Event::Output(bytes) => {
                if let Some(file) = &mut file {
                    file.write_all(&bytes)?;
                }
            }
            Event::Ready => {
                eprintln!("ready");
                if let Some(seconds) = seconds {
                    let input = running.input();
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_secs(seconds));
                        let _ = input.cancel();
                    });
                }
            }
            Event::Lost(bytes) => eprintln!("lost {bytes}"),
            Event::Finished(result) => break result,
        }
    };
    drop(input);
    match answer {
        Ok(answer) => println!("{}", serde_json::to_string_pretty(&answer)?),
        Err(error) => eprintln!("refused: {error}"),
    }
    drop(running);
    Ok(crate::service::end_lease(
        &mut client,
        std::process::ExitCode::SUCCESS,
    ))
}
