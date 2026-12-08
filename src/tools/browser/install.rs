//! Downloads Chrome Headless Shell for people without a Chromium browser.
//!
//! Google publishes it for automation. Yawl names one tested version and the
//! checksum of each archive, so what runs is what was tested.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use super::find::download_dir;

const VERSION: &str = "158.0.8127.107";
const BASE_URL: &str = "https://storage.googleapis.com/chrome-for-testing-public";
/// The longest pause in a download before it counts as failed.
const STALL_LIMIT: Duration = Duration::from_secs(60);
/// The rough size to tell people before they agree to the download.
pub(crate) const DOWNLOAD_MB: u64 = archive().size / 1_000_000;

struct Archive {
    platform: &'static str,
    size: u64,
    sha256: &'static str,
}

const fn archive() -> Archive {
    let (platform, size, sha256) = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        (
            "mac-arm64",
            105_065_585,
            "9ab7c86e4bee7ad5d0d6ae4eb7f23ebf82392cb404ed1e92664095bd152265e7",
        )
    } else if cfg!(target_os = "macos") {
        (
            "mac-x64",
            111_826_542,
            "342b6f94805bc36cfd19118e34991d8416956d79189cf027c6c1fd74d75b91b7",
        )
    } else if cfg!(windows) {
        // Windows on Arm runs it in emulation.
        (
            "win64",
            129_064_493,
            "8d16d67cab7cd6a45a90af8cb56446c02afad7e5d6f2e3741f026054607b7de8",
        )
    } else if cfg!(target_arch = "aarch64") {
        (
            "linux-arm64",
            129_988_285,
            "efa5fb5763113b9ef27ca815ec53550e20626c033681a59a7f00bbbde7a59bcd",
        )
    } else {
        (
            "linux64",
            132_004_236,
            "a471489f6d63a8bf235009d2a74f4465e9adff3c79eb8620602775a284b999af",
        )
    };
    Archive {
        platform,
        size,
        sha256,
    }
}

