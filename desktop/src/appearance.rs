//! Application preference, independent of the active workspace and its exports.
use rune::ColorScheme;
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    System,
    Light,
    #[default]
    Dark,
}

impl Appearance {
    pub const CHOICES: [(Self, &'static str); 3] = [
        (Self::System, "System"),
        (Self::Light, "Light"),
        (Self::Dark, "Dark"),
    ];

    pub fn dark(self, system_dark: bool) -> bool {
        match self {
            Self::System => system_dark,
            Self::Light => false,
            Self::Dark => true,
        }
    }

    pub fn native(self) -> ColorScheme {
        match self {
            Self::System => ColorScheme::System,
            Self::Light => ColorScheme::Light,
            Self::Dark => ColorScheme::Dark,
        }
    }

    /// Only seed a missing preference; don't overwrite an unreadable file.
    pub fn load(root: &Path) -> (Self, bool) {
        match fs::read(root.join("appearance.json")) {
            Ok(bytes) => (serde_json::from_slice(&bytes).unwrap_or_default(), false),
            Err(e) => (Self::default(), e.kind() == io::ErrorKind::NotFound),
        }
    }

    pub fn save(self, root: &Path, initialize: bool) -> io::Result<()> {
        let path = root.join("appearance.json");
        let mut tmp = tempfile::NamedTempFile::new_in(root)?;
        serde_json::to_writer(&mut tmp, &self)?;
        if initialize {
            // Another instance opening a different workspace can win this race.
            match tmp.persist_noclobber(path) {
                Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => (),
                Err(e) => return Err(e.error),
                Ok(_) => (),
            }
        } else {
            tmp.persist(path)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Appearance::*, *};

    #[test]
    fn overrides_ignore_os_until_system_is_restored() {
        for system in [true, false] {
            assert_eq!(
                [System, Light, Dark, System].map(|a| a.dark(system)),
                [system, false, true, system]
            );
        }
        assert_eq!(System.native(), ColorScheme::System);
        assert_eq!(Dark.native(), ColorScheme::Dark);
        assert_eq!(Light.native(), ColorScheme::Light);
    }

    #[test]
    fn first_launch_upgrade_and_subsequent_changes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(Appearance::load(root), (Dark, true));
        fs::write(root.join("workspace.sqlite3"), []).unwrap();
        assert_eq!(Appearance::load(root), (Dark, true));
        System.save(root, true).unwrap();
        Dark.save(root, true).unwrap();
        assert_eq!(Appearance::load(root), (System, false));
        for choice in [Dark, Light, System] {
            choice.save(root, false).unwrap();
            assert_eq!(Appearance::load(root), (choice, false));
        }
    }

    #[test]
    fn malformed_preferences_are_not_overwritten_on_load() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("appearance.json");
        for contents in ["{", "\"unknown\""] {
            fs::write(&file, contents).unwrap();
            assert_eq!(Appearance::load(dir.path()), (Dark, false));
            assert_eq!(fs::read_to_string(&file).unwrap(), contents);
        }
        assert!(Light.save(&file, false).is_err());
    }
}
