//! The phone's operations, run by the service over ADB with the logic of
//! `oer-lab-phone`. The stand file names the phone; its serial number never leaves
//! the service.

use std::sync::{Arc, atomic::AtomicBool};

use oer_host_os_process::Parent;
use oer_lab_model::Stand;
use oer_lab_phone::{
    adb::Adb,
    owed::Ledger,
    phone::Phone,
    script::{Key, Name, Passphrase},
};
use oer_lab_records::phone::{PhoneKey, PhoneOperation};

type Result<T> = std::result::Result<T, String>;

/// The phone that the stand file names.
fn phone(
    parent: Parent,
    stand: &Stand,
    ledger: &Ledger,
    stop: Arc<AtomicBool>,
) -> Result<Phone<Adb>> {
    let phone = stand
        .phone
        .as_ref()
        .ok_or("the stand file names no [phone]")?;
    if phone.kind != "android" {
        return Err(format!(
            "the stand file's [phone] is `{}`; the service drives `android`",
            phone.kind
        ));
    }
    let adb = Adb::new(parent, phone.adb_serial.clone(), stop);
    Ok(Phone::new(adb, ledger.clone()))
}

/// What no client can stop: a grant and a recovery.
fn unstopped() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

/// Run `operation` until `stop` is set.
pub(crate) fn run(
    parent: Parent,
    operation: &PhoneOperation,
    stand: &Stand,
    ledger: &Ledger,
    stop: Arc<AtomicBool>,
) -> Result<serde_json::Value> {
    let mut phone = phone(parent, stand, ledger, stop)?;
    match operation {
        PhoneOperation::State => serde_json::to_value(phone.state()?),
        PhoneOperation::Country => serde_json::to_value(phone.country()?),
        PhoneOperation::Hears { ssid } => serde_json::to_value(phone.hears(&Name::new(ssid)?)?),
        PhoneOperation::RestartWifi => serde_json::to_value(phone.restart_wifi()?),
        PhoneOperation::Join { ssid, by } => {
            let name = Name::new(ssid)?;
            serde_json::to_value(match by {
                PhoneKey::Open => phone.join(&name, Key::Open)?,
                PhoneKey::Wpa2(passphrase) => {
                    phone.join(&name, Key::Wpa2(&Passphrase::new(passphrase)?))?
                }
                PhoneKey::Wpa3(passphrase) => {
                    phone.join(&name, Key::Wpa3(&Passphrase::new(passphrase)?))?
                }
            })
        }
        PhoneOperation::Ping { address, count } => {
            serde_json::to_value(phone.ping(*address, *count)?)
        }
        PhoneOperation::Find { name } => serde_json::to_value(phone.find(&Name::new(name)?)?),
        PhoneOperation::Forget { ssid } => serde_json::to_value(phone.forget(&Name::new(ssid)?)?),
    }
    .map_err(|error| error.to_string())
}

/// Whether the phone can be worked, or what its owner has to do.
pub(crate) fn is_ready(parent: Parent, stand: &Stand, ledger: &Ledger) -> Result<()> {
    phone(parent, stand, ledger, unstopped())?.is_ready()
}

/// Its end state: nothing of ours is on it.
pub(crate) fn settle(parent: Parent, stand: &Stand, ledger: &Ledger) -> Result<()> {
    phone(parent, stand, ledger, unstopped())?.settle()
}