/// Downloads the browser into Yawl's home directory, calling `progress` with
/// the percentage done, and returns the installed program. An older copy is
/// removed once the new one is in place; a failure leaves it untouched.
pub(crate) fn install(yawl_home: &Path, progress: &mut dyn FnMut(u64)) -> Result<PathBuf, String> {
    let Archive {
        platform,
        size,
        sha256,
    } = archive();
    let url = format!("{BASE_URL}/{VERSION}/{platform}/chrome-headless-shell-{platform}.zip");
    let directory = download_dir(yawl_home);
    let failed =
        |error: io::Error| format!("could not install to {}: {error}", directory.display());
    std::fs::create_dir_all(&directory).map_err(failed)?;
    // Hidden names are never taken for an installed version.
    let work = Scratch(directory.join(format!(".installing-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&work.0);
    std::fs::create_dir(&work.0).map_err(failed)?;
    let archive_path = work.0.join("browser.zip");
    let mut file = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&archive_path)
        .map_err(failed)?;
    download(&url, &mut file, size, sha256, STALL_LIMIT, progress)?;
    let unpacked = work.0.join(VERSION);
    unpack(&mut file, &unpacked).map_err(failed)?;
    drop(file);
    let installed = directory.join(VERSION);
    if installed.exists() {
        std::fs::remove_dir_all(&installed).map_err(failed)?;
    }
    std::fs::rename(&unpacked, &installed).map_err(failed)?;
    for entry in std::fs::read_dir(&directory).map_err(failed)?.flatten() {
        let name = entry.file_name();
        if name != VERSION && !name.to_string_lossy().starts_with('.') {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    let program = installed
        .join(format!("chrome-headless-shell-{platform}"))
        .join(format!(
            "chrome-headless-shell{}",
            std::env::consts::EXE_SUFFIX
        ));
    if !program.is_file() {
        return Err(format!("the archive has no {}", program.display()));
    }
    Ok(program)
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Writes what `url` sends to `file`. It may take any time, but not stop for
/// longer than `stall`.
fn download(
    url: &str,
    file: &mut File,
    size: u64,
    sha256: &str,
    stall: Duration,
    progress: &mut dyn FnMut(u64),
) -> Result<(), String> {
    let failed = |error: &dyn std::fmt::Display| {
        if crate::cancellation::interrupted() {
            "the download was interrupted".to_string()
        } else {
            format!("could not download the browser: {error}")
        }
    };
    let agent = crate::provider::cancellable_agent(
        ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(30)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_per_read(Some(stall))
            .build(),
    );
    let mut response = agent.get(url).call().map_err(|error| failed(&error))?;
    let mut body = response.body_mut().with_config().limit(size + 1).reader();
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buffer = vec![0; 64 * 1024];
    let (mut received, mut reported) = (0, None);
    loop {
        if crate::cancellation::interrupted() {
            return Err(failed(&""));
        }
        let read = match body.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error)
                if error.kind() == io::ErrorKind::Interrupted
                    && !crate::cancellation::interrupted() =>
            {
                continue;
            }
            Err(error) => return Err(failed(&error)),
        };
        file.write_all(&buffer[..read])
            .map_err(|error| failed(&error))?;
        digest.update(&buffer[..read]);
        received += read as u64;
        let percent = received * 100 / size.max(1);
        if reported != Some(percent) {
            reported = Some(percent);
            progress(percent);
        }
    }
    let found = digest
        .finish()
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    if found != sha256 {
        return Err(
            "the downloaded browser does not match its checksum; nothing was installed".into(),
        );
    }
    Ok(())
}

/// Unpacks a zip archive. This reads only what the checked archives use: no
/// encryption, links, or files over 4 GiB.
fn unpack(archive: &mut (impl Read + Seek), destination: &Path) -> io::Result<()> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "the archive is damaged");
    let short = |bytes: &[u8], at: usize| {
        let field = bytes.get(at..at + 2)?.try_into().ok()?;
        Some(usize::from(u16::from_le_bytes(field)))
    };
    let long = |bytes: &[u8], at: usize| {
        let field = bytes.get(at..at + 4)?.try_into().ok()?;
        Some(u64::from(u32::from_le_bytes(field)))
    };
    // The end record says where the list of files is. Its comment, the last
    // field, is empty in archives without one.
    let length = archive.seek(SeekFrom::End(0))?;
    let tail_start = length.saturating_sub(22 + 0xffff);
    let tail = read_at(archive, tail_start, (length - tail_start) as usize)?;
    let end = tail
        .windows(4)
        .rposition(|bytes| bytes == b"PK\x05\x06")
        .map(|at| &tail[at..])
        .ok_or_else(invalid)?;
    let count = short(end, 10).ok_or_else(invalid)?;
    let size = long(end, 12).ok_or_else(invalid)?;
    let start = long(end, 16).ok_or_else(invalid)?;
    if start + size > length {
        return Err(invalid());
    }
    let directory = read_at(archive, start, size as usize)?;
    let mut entry = directory.as_slice();
    for _ in 0..count {
        if !entry.starts_with(b"PK\x01\x02") {
            return Err(invalid());
        }
        let (Some(method), Some(packed), Some(name_length), Some(extra), Some(comment)) = (
            short(entry, 10),
            long(entry, 20),
            short(entry, 28),
            short(entry, 30),
            short(entry, 32),
        ) else {
            return Err(invalid());
        };
        let (Some(attributes), Some(offset)) = (long(entry, 38), long(entry, 42)) else {
            return Err(invalid());
        };
        let name = entry
            .get(46..46 + name_length)
            .and_then(|name| std::str::from_utf8(name).ok())
            .ok_or_else(invalid)?;
        entry = entry
            .get(46 + name_length + extra + comment..)
            .ok_or_else(invalid)?;
        let relative = Path::new(name);
        if !relative
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
        {
            return Err(invalid());
        }
        let path = destination.join(relative);
        if name.ends_with('/') {
            std::fs::create_dir_all(path)?;
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let header = read_at(archive, offset, 30)?;
        let (Some(name_length), Some(extra)) = (short(&header, 26), short(&header, 28)) else {
            return Err(invalid());
        };
        archive.seek(SeekFrom::Start(offset + 30 + (name_length + extra) as u64))?;
        let data = archive.by_ref().take(packed);
        let mut file = File::create_new(&path)?;
        match method {
            0 => io::copy(&mut { data }, &mut file)?,
            8 => io::copy(&mut flate2::read::DeflateDecoder::new(data), &mut file)?,
            _ => return Err(invalid()),
        };
        #[cfg(unix)]
        if (attributes >> 16) & 0o111 != 0 {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o755))?;
        }
        #[cfg(windows)]
        let _ = attributes;
    }
    Ok(())
}

