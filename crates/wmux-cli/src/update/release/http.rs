//! HTTPS transport: Windows uses the OS certificate store and WinHTTP stack.
#[cfg(unix)]
pub struct Client(reqwest::blocking::Client);
#[cfg(unix)]
impl Client {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self(
            reqwest::blocking::Client::builder()
                .https_only(true)
                .user_agent(concat!("wmux/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(std::time::Duration::from_secs(15))
                .timeout(std::time::Duration::from_secs(180))
                .build()?,
        ))
    }
    pub fn get(&self, url: &str, limit: u64) -> anyhow::Result<Vec<u8>> {
        use std::io::Read;
        let response = self.0.get(url).send()?.error_for_status()?;
        if let Some(size) = response.content_length() {
            anyhow::ensure!(size <= limit, "GitHub response exceeds the download limit");
        }
        let mut bytes = Vec::new();
        response.take(limit + 1).read_to_end(&mut bytes)?;
        anyhow::ensure!(
            bytes.len() as u64 <= limit,
            "GitHub response exceeds the download limit"
        );
        Ok(bytes)
    }
}

#[cfg(windows)]
pub use windows::Client;
#[cfg(windows)]
mod windows {
    use anyhow::{Context, Result, ensure};
    use std::{
        ffi::c_void,
        ptr::{null, null_mut},
        time::{Duration, Instant},
    };
    use windows_sys::Win32::Networking::WinHttp::*;

    struct Handle(*mut c_void);
    impl Handle {
        fn new(handle: *mut c_void, operation: &str) -> Result<Self> {
            ensure!(
                !handle.is_null(),
                "{operation}: {}",
                std::io::Error::last_os_error()
            );
            Ok(Self(handle))
        }
    }
    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: Each successful WinHTTP handle is uniquely owned and
            // closed once, after dependent request/connection handles are gone.
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
    fn check(result: i32, operation: &str) -> Result<()> {
        ensure!(
            result != 0,
            "{operation}: {}",
            std::io::Error::last_os_error()
        );
        Ok(())
    }
    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(Some(0)).collect()
    }

    pub struct Client(Handle);
    impl Client {
        pub fn new() -> Result<Self> {
            let agent = wide(concat!("wmux/", env!("CARGO_PKG_VERSION")));
            // SAFETY: Agent is NUL-terminated UTF-16. Null proxy fields select
            // system/per-user proxy configuration; synchronous mode uses no callbacks.
            unsafe {
                let session = Handle::new(
                    WinHttpOpen(
                        agent.as_ptr(),
                        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                        null(),
                        null(),
                        0,
                    ),
                    "WinHttpOpen",
                )?;
                check(
                    WinHttpSetTimeouts(session.0, 15000, 15000, 30000, 30000),
                    "WinHttpSetTimeouts",
                )?;
                let policy = WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP;
                check(
                    WinHttpSetOption(
                        session.0,
                        WINHTTP_OPTION_REDIRECT_POLICY,
                        (&policy as *const u32).cast(),
                        std::mem::size_of_val(&policy) as u32,
                    ),
                    "WinHttpSetOption",
                )?;
                Ok(Self(session))
            }
        }
        pub fn get(&self, address: &str, limit: u64) -> Result<Vec<u8>> {
            let url = url::Url::parse(address)?;
            ensure!(
                url.scheme() == "https" && url.username().is_empty() && url.password().is_none(),
                "release downloads require HTTPS without embedded credentials"
            );
            let host = wide(url.host_str().context("missing download host")?);
            let port = url.port_or_known_default().context("missing HTTPS port")?;
            let path = if let Some(query) = url.query() {
                format!("{}?{query}", url.path())
            } else {
                url.path().to_owned()
            };
            let path = wide(&path);
            let verb = wide("GET");
            let started = Instant::now();
            // SAFETY: All handles remain live until dependent operations finish.
            // Strings are NUL-terminated UTF-16, buffers have their declared sizes,
            // and synchronous calls keep every borrowed pointer valid throughout.
            // OS TLS certificate/hostname validation remains enabled; redirects
            // from HTTPS to HTTP are explicitly disallowed on the session.
            unsafe {
                let connection = Handle::new(
                    WinHttpConnect(self.0.0, host.as_ptr(), port, 0),
                    "WinHttpConnect",
                )?;
                let request = Handle::new(
                    WinHttpOpenRequest(
                        connection.0,
                        verb.as_ptr(),
                        path.as_ptr(),
                        null(),
                        null(),
                        null(),
                        WINHTTP_FLAG_SECURE,
                    ),
                    "WinHttpOpenRequest",
                )?;
                check(
                    WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0),
                    "WinHttpSendRequest",
                )?;
                check(
                    WinHttpReceiveResponse(request.0, null_mut()),
                    "WinHttpReceiveResponse",
                )?;
                let mut status = 0u32;
                let mut length = std::mem::size_of_val(&status) as u32;
                check(
                    WinHttpQueryHeaders(
                        request.0,
                        WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                        null(),
                        (&mut status as *mut u32).cast(),
                        &mut length,
                        null_mut(),
                    ),
                    "WinHttpQueryHeaders",
                )?;
                ensure!(
                    (200..300).contains(&status),
                    "GitHub returned HTTP {status}"
                );
                let mut bytes = Vec::new();
                loop {
                    ensure!(
                        started.elapsed() < Duration::from_secs(180),
                        "GitHub download timed out"
                    );
                    let mut buffer = [0u8; 32768];
                    let mut read = 0u32;
                    check(
                        WinHttpReadData(
                            request.0,
                            buffer.as_mut_ptr().cast(),
                            buffer.len() as u32,
                            &mut read,
                        ),
                        "WinHttpReadData",
                    )?;
                    if read == 0 {
                        break;
                    }
                    ensure!(
                        read as usize <= buffer.len()
                            && bytes.len() as u64 + u64::from(read) <= limit,
                        "GitHub response exceeds the download limit"
                    );
                    bytes.extend_from_slice(&buffer[..read as usize]);
                }
                Ok(bytes)
            }
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn refuses_plain_http_and_credentials_before_connecting() {
            let client = Client::new().unwrap();
            assert!(
                client
                    .get("http://github.com/peterkure3/wmux", 100)
                    .is_err()
            );
            assert!(
                client
                    .get("https://user:password@github.com/", 100)
                    .is_err()
            );
        }
        #[test]
        #[ignore = "manual HTTPS redirect check against GitHub"]
        fn github_redirect_and_download_limit() {
            let client = Client::new().unwrap();
            // Only download the small checksum text, never a legacy binary.
            let address = "https://github.com/peterkure3/wmux/releases/download/v0.5.0/SHA256SUMS";
            let bytes = client.get(address, 4096).unwrap();
            let text = std::str::from_utf8(&bytes).unwrap();
            assert!(text.contains("wmux_v0.5.0_windows-amd64.zip"));
            assert!(client.get(address, 8).is_err());
        }
    }
}
