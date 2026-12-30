//! `[dependencies]` holds a list of packages for each package manager and a
//! table for each Git or local library.
use super::{DependencyManagerKind, SourceDependency};
use serde::{
    Deserialize, Deserializer,
    de::{Error, MapAccess, SeqAccess, Visitor, value},
};
use std::collections::BTreeMap;
use std::fmt;

pub type Packages = BTreeMap<DependencyManagerKind, Vec<String>>;
pub type SourceDependencies = BTreeMap<String, SourceDependency>;

#[derive(Default)]
pub struct Dependencies {
    pub packages: Packages,
    pub sources: SourceDependencies,
}

pub(super) const MOVED: &str = "\nPackage lists belong in `dependencies`. Rename the `packages` \
     table, or move its lists if the file already has a `dependencies` table.";

/// Reject the old name of a table where serde would not notice it.
/// `read_file` adds the advice.
pub(super) fn moved<'de, D: Deserializer<'de>>(_: D) -> Result<Option<Packages>, D::Error> {
    Err(D::Error::custom("unknown field `packages`"))
}

fn manager(name: &str) -> Option<DependencyManagerKind> {
    Some(match name {
        "conan" => DependencyManagerKind::Conan,
        "vcpkg" => DependencyManagerKind::Vcpkg,
        "spack" => DependencyManagerKind::Spack,
        "mxe" => DependencyManagerKind::Mxe,
        _ => return None,
    })
}

enum Entry {
    Packages(Vec<String>),
    Source(SourceDependency),
}

// An untagged enum would hide which field of a table is wrong.
impl<'de> Deserialize<'de> for Entry {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct EntryVisitor;
        impl<'de> Visitor<'de> for EntryVisitor {
            type Value = Entry;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(
                    "a table such as { path = \"../name\" } or { git = \"https://...\", tag = \"v1.0\" }, \
                     or the package list of a manager, such as conan = [\"fmt/11.0.2\"]",
                )
            }

            fn visit_seq<A: SeqAccess<'de>>(self, list: A) -> Result<Entry, A::Error> {
                Deserialize::deserialize(value::SeqAccessDeserializer::new(list))
                    .map(Entry::Packages)
            }

            fn visit_map<A: MapAccess<'de>>(self, table: A) -> Result<Entry, A::Error> {
                Deserialize::deserialize(value::MapAccessDeserializer::new(table))
                    .map(Entry::Source)
            }
        }
        input.deserialize_any(EntryVisitor)
    }
}

impl<'de> Deserialize<'de> for Dependencies {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct TableVisitor;
        impl<'de> Visitor<'de> for TableVisitor {
            type Value = Dependencies;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a table of dependencies")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut table: A) -> Result<Self::Value, A::Error> {
                let mut result = Dependencies::default();
                while let Some(name) = table.next_key::<String>()? {
                    match table.next_value()? {
                        Entry::Source(source) => {
                            result.sources.insert(name, source);
                        }
                        Entry::Packages(specs) => {
                            let kind = manager(&name).ok_or_else(|| {
                                A::Error::custom(format!(
                                    "{name} is not a package manager. Only conan, vcpkg, spack and mxe take a list"
                                ))
                            })?;
                            result.packages.insert(kind, specs);
                        }
                    }
                }
                Ok(result)
            }
        }
        input.deserialize_map(TableVisitor)
    }
}

/// The table of an environment or a cross target, which share the project's sources.
pub(super) fn packages_only<'de, D, T>(input: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: From<Packages>,
{
    let table = Dependencies::deserialize(input)?;
    if let Some(name) = table.sources.keys().next() {
        return Err(D::Error::custom(format!(
            "environments and targets only take package lists. Declare {name} in the main [dependencies]"
        )));
    }
    Ok(table.packages.into())
}