fn read_at(archive: &mut (impl Read + Seek), offset: u64, length: usize) -> io::Result<Vec<u8>> {
    archive.seek(SeekFrom::Start(offset))?;
    let mut bytes = vec![0; length];
    archive.read_exact(&mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    /// A zip archive of `(name, content, unix mode)` files, every other one
    /// deflated.
    fn zip(files: &[(&str, &[u8], u32)]) -> Vec<u8> {
        let mut archive = Vec::new();
        let mut directory = Vec::new();
        for (index, (name, content, mode)) in files.iter().enumerate() {
            let method = if index % 2 == 0 { 8_u16 } else { 0 };
            let data = if method == 8 {
                let mut encoder =
                    flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
                encoder.write_all(content).unwrap();
                encoder.finish().unwrap()
            } else {
                content.to_vec()
            };
            let offset = archive.len() as u32;
            let mut common = Vec::new();
            common.extend([20, 0, 0, 0]);
            common.extend(method.to_le_bytes());
            common.extend([0; 8]);
            common.extend((data.len() as u32).to_le_bytes());
            common.extend((content.len() as u32).to_le_bytes());
            common.extend((name.len() as u16).to_le_bytes());
            archive.extend(b"PK\x03\x04");
            archive.extend(&common);
            archive.extend([3, 0]);
            archive.extend(name.as_bytes());
            archive.extend(b"ext");
            archive.extend(&data);
            directory.extend(b"PK\x01\x02\x14\x03");
            directory.extend(&common);
            directory.extend([0; 8]);
            directory.extend((mode << 16).to_le_bytes());
            directory.extend(offset.to_le_bytes());
            directory.extend(name.as_bytes());
        }
        let start = archive.len() as u32;
        archive.extend(&directory);
        archive.extend(b"PK\x05\x06\0\0\0\0");
        archive.extend((files.len() as u16).to_le_bytes());
        archive.extend((files.len() as u16).to_le_bytes());
        archive.extend((directory.len() as u32).to_le_bytes());
        archive.extend(start.to_le_bytes());
        archive.extend([0, 0]);
        archive
    }

    #[test]
    fn unpacks_files_directories_and_the_executable_bit() {
        let root = crate::test_support::unique_temp_dir("unpack");
        let long = b"shell ".repeat(5_000);
        let archive = zip(&[
            ("app/shell", &long, 0o100755),
            ("app/data.pak", b"data", 0o100644),
            ("app/empty/", b"", 0o40755),
        ]);
        unpack(&mut Cursor::new(archive), &root).unwrap();
        assert_eq!(std::fs::read(root.join("app/shell")).unwrap(), long);
        assert_eq!(std::fs::read(root.join("app/data.pak")).unwrap(), b"data");
        assert!(root.join("app/empty").is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |name: &str| {
                let metadata = std::fs::metadata(root.join(name)).unwrap();
                metadata.permissions().mode() & 0o111
            };
            assert_eq!(mode("app/shell"), 0o111);
            assert_eq!(mode("app/data.pak"), 0);
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn refuses_paths_outside_the_destination_and_damaged_archives() {
        let root = crate::test_support::unique_temp_dir("unpack-bad");
        for name in ["../escape", "/absolute", "a/../../escape"] {
            let archive = zip(&[(name, b"x", 0o644)]);
            assert!(unpack(&mut Cursor::new(archive), &root).is_err(), "{name}");
        }
        let whole = zip(&[("a", b"content", 0o644)]);
        assert!(unpack(&mut Cursor::new(&whole[..whole.len() - 30]), &root).is_err());
        assert!(unpack(&mut Cursor::new(b"not a zip"), &root).is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_download_must_match_its_checksum_and_not_stall() {
        const STALL: Duration = Duration::from_millis(300);
        let serve = |body: &'static [u8], length: usize| {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/browser.zip", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                crate::test_support::read_http_request(&mut stream).unwrap();
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n");
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(body).unwrap();
                // Stays open until the other side has enough or gives up.
                let _ = stream.read(&mut [0]);
            });
            (url, server)
        };
        let root = crate::test_support::unique_temp_dir("download");
        std::fs::create_dir_all(&root).unwrap();
        let sha256 = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        for (body, length, problem) in [
            (b"abc".as_slice(), 3, None),
            (b"abd", 3, Some("does not match its checksum")),
            (b"ab", 3, Some("could not download the browser: timeout")),
        ] {
            let (url, server) = serve(body, length);
            let mut file = File::create(root.join("file")).unwrap();
            let mut percentages = Vec::new();
            let mut progress = |percent| percentages.push(percent);
            let result = download(&url, &mut file, 3, sha256, STALL, &mut progress);
            server.join().unwrap();
            match problem {
                None => assert_eq!(result, Ok(())),
                Some(problem) => assert!(result.unwrap_err().contains(problem), "{problem}"),
            }
            assert_eq!(percentages.last(), Some(&(body.len() as u64 * 100 / 3)));
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
