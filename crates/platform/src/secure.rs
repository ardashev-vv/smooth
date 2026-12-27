//! Credentials and authenticated HTTPS calls for the optional services.
use crate::web;
use std::borrow::Cow;
use std::time::{Duration, Instant};
use windows::core::{w, GUID, HSTRING, PCWSTR};
use windows::Win32::Foundation::{LocalFree, ERROR_CANCELLED, ERROR_SUCCESS, E_ABORT, E_BOUNDS, HLOCAL};
use windows::Win32::Networking::WinHttp::{WINHTTP_QUERY_ETAG, WINHTTP_QUERY_LOCATION, WINHTTP_QUERY_RETRY_AFTER};
use windows::Win32::Security::Credentials::*;
use windows::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};

/// Never put credentials, URLs or service replies into an error.
#[derive(Debug)]
pub struct Error;

impl From<windows::core::Error> for Error {
    fn from(_: windows::core::Error) -> Self {
        Self
    }
}

fn clear<T: Copy + Default>(buf: &mut [T]) {
    for item in buf {
        // SAFETY: each item is exclusively borrowed. Do not elide the writes before deallocation.
        unsafe { std::ptr::write_volatile(item, T::default()) }
    }
}

/// Protect data for the current Windows user, without a prompt.
pub fn seal(data: &[u8]) -> Result<Vec<u8>, Error> {
    dpapi(data, true)
}

pub fn unseal(data: &[u8]) -> Result<Vec<u8>, Error> {
    dpapi(data, false)
}

fn dpapi(data: &[u8], protect: bool) -> Result<Vec<u8>, Error> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len().try_into().map_err(|_| Error)?, pbData: data.as_ptr().cast_mut() };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: DPAPI only reads input. On success it gives us cbData bytes to release with LocalFree.
    unsafe {
        if protect {
            CryptProtectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)?;
        } else {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)?;
        }
        if output.pbData.is_null() {
            return Err(Error);
        }
        let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = bytes.to_vec();
        if !protect {
            clear(bytes);
        }
        let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
        Ok(result)
    }
}

/// A fixed user leaves only the password field to fill in. Cancel returns None.
pub fn prompt(title: &str, message: &str, user: Option<&str>) -> Result<Option<(String, String)>, Error> {
    let (caption, text) = (HSTRING::from(title), HSTRING::from(message));
    let info = CREDUI_INFOW { cbSize: size_of::<CREDUI_INFOW>() as u32, pszCaptionText: PCWSTR(caption.as_ptr()), pszMessageText: PCWSTR(text.as_ptr()), ..Default::default() };
    let mut flags = CREDUI_FLAGS_GENERIC_CREDENTIALS | CREDUI_FLAGS_ALWAYS_SHOW_UI | CREDUI_FLAGS_DO_NOT_PERSIST;
    let mut name = [0u16; CREDUI_MAX_USERNAME_LENGTH as usize + 1];
    let mut password = [0u16; 256 + 1]; // CREDUI_MAX_PASSWORD_LENGTH + NUL
    if let Some(user) = user {
        let fixed = HSTRING::from(user);
        if fixed.len() >= name.len() || user.contains('\0') {
            return Err(Error);
        }
        name[..fixed.len()].copy_from_slice(&fixed);
        flags |= CREDUI_FLAGS_KEEP_USERNAME;
    }
    // SAFETY: both strings and both writable buffers live until this synchronous dialog returns.
    let status = unsafe { CredUIPromptForCredentialsW(Some(&info), w!("Smooth"), None, 0, &mut name, &mut password, None, flags) };
    let result = match status {
        ERROR_SUCCESS => Ok(Some((crate::util::text(&name), crate::util::text(&password)))),
        ERROR_CANCELLED => Ok(None),
        _ => Err(Error),
    };
    clear(&mut password);
    clear(&mut name);
    result
}

/// Empty if Windows could not create a request identifier.
pub fn uuid() -> String {
    GUID::new().map(|id| format!("{id:?}")).unwrap_or_default()
}

pub struct Response {
    pub status: u16,
    pub body: String,
    pub etag: Option<String>,
    pub location: Option<String>,
    /// Delay in seconds, when supplied as a number.
    pub retry_after: Option<u64>,
}

/// Services check their own allowlist before each call, including after a redirect.
/// The request target must already be percent encoded.
pub fn request(method: &str, url: &str, headers: &[(&str, &str)], body: &[u8]) -> Result<Response, Error> {
    if !matches!(method, "GET" | "POST" | "PROPFIND" | "REPORT" | "PUT" | "DELETE") {
        return Err(Error);
    }
    let (host, path) = target(url)?;
    let mut headers = request_headers(headers)?;
    let started = Instant::now();
    let reply = web::send(&HSTRING::from(host), &HSTRING::from(path.as_ref()), web::Request::Authenticated { method, headers: &headers, body });
    clear(&mut headers);
    let reply = reply?;
    let mut bytes = vec![];
    reply.read(|chunk| {
        // The receive timeout applies per read. Also stop a stream that keeps trickling in.
        if started.elapsed() > Duration::from_secs(60) {
            return Err(E_ABORT.into());
        }
        if bytes.len() + chunk.len() > 16 << 20 {
            return Err(E_BOUNDS.into());
        }
        bytes.extend_from_slice(chunk);
        Ok(true)
    })?;
    Ok(Response {
        status: reply.status.try_into().map_err(|_| Error)?,
        etag: reply.header(WINHTTP_QUERY_ETAG),
        location: reply.header(WINHTTP_QUERY_LOCATION),
        retry_after: reply.header(WINHTTP_QUERY_RETRY_AFTER).and_then(|s| s.trim().parse().ok()),
        body: String::from_utf8(bytes).map_err(|_| Error)?,
    })
}

