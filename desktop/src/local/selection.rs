//! Private last-project record. No filesystem reads, app/session data, or
//! serialization dependency. The old path-only form is never auto-restored.
use std::{io, path::{Path, PathBuf}};

pub(super) const LIMIT: usize = 128 * 1024;
const HEADER: &str = "Dreaming-last-project-v1\n";

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Record {
    Bound { path: PathBuf, binding: String },
    Legacy(PathBuf),
}
impl Record {
    pub(super) fn path(&self) -> &Path {
        match self {
            Self::Bound { path, .. } | Self::Legacy(path) => path,
        }
    }
}

fn invalid() -> io::Error {
    io::Error::from(io::ErrorKind::InvalidData)
}

pub(super) fn local(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if !matches!(path.components().next(), Some(Component::Prefix(p))
            if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        {
            return false;
        }
    }
    path.is_absolute()
        && path.parent().is_some()
        && path
            .to_str()
            .is_some_and(|s| !s.chars().any(char::is_control))
        && !path
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
}

fn checked_path(name: &str) -> io::Result<PathBuf> {
    let path = PathBuf::from(name);
    if !local(&path) {
        return Err(invalid());
    }
    Ok(path)
}

fn binding(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64 && hex.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f'))
    })
}

pub(super) fn decode(raw: &[u8]) -> io::Result<Record> {
    if raw.is_empty() || raw.len() > LIMIT {
        return Err(invalid());
    }
    let text = std::str::from_utf8(raw).map_err(|_| invalid())?;
    if let Some(record) = text.strip_prefix(HEADER) {
        let (stamp, name) = record.split_once('\n').ok_or_else(invalid)?;
        if !binding(stamp) {
            return Err(invalid());
        }
        Ok(Record::Bound { path: checked_path(name)?, binding: stamp.to_owned() })
    } else {
        // Only a valid absolute old spelling is legacy. Unknown versions,
        // malformed headers, relative paths and extra lines cannot migrate.
        Ok(Record::Legacy(checked_path(text)?))
    }
}

pub(super) fn encode(path: &Path, stamp: &str) -> io::Result<Vec<u8>> {
    let name = path.to_str().ok_or_else(invalid)?;
    if !local(path) || !binding(stamp) {
        return Err(invalid());
    }
    let raw = format!("{HEADER}{stamp}\n{name}").into_bytes();
    if raw.len() > LIMIT {
        return Err(invalid());
    }
    Ok(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named() -> PathBuf {
        #[cfg(windows)]
        { PathBuf::from(r"C:\owner\Dự án β") }
        #[cfg(not(windows))]
        { PathBuf::from("/owner/Dự án β") }
    }

    #[test]
    fn versioned_pointer_keeps_exact_unicode_path_and_separate_binding() {
        let path = named();
        let binding = format!("sha256:{}","a".repeat(64));
        let raw = encode(&path,&binding).unwrap();
        assert!(matches!(decode(&raw).unwrap(),Record::Bound { path:p, binding:b }
            if p.as_os_str()==path.as_os_str() && b==binding));
        assert_eq!(raw,format!("{HEADER}{binding}\n{}",path.to_str().unwrap()).into_bytes());
        assert!(matches!(decode(path.to_str().unwrap().as_bytes()).unwrap(),Record::Legacy(p)
            if p.as_os_str()==path.as_os_str()));
    }

    #[test]
    fn invalid_version_digest_shape_extra_field_or_path_is_not_legacy() {
        let path = named();
        let name = path.to_str().unwrap();
        let stamp = format!("sha256:{}","a".repeat(64));
        for wrong in [
            format!("Dreaming-last-project-v2\n{stamp}\n{name}"),
            format!("{HEADER}sha256:{}\n{name}","A".repeat(64)),
            format!("{HEADER}sha256:{}\n{name}","a".repeat(63)),
            format!("{HEADER}{stamp}\n{name}\n"),
            format!("{HEADER}{stamp}\n{name}\nforeign"),
            format!("{HEADER}{stamp}\n../private"),
            format!("{name}\n"),
            "../private".into(),
        ] {
            assert!(decode(wrong.as_bytes()).is_err());
        }
        assert!(decode(b"").is_err());
        assert!(decode(&[0xff]).is_err());
        assert!(decode(&vec![b'a';LIMIT+1]).is_err());
        assert!(encode(&path,"sha256:short").is_err());
        assert!(encode(Path::new("../private"),&stamp).is_err());
    }
}
