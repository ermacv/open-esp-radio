//! The systemd user units of the LAB service: that they are there is what "a laboratory is installed on this
//! computer" means. `cargo stand install` writes them, and nothing else does. The service's own directories say
//! less: a command that only looked made one.

use std::path::{Path, PathBuf};

use oer_host_os_files::FileSystem;

pub const SERVICE: &str = "oer-lab.service";
pub const SOCKET: &str = "oer-lab.socket";

/// Where they lie, of the user whose home is `home`.
pub fn directory(home: &Path) -> PathBuf {
    home.join(".config/systemd/user")
}

/// Whether either is there.
///
/// # Errors
/// It could not be read: whether there is a laboratory is not known.
pub fn installed(fs: &dyn FileSystem, home: &Path) -> std::io::Result<bool> {
    let directory = directory(home);
    Ok(fs.kind(&directory.join(SERVICE))?.is_some() || fs.kind(&directory.join(SOCKET))?.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_host_os_files::Memory;

    #[test]
    fn either_unit_is_an_installation_and_nothing_else_is() {
        let home = Path::new("/home/u");
        let fs = Memory::new();
        assert!(!installed(&fs, home).unwrap());
        fs.put(&home.join(".local/state/open-esp-radio/arbiter/state"), b"")
            .unwrap();
        assert!(!installed(&fs, home).unwrap());
        for unit in [SERVICE, SOCKET] {
            let fs = Memory::new();
            fs.put(&directory(home).join(unit), b"").unwrap();
            assert!(installed(&fs, home).unwrap(), "{unit}");
        }
    }
}