fn target(url: &str) -> Result<(&str, Cow<'_, str>), Error> {
    let rest = url.strip_prefix("https://").ok_or(Error)?;
    let (authority, path) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
    let host = authority.strip_suffix(":443").unwrap_or(authority);
    if host.len() > 253
        || host.split('.').any(|label| label.is_empty() || label.len() > 63 || label.starts_with('-') || label.ends_with('-') || !label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
    {
        return Err(Error);
    }
    if path.bytes().any(|b| !b.is_ascii_graphic() || matches!(b, b'#' | b'\\')) {
        return Err(Error);
    }
    // Validate escapes without changing the path that WinHTTP sends.
    for escaped in path.split('%').skip(1) {
        let hex = escaped.get(..2).ok_or(Error)?;
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) || u8::from_str_radix(hex, 16).map_err(|_| Error)?.is_ascii_control() {
            return Err(Error);
        }
    }
    Ok((host, if path.starts_with('/') { Cow::Borrowed(path) } else { Cow::Owned(format!("/{path}")) }))
}

fn request_headers(headers: &[(&str, &str)]) -> Result<Vec<u16>, Error> {
    const RESERVED: &[&str] = &["Host", "Content-Length", "Transfer-Encoding", "Cookie", "Cookie2", "Proxy-Authorization"];
    let mut size = 0;
    for &(name, value) in headers {
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') || RESERVED.iter().any(|key| name.eq_ignore_ascii_case(key)) {
            return Err(Error);
        }
        if !value.bytes().all(|b| b == b' ' || b.is_ascii_graphic()) {
            return Err(Error);
        }
        size += name.len() + value.len() + 4;
        if size > 64 << 10 {
            return Err(Error);
        }
    }
    let mut result = Vec::with_capacity(size);
    for &(name, value) in headers {
        for part in [name, ": ", value, "\r\n"] {
            result.extend(part.encode_utf16());
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpapi_round_trip() {
        let data = b"example\0\xff";
        let sealed = seal(data).unwrap();
        assert_ne!(sealed, data);
        assert_eq!(unseal(&sealed).unwrap(), data);
        assert!(unseal(&sealed[..sealed.len() / 2]).is_err());
        assert!(unseal(b"invalid").is_err());
    }

    #[test]
    fn request_ids_are_distinct_uuids_without_braces() {
        let first = uuid();
        assert!(GUID::try_from(first.as_str()).is_ok());
        assert_ne!(first, uuid());
    }

    #[test]
    fn keeps_escaped_paths_and_queries_intact() {
        let (host, path) = target("https://example.org:443/a%20b/%D0%90.ics?cursor=abc%2F%3D").unwrap();
        assert_eq!(host, "example.org");
        assert_eq!(path, "/a%20b/%D0%90.ics?cursor=abc%2F%3D");
        assert_eq!(target("https://example.org").unwrap().1, "/");
        assert_eq!(target("https://example.org?x=1").unwrap().1, "/?x=1");
    }

    #[test]
    fn rejects_ambiguous_destinations_and_unsafe_request_targets() {
        for url in [
            "http://example.org/",
            "https:///tasks",
            "https://example.org:8080/",
            "https://example.org@elsewhere.org/",
            "https://example.org\\@elsewhere.org/",
            "https://example.org\0.invalid/",
            "https://a..b/tasks",
            "https://example.org/%",
            "https://example.org/%00",
            "https://example.org/?bad=%0d%0A",
            "https://example.org/%7F",
            "https://example.org/%+2",
            "https://example.org/a b",
            "https://example.org/\r\nX: injected",
            "https://example.org/#fragment",
        ] {
            assert!(target(url).is_err(), "{url:?}");
        }
    }

    #[test]
    fn keeps_headers_separate_and_rejects_control_characters() {
        let headers = request_headers(&[("Depth", "1"), ("If-Match", "\"abc\"")]).unwrap();
        assert_eq!(String::from_utf16(&headers).unwrap(), "Depth: 1\r\nIf-Match: \"abc\"\r\n");
        for (name, value) in [
            ("Authorization", "Bearer value\r\nX: injected"),
            ("Depth", "0\0"),
            ("If-Match", "\u{7f}"),
            ("Name:", "bad"),
            ("", "value"),
            ("hOsT", "elsewhere.org"),
            ("Content-Length", "1000"),
            ("Transfer-Encoding", "chunked"),
            ("Proxy-Authorization", "bad"),
            ("Cookie", "bad"),
        ] {
            assert!(request_headers(&[(name, value)]).is_err(), "{name}");
        }
        assert!(request_headers(&[("If-Match", &"x".repeat(64 << 10))]).is_err());
    }
}
