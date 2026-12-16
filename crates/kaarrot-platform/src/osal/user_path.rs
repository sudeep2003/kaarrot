use std::path::Path;

use crate::osal::pure::path_entry;
use crate::osal::PlatformError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserPathValue {
    pub value: String,
    pub expandable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathChange {
    Added,
    AlreadyPresent,
    Removed,
    NotPresent,
}

impl PathChange {
    #[must_use]
    pub const fn wrote(self) -> bool {
        matches!(self, Self::Added | Self::Removed)
    }
}

pub trait UserPath {
    fn read(&self) -> Result<Option<UserPathValue>, PlatformError>;

    fn write(&self, value: &UserPathValue) -> Result<(), PlatformError>;

    fn notify_change(&self) -> Result<bool, PlatformError> {
        Ok(false)
    }

    fn add_entry(&self, dir: &Path) -> Result<PathChange, PlatformError> {
        let entry = entry_text(dir)?;
        let current = self.read()?;
        let expandable = current.as_ref().is_none_or(|c| c.expandable);
        let value = current.map(|c| c.value).unwrap_or_default();
        match path_entry::prepend(&value, &entry) {
            None => Ok(PathChange::AlreadyPresent),
            Some(next) => {
                self.write(&UserPathValue {
                    value: next,
                    expandable,
                })?;
                Ok(PathChange::Added)
            }
        }
    }

    fn remove_entry(&self, dir: &Path) -> Result<PathChange, PlatformError> {
        let entry = entry_text(dir)?;
        let Some(current) = self.read()? else {
            return Ok(PathChange::NotPresent);
        };
        match path_entry::remove(&current.value, &entry) {
            None => Ok(PathChange::NotPresent),
            Some(next) => {
                self.write(&UserPathValue {
                    value: next,
                    expandable: current.expandable,
                })?;
                Ok(PathChange::Removed)
            }
        }
    }
}

fn entry_text(dir: &Path) -> Result<String, PlatformError> {
    dir.to_str().map(str::to_owned).ok_or(PlatformError::Io {
        path: dir.to_path_buf(),
        source: std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "directory name is not valid Unicode, so it cannot be written to PATH",
        ),
    })
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[derive(Default)]
    struct FakeStore {
        stored: RefCell<Option<UserPathValue>>,
        writes: RefCell<usize>,
    }

    impl FakeStore {
        fn with(value: &str, expandable: bool) -> Self {
            Self {
                stored: RefCell::new(Some(UserPathValue {
                    value: value.to_owned(),
                    expandable,
                })),
                writes: RefCell::new(0),
            }
        }
        fn value(&self) -> Option<UserPathValue> {
            self.stored.borrow().clone()
        }
    }

    impl UserPath for FakeStore {
        fn read(&self) -> Result<Option<UserPathValue>, PlatformError> {
            Ok(self.stored.borrow().clone())
        }
        fn write(&self, value: &UserPathValue) -> Result<(), PlatformError> {
            *self.writes.borrow_mut() += 1;
            *self.stored.borrow_mut() = Some(value.clone());
            Ok(())
        }
    }

    fn shim() -> &'static Path {
        Path::new(r"C:\data\kaarrot\bin")
    }

    #[test]
    fn add_then_remove_restores_the_original_bytes() {
        let original = r"%PNPM_HOME%\bin;C:\one;D:\php;";
        let store = FakeStore::with(original, true);

        assert_eq!(store.add_entry(shim()).unwrap(), PathChange::Added);
        assert!(store.value().unwrap().value.starts_with(r"C:\data\kaarrot\bin;"));

        assert_eq!(store.remove_entry(shim()).unwrap(), PathChange::Removed);
        assert_eq!(store.value().unwrap().value, original);
    }

    #[test]
    fn the_expandable_flag_survives_both_edits() {
        let store = FakeStore::with(r"%USERPROFILE%\bin", true);
        store.add_entry(shim()).unwrap();
        assert!(store.value().unwrap().expandable);
        store.remove_entry(shim()).unwrap();
        assert!(store.value().unwrap().expandable);
    }

    #[test]
    fn a_plain_value_is_not_promoted_to_expandable() {
        let store = FakeStore::with(r"C:\one", false);
        store.add_entry(shim()).unwrap();
        assert!(!store.value().unwrap().expandable);
    }

    #[test]
    fn adding_twice_writes_once() {
        let store = FakeStore::with(r"C:\one", true);
        assert_eq!(store.add_entry(shim()).unwrap(), PathChange::Added);
        assert_eq!(store.add_entry(shim()).unwrap(), PathChange::AlreadyPresent);
        assert_eq!(*store.writes.borrow(), 1);
    }

    #[test]
    fn removing_what_is_not_there_writes_nothing() {
        let store = FakeStore::with(r"C:\one", true);
        assert_eq!(store.remove_entry(shim()).unwrap(), PathChange::NotPresent);
        assert_eq!(*store.writes.borrow(), 0);
    }

    #[test]
    fn an_absent_value_is_created_expandable() {
        let store = FakeStore::default();
        assert_eq!(store.add_entry(shim()).unwrap(), PathChange::Added);
        let stored = store.value().unwrap();
        assert_eq!(stored.value, shim().display().to_string());
        assert!(stored.expandable);
    }

    #[test]
    fn removing_from_an_absent_value_is_not_an_error() {
        let store = FakeStore::default();
        assert_eq!(store.remove_entry(shim()).unwrap(), PathChange::NotPresent);
        assert_eq!(*store.writes.borrow(), 0);
    }

    #[test]
    fn wrote_reports_only_the_mutating_outcomes() {
        assert!(PathChange::Added.wrote());
        assert!(PathChange::Removed.wrote());
        assert!(!PathChange::AlreadyPresent.wrote());
        assert!(!PathChange::NotPresent.wrote());
    }

    #[test]
    fn the_default_notification_reports_that_it_did_nothing() {
        assert!(!FakeStore::default().notify_change().unwrap());
    }
}
