//! Who uses a board now, for programs that do not ask one another.
//!
//! A command that opens a board's port by itself and the laboratory's service know nothing of each other, and
//! an open port tells only the moment: between a write and its console the port is closed. So whoever
//! uses a board holds it for the whole use, by a lock on a file of the board's in the user's runtime
//! directory: a command from its first act on the board to its last, the service from the grant of a
//! lease until the board was reset behind it. The lock is the kernel's and ends with its process, so
//! nobody leaves one behind.
//!
//! The file says by whom, for the one who is refused. The words are no part of the lock.

use std::path::PathBuf;

use oer_board_identity::DeviceId;
use oer_host_os_files::xdg::Base;
use oer_host_os_process::lock::{FileLock, Mode, Moved};

/// The variables that place [`Files`]' directory, in the order it reads them.
const PLACED_BY: [&str; 3] = [Base::Runtime.variable(), Base::Cache.variable(), "HOME"];

/// Why a board is not held.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NotHeld {
    /// Somebody uses it, by these words.
    Taken { by: String },
    /// Whether somebody does is not known.
    Unknown(String),
}

impl std::fmt::Display for NotHeld {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Taken { by } => write!(formatter, "it is used by {by}"),
            Self::Unknown(why) => write!(formatter, "whether it is used is not known: {why}"),
        }
    }
}

impl std::error::Error for NotHeld {}

/// Where a board's use is known.
pub trait Holds: Send + Sync {
    /// Hold the board `mac`, which `by` uses from now on, until the value is given back.
    ///
    /// # Errors
    /// Somebody else holds it, or it could not be asked.
    fn hold(&self, mac: &DeviceId, by: &str) -> Result<Hold, NotHeld>;
}

/// The use of a board. Dropped, it ends as by [`Hold::release`], with nobody to hear a failure.
#[must_use = "a board is held as long as this lives"]
pub struct Hold(Box<dyn Held>);

impl Hold {
    /// The use that `held` ends.
    pub fn new(held: impl Held + 'static) -> Self {
        Self(Box::new(held))
    }

    /// End it.
    ///
    /// # Errors
    /// The file system's: the kernel ends it with the process.
    pub fn release(self) -> Result<(), String> {
        self.0.release()
    }
}

/// What a [`Hold`] is over. Its drop ends it too.
pub trait Held: Send {
    /// End it, and answer whether that went well.
    ///
    /// # Errors
    /// It did not.
    fn release(self: Box<Self>) -> Result<(), String>;
}

/// The uses of the boards of this computer, a file each. A test has [`Memory`].
pub struct Files {
    directory: PathBuf,
}

impl Files {
    /// Those of this user.
    ///
    /// # Errors
    /// Nothing places the directory.
    pub fn open() -> crate::Result<Self> {
        Ok(Self {
            directory: oer_host_os_files::xdg::path(Base::Runtime, "boards")?,
        })
    }
}

impl Holds for Files {
    fn hold(&self, mac: &DeviceId, by: &str) -> Result<Hold, NotHeld> {
        let path = self.directory.join(format!("{}.lock", mac.compact()));
        let taken = FileLock::try_acquire(&path, Mode::Exclusive, Moved::Variables(&PLACED_BY))
            .map_err(|error| NotHeld::Unknown(error.to_string()))?;
        match taken {
            Some(lock) => {
                // In place: another file of the name would be another lock.
                std::fs::write(&path, by)
                    .map_err(|error| NotHeld::Unknown(format!("{}: {error}", path.display())))?;
                Ok(Hold::new(lock))
            }
            None => Err(NotHeld::Taken {
                by: named(std::fs::read_to_string(&path)),
            }),
        }
    }
}

/// The words in a taken file. Its holder writes them behind the lock.
fn named(read: std::io::Result<String>) -> String {
    read.ok()
        .filter(|by| !by.is_empty())
        .unwrap_or_else(|| "a program that did not say its name".to_owned())
}

impl Held for FileLock {
    fn release(self: Box<Self>) -> Result<(), String> {
        FileLock::release(*self).map_err(|error| error.to_string())
    }
}

#[cfg(any(test, feature = "test-support"))]
pub use memory::Memory;

#[cfg(any(test, feature = "test-support"))]
mod memory {
    use std::{
        collections::BTreeMap,
        sync::{Arc, Mutex, PoisonError},
    };

    use super::{DeviceId, Held, Hold, Holds, NotHeld};

    /// The boards in use, by whom, and how many uses there were.
    #[derive(Default)]
    struct Uses {
        now: BTreeMap<DeviceId, (u64, String)>,
        ever: u64,
    }

    /// The uses of a test's boards.
    #[derive(Clone, Default)]
    pub struct Memory(Arc<Mutex<Uses>>);

    impl Memory {
        /// The processes that held boards are no more, and the kernel freed them.
        pub fn holders_died(&self) {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .now
                .clear();
        }
    }

    struct Use(Arc<Mutex<Uses>>, DeviceId, u64);

    impl Drop for Use {
        fn drop(&mut self) {
            let mut uses = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            if uses
                .now
                .get(&self.1)
                .is_some_and(|(use_, _)| *use_ == self.2)
            {
                uses.now.remove(&self.1);
            }
        }
    }

    impl Held for Use {
        fn release(self: Box<Self>) -> Result<(), String> {
            Ok(())
        }
    }

    impl Holds for Memory {
        fn hold(&self, mac: &DeviceId, by: &str) -> Result<Hold, NotHeld> {
            let mut uses = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((_, by)) = uses.now.get(mac) {
                return Err(NotHeld::Taken { by: by.clone() });
            }
            uses.ever += 1;
            let number = uses.ever;
            uses.now.insert(mac.clone(), (number, by.to_owned()));
            Ok(Hold::new(Use(Arc::clone(&self.0), mac.clone(), number)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_board_names_its_user_or_says_that_it_cannot() {
        assert_eq!(named(Ok("lease #7".to_owned())), "lease #7");
        for unnamed in [
            Ok(String::new()),
            Err(std::io::ErrorKind::PermissionDenied.into()),
        ] {
            assert!(named(unnamed).contains("did not say its name"));
        }
    }

    #[test]
    fn a_board_is_held_once_and_is_free_behind_its_hold() {
        let holds = Memory::default();
        let mac = DeviceId::parse("02:00:00:00:00:0a").unwrap();
        let other = DeviceId::parse("02:00:00:00:00:0b").unwrap();
        let first = holds.hold(&mac, "the first").unwrap();
        let refused = holds.hold(&mac, "the second").err();
        assert_eq!(
            refused,
            Some(NotHeld::Taken {
                by: "the first".to_owned()
            })
        );
        drop(holds.hold(&other, "the second").unwrap());
        first.release().unwrap();
        drop(holds.hold(&mac, "the second").unwrap());
        assert!(holds.hold(&mac, "the third").is_ok());
    }
}
