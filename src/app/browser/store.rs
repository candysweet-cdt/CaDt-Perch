//! Versioned, DPAPI-protected Perch metadata; never opens a browser file.
use super::{Error, Profile, Site, account_order};
use crate::core::{model::PlatformId, secret};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::{self, OpenOptions},
    io::Read,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};

const MAX: u64 = 256 * 1024;
const MAX_ALIASES: usize = 512;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::app) struct Binding {
    pub id: String,
    pub alias: String,
    pub profile: Profile,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Disk {
    version: u8,
    entries: Vec<Binding>,
}
impl Disk {
    fn valid(&self) -> bool {
        let mut keys = BTreeSet::new();
        let mut aliases = BTreeSet::new();
        let mut directories = BTreeSet::new();
        self.version == 1
            && self.entries.len() <= MAX_ALIASES
            && self.entries.iter().all(|b| {
                b.id.len() == 24
                    && b.id
                        .bytes()
                        .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
                    && valid_alias(&b.alias)
                    && keys.insert(&b.id)
                    && aliases.insert(b.alias.to_lowercase())
                    && b.profile.valid()
                    && directories.insert(b.profile.label())
            })
    }
}
fn valid_alias(s: &str) -> bool {
    s.trim() == s
        && !s.is_empty()
        && s.chars().count() <= 48
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}

#[derive(Clone)]
pub(crate) struct Store {
    root: Option<PathBuf>,
}
impl Store {
    pub fn new(base: Option<PathBuf>) -> Self {
        Self {
            root: base.map(|path| path.join("browser-aliases")),
        }
    }
    fn directory(&self, id: PlatformId, write: bool) -> Result<&Path, Error> {
        if Site::of(id).is_none() {
            return Err(Error::Read);
        }
        let root = self.root.as_deref().ok_or(Error::Read)?;
        let parent = root.parent().ok_or(Error::Read)?;
        account_order::check(parent, true).map_err(|_| Error::Read)?;
        account_order::check(root, true).map_err(|_| Error::Read)?;
        if write {
            fs::create_dir_all(root).map_err(|_| Error::Save)?;
            account_order::check(parent, true).map_err(|_| Error::Save)?;
            account_order::check(root, true).map_err(|_| Error::Save)?;
        }
        Ok(root)
    }

    fn read(path: &Path) -> Result<(Disk, Option<Vec<u8>>), Error> {
        if !account_order::check(path, false).map_err(|_| Error::Read)? {
            return Ok((
                Disk {
                    version: 1,
                    entries: Vec::new(),
                },
                None,
            ));
        }
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(|_| Error::Read)?;
        if file.metadata().map_err(|_| Error::Read)?.file_attributes()
            & FILE_ATTRIBUTE_REPARSE_POINT
            != 0
        {
            return Err(Error::Read);
        }
        let mut raw = Vec::new();
        file.take(MAX + 1)
            .read_to_end(&mut raw)
            .map_err(|_| Error::Read)?;
        if raw.len() as u64 > MAX {
            return Err(Error::Read);
        }
        let clear = secret::unprotect(&raw).map_err(|_| Error::Read)?;
        let disk: Disk = serde_json::from_slice(&clear).map_err(|_| Error::Read)?;
        if !disk.valid() {
            return Err(Error::Read);
        }
        Ok((disk, Some(raw)))
    }

    pub(in crate::app) fn load(&self, id: PlatformId) -> Result<Vec<Binding>, Error> {
        let root = self.directory(id, false)?;
        Self::read(&root.join(format!("{}.bin", id.key()))).map(|(disk, _)| disk.entries)
    }

    pub(in crate::app) fn commit(
        &self,
        id: PlatformId,
        op: super::Mutation,
    ) -> Result<(Vec<Binding>, Option<String>), Error> {
        let root = self.directory(id, true)?;
        let _lock = account_order::take_lock(&root.join(format!("{}.lock", id.key())))
            .map_err(|_| Error::Save)?;
        let path = root.join(format!("{}.bin", id.key()));
        let (mut disk, before) = Self::read(&path)?;
        let selection = match op {
            super::Mutation::Save {
                before,
                alias,
                profile,
            } => {
                let alias = alias.trim().to_owned();
                if !valid_alias(&alias)
                    || disk.entries.iter().any(|b| {
                        Some(&b.id) != before.as_ref().map(|b| &b.id)
                            && b.alias.to_lowercase() == alias.to_lowercase()
                    })
                {
                    return Err(Error::Alias);
                }
                if !profile.valid() {
                    return Err(Error::Profile);
                }
                if disk.entries.iter().any(|b| {
                    Some(&b.id) != before.as_ref().map(|b| &b.id)
                        && b.profile.label() == profile.label()
                }) {
                    return Err(Error::ProfileUsed);
                }
                if let Some(before) = before {
                    let row = disk
                        .entries
                        .iter_mut()
                        .find(|b| **b == before)
                        .ok_or(Error::Save)?;
                    row.alias = alias;
                    row.profile = profile;
                    Some(row.id.clone())
                } else {
                    if disk.entries.len() >= MAX_ALIASES {
                        return Err(Error::Save);
                    }
                    let id = secret::random_hex(12).map_err(|_| Error::Save)?;
                    disk.entries.push(Binding {
                        id: id.clone(),
                        alias,
                        profile,
                    });
                    Some(id)
                }
            }
            super::Mutation::Remove(before) => {
                let at = disk
                    .entries
                    .iter()
                    .position(|x| *x == before)
                    .ok_or(Error::Save)?;
                disk.entries.remove(at);
                disk.entries
                    .get(at.min(disk.entries.len().saturating_sub(1)))
                    .map(|b| b.id.clone())
            }
        };
        let json = serde_json::to_vec(&disk).map_err(|_| Error::Save)?;
        let encrypted = secret::protect(&json).map_err(|_| Error::Save)?;
        if encrypted.len() as u64 > MAX {
            return Err(Error::Save);
        }
        if let Some(before) = before {
            let backup = root.join(format!("{}.backup", id.key()));
            account_order::check(&backup, false).map_err(|_| Error::Save)?;
            secret::write_atomic(&backup, &before).map_err(|_| Error::Save)?;
        }
        secret::write_atomic(&path, &encrypted).map_err(|_| Error::Save)?;
        Ok((disk.entries, selection))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::{Edition, PlatformKind};
    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn aliases_are_local_separate_and_do_not_overwrite_on_conflict() {
        let temp = Temp(std::env::temp_dir().join(format!(
            "perch-browser-store-{}",
            secret::random_hex(8).unwrap()
        )));
        let store = Store::new(Some(temp.0.clone()));
        let cn = PlatformId::new(PlatformKind::Qoder, Edition::China);
        let intl = PlatformId::new(PlatformKind::Qoder, Edition::International);
        let profile = Profile {
            directory: "Default".into(),
            volume: 14,
            index: 42,
            created: 123,
        };
        let add = |name: &str| super::super::Mutation::Save {
            before: None,
            alias: name.into(),
            profile: profile.clone(),
        };
        let (created, _) = store.commit(cn, add("Fixture A")).unwrap();
        assert!(matches!(
            store.commit(cn, add("fixture a")),
            Err(Error::Alias)
        ));
        assert!(store.load(intl).unwrap().is_empty());
        let second = Store::new(Some(temp.0.clone()));
        assert_eq!(second.load(cn).unwrap(), created);
        let (_, selected) = second
            .commit(cn, super::super::Mutation::Remove(created[0].clone()))
            .unwrap();
        assert!(selected.is_none());
        assert!(store.load(cn).unwrap().is_empty());
        let path = temp.0.join("browser-aliases/qoder-cn.bin");
        assert!(!String::from_utf8_lossy(&fs::read(path).unwrap()).contains("Fixture A"));
    }
}
