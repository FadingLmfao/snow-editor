//! Conversion between filesystem paths and `file:` URIs.
//!
//! LSP identifies documents by URI; Snow Editor identifies them by canonical
//! paths. This module is the only place that translates between the two, so the
//! encoding rules — percent-encoding, Windows drive letters, UNC shares and the
//! `\\?\` verbatim prefix — live in one place.
//!
//! [`path_to_uri`] emits UTF-8 percent-encoded `file:` URIs with forward
//! slashes. [`uri_to_path`] accepts only `file:` URIs (`file:///path`,
//! `file://localhost/path`, `file://server/share/path`) and returns `None` for
//! any other scheme so callers can reject non-local definitions without
//! guessing.

use std::fs;
use std::path::{Path, PathBuf};

/// Convert a filesystem path into a `file:` URI.
///
/// Relative paths are resolved against the current directory first; an already
/// absolute path is used as given. Windows paths lose the `\\?\` verbatim
/// prefix and drive paths become `file:///C:/...`, UNC paths become
/// `file://server/share/...`.
pub fn path_to_uri(path: &Path) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    // Forward slashes make the path text directly shareable between platforms
    // and let the drive/UNC cases below be recognised without `cfg` noise.
    let slashed = absolute.to_string_lossy().replace('\\', "/");
    let text = strip_verbatim_text(&slashed);
    if let Some(rest) = text.strip_prefix("//") {
        // UNC: //server/share/path -> file://server/share/path
        let (server, path_part) = rest.split_once('/').unwrap_or((rest, ""));
        format!("file://{}/{}", encode_path(server), encode_path(path_part))
    } else if let Some(rest) = text.strip_prefix('/') {
        // Unix absolute path: /home/user/a -> file:///home/user/a
        format!("file:///{}", encode_path(rest))
    } else {
        // Windows drive path: C:/Users/a -> file:///C:/Users/a
        format!("file:///{}", encode_path(&text))
    }
}

/// Convert a `file:` URI back into a filesystem path.
///
/// Returns `None` when the URI is not a `file:` URI, has no `//` authority
/// marker, contains malformed percent escapes, or does not decode to a usable
/// path. Non-`file:` schemes (for example `untitled:` or `https:`) are
/// rejected.
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let (scheme, rest) = uri.split_once(':')?;
    if !scheme.eq_ignore_ascii_case("file") {
        return None;
    }
    let rest = rest.strip_prefix("//")?;
    // Literal `?`/`#` delimit a query/fragment and are not part of the path;
    // file names containing them arrive percent-encoded and are decoded below.
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let (authority, path_part) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, ""),
    };
    if !path_part.starts_with('/') {
        return None;
    }
    let authority_bytes = percent_decode(authority)?;
    let decoded = percent_decode(path_part)?;
    if decoded.is_empty() {
        return None;
    }
    let has_host = !authority.is_empty() && !authority.eq_ignore_ascii_case("localhost");
    let authority_text = String::from_utf8(authority_bytes).ok();

    #[cfg(windows)]
    {
        let authority_text = authority_text?;
        let decoded = String::from_utf8(decoded).ok()?;
        let mut text = if has_host {
            // UNC share: file://server/share/dir -> \\server\share\dir
            format!("//{}{}", authority_text, decoded)
        } else if let Some(rest) = decoded.strip_prefix('/')
            && is_drive_path(rest)
        {
            // Drive path: file:///C:/dir -> C:\dir
            rest.to_owned()
        } else {
            decoded
        };
        text = text.replace('/', "\\");
        Some(PathBuf::from(text))
    }

    #[cfg(not(windows))]
    {
        let _ = authority_text;
        if has_host {
            // UNC-style path: file://server/share/dir -> //server/share/dir
            let mut full = Vec::with_capacity(authority_bytes.len() + 2 + decoded.len());
            full.extend_from_slice(b"//");
            full.extend_from_slice(&authority_bytes);
            full.extend_from_slice(&decoded);
            Some(bytes_to_path(full))
        } else {
            Some(bytes_to_path(decoded))
        }
    }
}

/// Canonical identity for a file path, used as the document and diagnostic key.
///
/// Uses `fs::canonicalize` when the file exists (matching the app's tab
/// identity, including the Windows `\\?\` prefix). For a file that does not
/// exist yet it canonicalises the parent directory and keeps the file name,
/// mirroring the app's `canonical_file_path`; if even that fails it falls back
/// to a lexically absolute path.
pub(crate) fn canonical_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = fs::canonicalize(path) {
        return canonical;
    }
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        && let Ok(parent) = fs::canonicalize(parent)
    {
        return parent.join(name);
    }
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Remove a Windows `\\?\` verbatim prefix, for comparing paths that may be
/// spelled with or without it. A no-op on other platforms.
pub(crate) fn strip_verbatim_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if let Some(Component::Prefix(prefix)) = path.components().next() {
            let rest: PathBuf = path.components().skip(1).collect();
            match prefix.kind() {
                Prefix::VerbatimDisk(drive) => {
                    return PathBuf::from(format!("{}:\\", drive as char)).join(rest);
                }
                Prefix::VerbatimUNC(server, share) => {
                    return PathBuf::from(format!(
                        r"\\{}\{}",
                        server.to_string_lossy(),
                        share.to_string_lossy()
                    ))
                    .join(rest);
                }
                _ => {}
            }
        }
        path.to_path_buf()
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

/// Percent-encode a path/authority string, preserving `/` separators and `:`
/// (for Windows drive letters); everything else outside the RFC 3986
/// unreserved set is encoded as `%XX` over UTF-8 bytes.
fn encode_path(text: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(text.len());
    for &byte in text.as_bytes() {
        let keep =
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/' | b':');
        if keep {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0F) as usize] as char);
        }
    }
    out
}

/// Decode `%XX` escapes into raw bytes; returns `None` for a malformed escape.
fn percent_decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = hex_value(*bytes.get(index + 1)?)?;
            let low = hex_value(*bytes.get(index + 2)?)?;
            out.push((high << 4) | low);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    Some(out)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Strip a `\\?\` (or `\\?\UNC\`) prefix from already slash-normalised path
/// text: `//?/C:/x` becomes `C:/x`, `//?/UNC/server/share` becomes
/// `//server/share`.
fn strip_verbatim_text(text: &str) -> String {
    if let Some(rest) = text.strip_prefix("//?/UNC/") {
        return format!("//{rest}");
    }
    if let Some(rest) = text.strip_prefix("//?/") {
        return rest.to_owned();
    }
    text.to_owned()
}

/// Whether `text` (without a leading slash) begins with a Windows drive
/// designator such as `C:`.
#[cfg(any(windows, test))]
fn is_drive_path(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

#[cfg(unix)]
fn bytes_to_path(bytes: Vec<u8>) -> PathBuf {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    PathBuf::from(OsString::from_vec(bytes))
}

#[cfg(not(any(unix, windows)))]
fn bytes_to_path(bytes: Vec<u8>) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests;
