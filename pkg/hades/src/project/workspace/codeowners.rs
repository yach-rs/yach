//! Read ownership declarations without leaving the explicitly handed-over root.

use std::io::Read;

use cap_std::ambient_authority;
use cap_std::fs::Dir;

use super::HandedOverProjectRoot;

const MAX_BYTES: u64 = 3 * 1024 * 1024;
const LOCATIONS: [&str; 3] = [".github/CODEOWNERS", "CODEOWNERS", "docs/CODEOWNERS"];

/// A declared path pattern and its explicitly named owners, in file order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct OwnershipArea {
    pub(crate) pattern: String,
    pub(crate) owners: Vec<Owner>,
}

/// An owner as declared in a CODEOWNERS file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Owner {
    User(String),
    Team(String),
    Email(String),
}

/// Result of reading the first available ownership declaration.
pub(crate) enum OwnershipRead {
    Missing,
    Failed,
    Present(Vec<OwnershipArea>),
}

/// Read the first standard location, distinguishing absence from failure.
pub(crate) fn read_areas(root: &HandedOverProjectRoot) -> OwnershipRead {
    let Ok(dir) = Dir::open_ambient_dir(root.as_path(), ambient_authority()) else {
        return OwnershipRead::Failed;
    };
    for location in LOCATIONS {
        match dir.metadata(location) {
            Ok(metadata) if !metadata.is_file() => return OwnershipRead::Failed,
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return OwnershipRead::Failed,
        }
        match dir.open(location) {
            Ok(file) => {
                let mut bytes = Vec::new();
                if file.take(MAX_BYTES + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > MAX_BYTES {
                    return OwnershipRead::Failed;
                }
                return String::from_utf8(bytes)
                    .map_or(OwnershipRead::Failed, |text| OwnershipRead::Present(parse(&text)));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return OwnershipRead::Failed,
        }
    }
    OwnershipRead::Missing
}

fn parse(text: &str) -> Vec<OwnershipArea> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let pattern = fields.next()?;
            if pattern.starts_with('#') || pattern.starts_with('!') || pattern.contains('[') {
                return None;
            }
            let owners = fields
                .take_while(|field| !field.starts_with('#'))
                .filter_map(parse_owner)
                .collect();
            Some(OwnershipArea {
                pattern: pattern.to_owned(),
                owners,
            })
        })
        .collect()
}

fn parse_owner(value: &str) -> Option<Owner> {
    if let Some(name) = value.strip_prefix('@') {
        if name.is_empty() {
            None
        } else if name.contains('/') {
            Some(Owner::Team(value.to_owned()))
        } else {
            Some(Owner::User(value.to_owned()))
        }
    } else if value.contains('@') {
        Some(Owner::Email(value.to_owned()))
    } else {
        None
    }
}
